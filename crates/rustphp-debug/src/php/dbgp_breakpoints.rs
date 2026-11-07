//! Source breakpoint ownership and acknowledged DBGp mutations.
//! DBGp 7.1/7.6.3/7.6.5 and Xdebug handler_dbgp.c breakpoint_do_action:
//! update accepts state/line/hit value/operator, NOT expression/type/filename.
//! https://xdebug.org/docs/dbgp
//! https://github.com/xdebug/xdebug/blob/master/src/debugger/handler_dbgp.c
use super::*;
use std::collections::HashMap;
#[derive(Debug)]
struct Failure {
    code: Option<u32>,
    message: String,
}
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl Failure {
    fn uncertain(&self) -> bool {
        self.code.is_none()
    }
}
fn failure(message: impl Into<String>) -> Failure {
    Failure {
        code: None,
        message: message.into(),
    }
}
impl DbgpBackend {
    pub(super) fn refresh_engine_status(&mut self) -> anyhow::Result<ExecutionStatus> {
        anyhow::ensure!(
            self.running.is_none(),
            "Cannot synchronously query DBGp status while run/step is outstanding"
        );
        anyhow::ensure!(
            !self.ended && !self.connection.is_closed(),
            "PHP debug session has ended"
        );
        let response = self.call(Command::new("status"))?;
        let status = response
            .status
            .as_deref()
            .and_then(ExecutionStatus::parse)
            .ok_or_else(|| {
                anyhow::anyhow!("DBGp status response has no recognized execution state")
            })?;
        self.engine_status = Some(status);
        if matches!(status, ExecutionStatus::Stopped | ExecutionStatus::Detached) {
            self.end();
        }
        // starting is a configuration state, not a suspension. No Stopped event.
        Ok(status)
    }
    fn bp_exchange(&mut self, command: Command) -> Result<Response, Failure> {
        let response = self
            .connection
            .call(&command, CALL_TIMEOUT)
            .map_err(|e| failure(e.to_string()))?;
        if let Some((code, message)) = &response.error {
            return Err(Failure {
                code: Some(*code),
                message: format!("DBGp error {code}: {message}"),
            });
        }
        if response.attr("success") == Some("0") {
            return Err(Failure {
                code: Some(0),
                message: "DBGp command was not accepted".into(),
            });
        }
        Ok(response)
    }
    fn breakpoint_inventory(&mut self) -> Result<HashMap<String, BreakpointInfo>, Failure> {
        let response = self.bp_exchange(Command::new("breakpoint_list"))?;
        let mut entries = HashMap::new();
        for item in response.breakpoints {
            if item.id.is_empty() || entries.insert(item.id.clone(), item).is_some() {
                return Err(failure(
                    "DBGp breakpoint inventory has missing or duplicate IDs",
                ));
            }
        }
        Ok(entries)
    }
    fn source_warning(&mut self, message: impl Into<String>) {
        self.events.push_back(BackendEvent::Output {
            category: "stderr".into(),
            text: format!("PHP breakpoints: {}\n", message.into()),
        });
    }
    fn reconcile_inventory(
        &mut self,
        inventory: &HashMap<String, BreakpointInfo>,
    ) -> Result<(), Failure> {
        if let Some((mut pending, before)) = self.uncertain_creation.take() {
            let matches: Vec<_> = inventory
                .values()
                .filter(|b| !before.contains(&b.id) && matches_spec(b, &pending))
                .collect();
            if matches.len() > 1 {
                self.uncertain_creation = Some((pending, before));
                return Err(failure(
                    "Ambiguous unacknowledged breakpoint creation; source edits are withheld",
                ));
            }
            if let Some(found) = matches.first() {
                pending.engine_id = found.id.clone();
                pending.resolved_line = found.lineno.unwrap_or(pending.engine_line);
                pending.verified = found.resolved.as_deref() != Some("unresolved");
                self.breakpoints
                    .entry(pending.owner.clone())
                    .or_default()
                    .push(pending);
            }
        }
        let mut events = Vec::new();
        for (path, records) in &mut self.breakpoints {
            records.retain_mut(|record| {
                let Some(actual) = inventory.get(&record.engine_id) else {
                    events.push(BackendEvent::BreakpointChanged(
                        BreakpointResult {
                            id: record.id,
                            verified: false,
                            line: record.line,
                            message: Some("Engine no longer has this source breakpoint".into()),
                        },
                        path.clone(),
                    ));
                    record.engine_id.clear();
                    record.verified = false;
                    return true;
                };
                if !matches!(actual.kind.as_str(), "line" | "conditional") {
                    events.push(BackendEvent::BreakpointChanged(
                        BreakpointResult {
                            id: record.id,
                            verified: false,
                            line: record.line,
                            message: Some(
                                "Engine breakpoint identity changed; source ownership was released"
                                    .into(),
                            ),
                        },
                        path.clone(),
                    ));
                    return false;
                }
                let resolved = actual.lineno.unwrap_or(record.engine_line);
                let verified =
                    actual.resolved.as_deref() != Some("unresolved") && actual.state != "disabled";
                if resolved != record.resolved_line || verified != record.verified {
                    events.push(BackendEvent::BreakpointChanged(
                        BreakpointResult {
                            id: record.id,
                            verified,
                            line: if record.template {
                                record.line
                            } else {
                                resolved
                            },
                            message: None,
                        },
                        path.clone(),
                    ));
                }
                record.resolved_line = resolved;
                record.verified = verified;
                record.state = actual.state.clone();
                record.condition = actual.expression.clone().filter(|s| !s.trim().is_empty());
                record.hit = if actual.hit_value == 0 {
                    None
                } else {
                    Some((actual.hit_condition.clone(), actual.hit_value.to_string()))
                };
                true
            });
        }
        self.events.extend(events);
        Ok(())
    }
    fn create_source(
        &mut self,
        mut desired: SetBreakpoint,
        before: &HashMap<String, BreakpointInfo>,
    ) -> Result<SetBreakpoint, Failure> {
        let response = match self.bp_exchange(set_command(&desired)) {
            Ok(response) => response,
            Err(error) => {
                if error.uncertain() {
                    self.uncertain_creation = Some((desired, before.keys().cloned().collect()));
                }
                return Err(error);
            }
        };
        let Some(id) = response.attr("id").filter(|id| !id.is_empty()) else {
            self.uncertain_creation = Some((desired, before.keys().cloned().collect()));
            return Err(failure("Breakpoint creation has no acknowledged engine ID; inventory reconciliation is required"));
        };
        // Never accept an ID already owned by a different engine breakpoint.
        if before.contains_key(id) {
            return Err(Failure {
                code: Some(0),
                message: "Engine reused an existing breakpoint ID; replacement was not adopted"
                    .into(),
            });
        }
        desired.engine_id = id.to_owned();
        desired.verified = response.attr("resolved") != Some("unresolved");
        desired.state = "enabled".into();
        desired.resolved_line = self
            .connection
            .queued()
            .find_map(|p| match p {
                Packet::Notify {
                    breakpoint: Some(bp),
                    ..
                } if bp.id == id => bp.lineno,
                _ => None,
            })
            .unwrap_or(desired.engine_line);
        Ok(desired)
    }
    // Replacement is necessary for changed condition/type/file, and only after
    // an acknowledged removal. If creation fails, restore the prior definition.
    fn replace_source(
        &mut self,
        old: SetBreakpoint,
        mut desired: SetBreakpoint,
        inventory: &HashMap<String, BreakpointInfo>,
    ) -> (Option<SetBreakpoint>, Result<SetBreakpoint, Failure>) {
        if let Err(error) =
            self.bp_exchange(Command::new("breakpoint_remove").arg('d', old.engine_id.clone()))
        {
            return (Some(old), Err(error));
        }
        desired.id = old.id;
        let mut after = inventory.clone();
        after.remove(&old.engine_id);
        match self.create_source(desired, &after) {
            Ok(new) => (None, Ok(new)),
            Err(error) => {
                // A transport failure may have installed the new definition.
                // Do not create a duplicate while its outcome is unknown.
                if self.uncertain_creation.is_some() {
                    return (None, Err(error));
                }
                let mut restore = old.clone();
                restore.engine_id.clear();
                match self.create_source(restore, &after) {
                    Ok(restored) => (
                        Some(restored),
                        Err(Failure {
                            code: error.code,
                            message: format!("{error}; previous breakpoint restored"),
                        }),
                    ),
                    Err(restore_error) => (
                        None,
                        Err(Failure {
                            code: restore_error.code,
                            message: format!(
                                "{error}; restoring previous breakpoint failed: {restore_error}"
                            ),
                        }),
                    ),
                }
            }
        }
    }
    pub(super) fn synchronize_source_breakpoints(
        &mut self,
        path: &Path,
        requested: &[BreakpointRequest],
    ) -> Vec<BreakpointResult> {
        let ready = (|| -> Result<HashMap<String, BreakpointInfo>, String> {
            let status = self.refresh_engine_status().map_err(|e| e.to_string())?;
            if !matches!(status, ExecutionStatus::Starting | ExecutionStatus::Break) {
                return Err(format!(
                    "Cannot change source breakpoints while engine status is {status:?}"
                ));
            }
            let inventory = self.breakpoint_inventory().map_err(|e| e.to_string())?;
            self.reconcile_inventory(&inventory)
                .map_err(|e| e.to_string())?;
            Ok(inventory)
        })();
        let mut inventory = match ready {
            Ok(v) => v,
            Err(error) => {
                self.source_warning(&error);
                return requested
                    .iter()
                    .map(|r| BreakpointResult {
                        id: 0,
                        verified: false,
                        line: r.line,
                        message: Some(error.clone()),
                    })
                    .collect();
            }
        };
        if requested.iter().any(|r| {
            r.hit_condition
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty() && hit_condition(s).is_none())
        }) {
            let message =
                "Invalid PHP breakpoint hit condition; installed breakpoints were retained";
            self.source_warning(message);
            return requested
                .iter()
                .map(|r| BreakpointResult {
                    id: 0,
                    verified: false,
                    line: r.line,
                    message: Some(message.into()),
                })
                .collect();
        }
        let template = super::super::templates::template_kind(path).is_some();
        let mut old: Vec<Option<SetBreakpoint>> = self
            .breakpoints
            .remove(path)
            .unwrap_or_default()
            .into_iter()
            .map(Some)
            .collect();
        let mut installed = Vec::new();
        let mut results = Vec::new();
        for request in requested {
            let targets = if template {
                super::super::templates::breakpoint_lines(path, request.line)
                    .into_iter()
                    .map(|(p, line)| (self.mapper.to_remote(&p), line))
                    .collect::<Vec<_>>()
            } else {
                vec![(self.mapper.to_remote(path), request.line)]
            };
            let mut first: Option<BreakpointResult> = None;
            if targets.is_empty() {
                results.push(BreakpointResult {
                    id: self.next_bp_id,
                    verified: false,
                    line: request.line,
                    message: Some(
                        if super::super::templates::compiled_files(path).is_empty() {
                            "No compiled template for this line yet: render the template once"
                        } else {
                            "No executable code on this template line in its compiled template"
                        }
                        .into(),
                    ),
                });
                self.next_bp_id += 1;
                continue;
            }
            for (uri, line) in targets {
                let existing = old
                    .iter()
                    .position(|o| {
                        o.as_ref()
                            .is_some_and(|b| b.line == request.line && b.uri == uri)
                    })
                    .or_else(|| {
                        old.iter()
                            .position(|o| o.as_ref().is_some_and(|b| b.line == request.line))
                    })
                    .or_else(|| {
                        if requested.len() == old.len() {
                            old.iter()
                                .position(|o| o.as_ref().is_some_and(|b| b.uri == uri))
                        } else {
                            None
                        }
                    });
                let id = existing
                    .and_then(|i| old[i].as_ref().map(|b| b.id))
                    .unwrap_or_else(|| {
                        let id = self.next_bp_id;
                        self.next_bp_id += 1;
                        id
                    });
                let desired = SetBreakpoint {
                    engine_id: String::new(),
                    owner: path.to_owned(),
                    id,
                    uri,
                    engine_line: line,
                    resolved_line: line,
                    verified: true,
                    state: "enabled".into(),
                    condition: request
                        .condition
                        .clone()
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty()),
                    hit: request
                        .hit_condition
                        .as_deref()
                        .and_then(hit_condition)
                        .map(|(op, value)| (op.to_owned(), value)),
                    template,
                    line: request.line,
                    log_message: request.log_message.clone().filter(|m| !m.trim().is_empty()),
                };
                let result = if let Some(index) = existing {
                    let previous = old[index].take().unwrap();
                    if previous.engine_id.is_empty() {
                        self.create_source(desired, &inventory)
                    } else if previous.uri == desired.uri && previous.condition == desired.condition
                    {
                        if previous.engine_line == desired.engine_line
                            && previous.hit == desired.hit
                            && previous.state != "disabled"
                        {
                            let mut retained = desired;
                            retained.engine_id = previous.engine_id;
                            retained.verified = previous.verified;
                            retained.resolved_line = previous.resolved_line;
                            Ok(retained)
                        } else {
                            let response = self.bp_exchange(update_command(&previous, &desired));
                            match response {
                                Ok(response) => {
                                    let mut updated = desired;
                                    updated.engine_id = previous.engine_id;
                                    updated.resolved_line = response
                                        .breakpoints
                                        .first()
                                        .and_then(|b| b.lineno)
                                        .unwrap_or(updated.engine_line);
                                    updated.verified = response
                                        .breakpoints
                                        .first()
                                        .map_or(previous.verified, |b| {
                                            b.resolved.as_deref() != Some("unresolved")
                                        });
                                    Ok(updated)
                                }
                                Err(error) if error.code == Some(4) => {
                                    let (retained, result) =
                                        self.replace_source(previous, desired, &inventory);
                                    if let Some(retained) = retained {
                                        installed.push(retained);
                                    }
                                    result
                                }
                                Err(error) => {
                                    installed.push(previous);
                                    Err(error)
                                }
                            }
                        }
                    } else {
                        let (retained, result) = self.replace_source(previous, desired, &inventory);
                        if let Some(retained) = retained {
                            installed.push(retained);
                        }
                        result
                    }
                } else {
                    self.create_source(desired, &inventory)
                };
                match result {
                    Ok(record) => {
                        inventory.insert(record.engine_id.clone(), as_info(&record));
                        let item = BreakpointResult {
                            id: record.id,
                            verified: record.verified,
                            line: if template {
                                record.line
                            } else {
                                record.resolved_line
                            },
                            message: None,
                        };
                        if self.events.iter().any(|e|matches!(e,BackendEvent::BreakpointChanged(bp,_) if bp.id==item.id && !bp.verified)) {
                            self.events.push_back(BackendEvent::BreakpointChanged(item.clone(),path.to_owned()));
                        }
                        installed.push(record);
                        if first.is_none() {
                            first = Some(item);
                        }
                    }
                    Err(error) => {
                        let item = BreakpointResult {
                            id,
                            verified: false,
                            line: request.line,
                            message: Some(error.to_string()),
                        };
                        if first.as_ref().is_none_or(|r| r.verified) {
                            first = Some(item);
                        }
                        self.source_warning(error.to_string());
                    }
                }
                if self.uncertain_creation.is_some() {
                    break;
                }
            }
            results.push(first.unwrap_or(BreakpointResult {
                id: 0,
                verified: false,
                line: request.line,
                message: Some("Breakpoint outcome is unavailable".into()),
            }));
            if self.uncertain_creation.is_some() {
                break;
            }
        }
        // Only IDs previously owned by this source file can be removed. List
        // entries belonging to functions/data/exceptions/other IDEs are untouched.
        for remaining in old.into_iter().flatten() {
            if remaining.engine_id.is_empty() {
                continue;
            }
            if self.uncertain_creation.is_some() {
                installed.push(remaining);
                continue;
            }
            match self.bp_exchange(
                Command::new("breakpoint_remove").arg('d', remaining.engine_id.clone()),
            ) {
                Ok(_) => {
                    inventory.remove(&remaining.engine_id);
                }
                Err(error) => {
                    self.source_warning(format!(
                        "Could not remove installed breakpoint {}: {error}",
                        remaining.engine_id
                    ));
                    installed.push(remaining);
                }
            }
        }
        self.breakpoints.insert(path.to_path_buf(), installed);
        while results.len() < requested.len() {
            let r = &requested[results.len()];
            results.push(BreakpointResult {
                id: 0,
                verified: false,
                line: r.line,
                message: Some(
                    "Earlier breakpoint has an unknown engine outcome; changes withheld".into(),
                ),
            });
        }
        results
    }
}
fn set_command(bp: &SetBreakpoint) -> Command {
    let mut command = Command::new("breakpoint_set")
        .arg(
            't',
            if bp.condition.is_some() {
                "conditional"
            } else {
                "line"
            },
        )
        .arg('f', bp.uri.clone())
        .arg('n', bp.engine_line.to_string());
    if let Some((op, value)) = &bp.hit {
        command = command.arg('h', value.clone()).arg('o', op.clone());
    }
    if let Some(expression) = &bp.condition {
        command = command.data(expression);
    }
    command
}
fn update_command(old: &SetBreakpoint, new: &SetBreakpoint) -> Command {
    let (op, value) = new.hit.clone().unwrap_or_else(|| (">=".into(), "0".into()));
    Command::new("breakpoint_update")
        .arg('d', old.engine_id.clone())
        .arg('s', "enabled")
        .arg('n', new.engine_line.to_string())
        .arg('h', value)
        .arg('o', op)
}
fn as_info(bp: &SetBreakpoint) -> BreakpointInfo {
    BreakpointInfo {
        id: bp.engine_id.clone(),
        kind: if bp.condition.is_some() {
            "conditional".into()
        } else {
            "line".into()
        },
        filename: Some(bp.uri.clone()),
        lineno: Some(bp.resolved_line),
        state: bp.state.clone(),
        resolved: Some(if bp.verified {
            "resolved".into()
        } else {
            "unresolved".into()
        }),
        hit_count: 0,
        hit_value: bp
            .hit
            .as_ref()
            .and_then(|(_, v)| v.parse().ok())
            .unwrap_or(0),
        hit_condition: bp.hit.as_ref().map_or(">=".into(), |(op, _)| op.clone()),
        expression: bp.condition.clone(),
    }
}
fn matches_spec(actual: &BreakpointInfo, desired: &SetBreakpoint) -> bool {
    actual.filename.as_deref() == Some(desired.uri.as_str())
        && (actual.lineno == Some(desired.engine_line)
            || actual.resolved.as_deref() == Some("resolved"))
        && matches!(actual.kind.as_str(), "line" | "conditional")
        && actual.kind
            == if desired.condition.is_some() {
                "conditional"
            } else {
                "line"
            }
        && actual.expression == desired.condition
        && actual.hit_condition == desired.hit.as_ref().map_or(">=", |(op, _)| op.as_str())
        && actual.hit_value
            == desired
                .hit
                .as_ref()
                .and_then(|(_, v)| v.parse().ok())
                .unwrap_or(0)
}
#[cfg(test)]
#[path = "dbgp_breakpoints_tests.rs"]
mod tests;
