//! Tools → Tasks & Contexts: tasks with their own editor context, issue
//! import from GitHub, named contexts and time tracking.

use super::*;
use rustpy_settings::tasks::{self, EditorContext, TaskStore, DEFAULT_TASK_ID};

type IssueList = Vec<(String, String, String)>;

pub(super) struct OpenTaskState {
    pub query: String,
    pub selected: usize,
    pub create_branch: bool,
    pub clear_context: bool,
    /// `(id "#42", title, url)` from the issue tracker.
    pub issues: IssueList,
    pub issues_rx: Option<std::sync::mpsc::Receiver<Result<IssueList, String>>>,
    pub issues_status: Option<String>,
    pub has_git: bool,
}

/// `owner/repo` of a GitHub remote URL (https, ssh or scp-like syntax).
pub(super) fn github_repo(url: &str) -> Option<(String, String)> {
    let rest = url
        .strip_prefix("https://github.com/")
        .or_else(|| url.strip_prefix("http://github.com/"))
        .or_else(|| url.strip_prefix("git@github.com:"))
        .or_else(|| url.strip_prefix("ssh://git@github.com/"))?;
    let rest = rest.trim_end_matches('/').trim_end_matches(".git");
    let mut parts = rest.splitn(2, '/');
    let owner = parts.next()?.to_string();
    let repo = parts.next()?.to_string();
    if owner.is_empty() || repo.is_empty() || repo.contains('/') {
        return None;
    }
    Some((owner, repo))
}

/// Parses the GitHub issues API response (pull requests are skipped).
pub(super) fn parse_github_issues(json: &str) -> Result<IssueList, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let arr = v.as_array().ok_or_else(|| {
        v["message"]
            .as_str()
            .unwrap_or("unexpected response")
            .to_string()
    })?;
    Ok(arr
        .iter()
        .filter(|i| i.get("pull_request").is_none())
        .filter_map(|i| {
            Some((
                format!("#{}", i["number"].as_u64()?),
                i["title"].as_str()?.to_string(),
                i["html_url"].as_str().unwrap_or_default().to_string(),
            ))
        })
        .collect())
}

fn fetch_github_issues(owner: &str, repo: &str) -> Result<IssueList, String> {
    let url = format!("https://api.github.com/repos/{owner}/{repo}/issues?state=open&per_page=50");
    let agent = rustpy_net::agent_builder(&url)
        .timeout_connect(std::time::Duration::from_secs(5))
        .timeout(std::time::Duration::from_secs(15))
        .user_agent("rustpy-ide/0.1")
        .build();
    let mut req = agent.get(&url).set("Accept", "application/vnd.github+json");
    if let Ok(token) = std::env::var("GITHUB_TOKEN") {
        req = req.set("Authorization", &format!("Bearer {token}"));
    }
    match req.call() {
        Ok(resp) => parse_github_issues(&resp.into_string().map_err(|e| e.to_string())?),
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            let msg = serde_json::from_str::<serde_json::Value>(&body)
                .ok()
                .and_then(|v| v["message"].as_str().map(str::to_owned))
                .unwrap_or_default();
            Err(format!("GitHub returned HTTP {code} {msg}"))
        }
        Err(ureq::Error::Transport(t)) => Err(format!(
            "cannot reach GitHub: {}",
            rustpy_net::describe_transport_error(&t)
        )),
    }
}

impl IdeApp {
    pub(super) fn task_store(&mut self) -> Option<&mut TaskStore> {
        let root = self.project.as_ref()?.root.clone();
        if self.tasks.is_none() {
            self.tasks = Some(TaskStore::load(&root));
        }
        self.tasks.as_mut()
    }

    pub(super) fn save_tasks(&self) {
        if let (Some(p), Some(t)) = (&self.project, &self.tasks) {
            if let Err(e) = t.save(&p.root) {
                log::warn!("cannot save tasks: {e}");
            }
        }
    }

    pub(super) fn current_context(&self) -> EditorContext {
        EditorContext {
            open_files: self
                .tabs
                .iter()
                .filter_map(|t| {
                    t.state.path.clone().map(|path| {
                        t.view
                            .session_position(&t.state)
                            .into_open_file_state(path, t.pinned)
                    })
                })
                .collect(),
            active_file: self
                .active
                .and_then(|i| self.tabs.get(i))
                .and_then(|t| t.state.path.clone()),
        }
    }

    /// Saves modified files, closes the tabs (when `replace`) and opens `ctx`.
    pub(super) fn restore_context(&mut self, ctx: EditorContext, replace: bool) {
        if !self.save_all() {
            return;
        }
        if replace {
            while !self.tabs.is_empty() {
                self.close_tab(self.tabs.len() - 1);
            }
        }
        for f in &ctx.open_files {
            if f.path.is_file() {
                self.restore_editor_session(f);
            }
        }
        if let Some(active) = ctx.active_file {
            if let Some(i) = self
                .tabs
                .iter()
                .position(|t| t.state.path.as_deref() == Some(active.as_path()))
            {
                self.active = Some(i);
            }
        }
        self.focus_editor = true;
    }

    pub(super) fn open_task_dialog(&mut self) {
        if self.project.is_none() {
            self.set_status("Open a project to use tasks");
            return;
        }
        let remote = self
            .project
            .as_ref()
            .and_then(|p| p.git.as_ref())
            .and_then(|g| g.remotes_with_urls().ok())
            .and_then(|rs| {
                rs.into_iter()
                    .find_map(|(name, url)| github_repo(&url).map(|r| (name == "origin", r)))
            });
        let has_git = self.project.as_ref().is_some_and(|p| p.git.is_some());
        let mut st = OpenTaskState {
            query: String::new(),
            selected: 0,
            create_branch: false,
            clear_context: true,
            issues: Vec::new(),
            issues_rx: None,
            issues_status: None,
            has_git,
        };
        if let Some((_, (owner, repo))) = remote {
            let (tx, rx) = std::sync::mpsc::channel();
            let (o, r) = (owner.clone(), repo.clone());
            std::thread::spawn(move || {
                let _ = tx.send(fetch_github_issues(&o, &r));
            });
            st.issues_rx = Some(rx);
            st.issues_status = Some(format!("Loading issues from github.com/{owner}/{repo}…"));
        }
        self.dialog = Dialog::OpenTask(Box::new(st));
    }

    /// Switches to task `id` (stores the current context into the active task).
    pub(super) fn switch_task(&mut self, id: &str, create_branch: bool, clear_context: bool) {
        let current = self.current_context();
        let Some(store) = self.task_store() else {
            return;
        };
        let Some(target) = store.switch_to(id, current) else {
            return;
        };
        let (summary, task_id, mut branch) = store
            .active_task()
            .map(|t| (t.summary.clone(), t.id.clone(), t.branch.clone()))
            .unwrap_or_default();
        if create_branch && branch.is_none() {
            branch = Some(tasks::branch_name_for(&task_id, &summary));
        }
        let mut note = String::new();
        if let Some(running) = branch.as_ref().and(self.git_busy()) {
            // One Git operation at a time (a background push, fetch or pull runs).
            note = format!(
                " (branch not switched: {})",
                running.trim_end_matches('…').to_lowercase()
            );
        } else if let Some(b) = branch.clone() {
            let result = self
                .project
                .as_ref()
                .and_then(|p| p.git.as_ref().map(|g| (g, &p.root)))
                .map(|(g, root)| {
                    crate::git_panel::snapshot_working_tree(g, root, "Before checkout", false);
                    if g.branches().iter().any(|x| x.name == b && !x.is_remote) {
                        g.checkout_branch(&b)
                    } else {
                        g.create_branch(&b, true)
                    }
                });
            match result {
                Some(Ok(())) => {
                    if let Some(t) = self.task_store().and_then(|s| s.active_task_mut()) {
                        t.branch = Some(b.clone());
                    }
                    self.reload_changed_files();
                }
                Some(Err(e)) => self.set_status(format!("Cannot switch to branch {b}: {e}")),
                None => {}
            }
        }
        if clear_context || !target.open_files.is_empty() {
            self.restore_context(target, clear_context);
        }
        self.save_tasks();
        self.set_status(format!("Switched to task: {summary}{note}"));
    }

    pub(super) fn open_switch_task_popup(&mut self) {
        let Some(store) = self.task_store() else {
            return;
        };
        let active = store.active.clone();
        let rows: Vec<(String, String)> = store
            .recent_open()
            .iter()
            .map(|t| {
                let mark = if Some(&t.id) == active.as_ref() {
                    " (active)"
                } else {
                    ""
                };
                let key = if t.id == DEFAULT_TASK_ID || t.id.starts_with("local-") {
                    "task".to_string()
                } else {
                    t.id.clone()
                };
                (
                    key,
                    format!(
                        "{}{} · {}",
                        t.summary,
                        mark,
                        tasks::format_duration(t.time_spent)
                    ),
                )
            })
            .collect();
        let ids: Vec<String> = store.recent_open().iter().map(|t| t.id.clone()).collect();
        self.task_choice_ids = ids;
        self.choice = Some(ChoicePopup::new(
            ChoiceKind::SwitchTask,
            "Switch to Task".into(),
            rows,
        ));
    }

    pub(super) fn open_load_context_popup(&mut self) {
        let Some(store) = self.task_store() else {
            return;
        };
        let mut rows = Vec::new();
        let mut ids = Vec::new();
        for c in &store.contexts {
            rows.push((
                "context".to_string(),
                format!("{} · {} file(s)", c.name, c.context.open_files.len()),
            ));
            ids.push(format!("ctx:{}", c.name));
        }
        for t in store
            .tasks
            .iter()
            .filter(|t| !t.context.open_files.is_empty())
        {
            rows.push((
                "task".to_string(),
                format!("{} · {} file(s)", t.summary, t.context.open_files.len()),
            ));
            ids.push(format!("task:{}", t.id));
        }
        if rows.is_empty() {
            self.set_status("No saved contexts (Tools › Tasks & Contexts › Save Context)");
            return;
        }
        self.task_choice_ids = ids;
        self.choice = Some(ChoicePopup::new(
            ChoiceKind::LoadContext,
            "Load Context".into(),
            rows,
        ));
    }

    /// Handles a pick from the Switch Task / Load Context popups.
    pub(super) fn apply_task_choice(&mut self, kind: ChoiceKind, idx: usize) {
        let Some(id) = self.task_choice_ids.get(idx).cloned() else {
            return;
        };
        match kind {
            ChoiceKind::SwitchTask => self.switch_task(&id, false, true),
            ChoiceKind::LoadContext => {
                let ctx = self.task_store().and_then(|s| {
                    if let Some(name) = id.strip_prefix("ctx:") {
                        s.contexts
                            .iter()
                            .find(|c| c.name == name)
                            .map(|c| c.context.clone())
                    } else {
                        id.strip_prefix("task:")
                            .and_then(|t| s.get(t))
                            .map(|t| t.context.clone())
                    }
                });
                if let Some(ctx) = ctx {
                    self.restore_context(ctx, true);
                }
            }
            _ => {}
        }
    }

    pub(super) fn close_active_task(&mut self) {
        let current = self.current_context();
        let Some(store) = self.task_store() else {
            return;
        };
        let name = store
            .active_task()
            .map(|t| t.summary.clone())
            .unwrap_or_default();
        match store.close_active(current) {
            Some(ctx) => {
                self.restore_context(ctx, true);
                self.save_tasks();
                self.set_status(format!("Closed task: {name}"));
            }
            None => self.set_status("The default task cannot be closed"),
        }
    }

    /// Accumulates active time for the current task (window focused and the
    /// user active within the last five minutes).
    pub(super) fn tasks_tick(&mut self, ctx: &egui::Context) {
        let (now, focused, active_input) = ctx.input(|i| {
            (
                i.time,
                i.focused,
                !i.events.is_empty() || i.pointer.is_moving(),
            )
        });
        if active_input {
            self.last_user_input = now;
        }
        let dt = (now - self.last_task_tick).clamp(0.0, 1.0);
        self.last_task_tick = now;
        if focused && now - self.last_user_input < 300.0 && self.tasks.is_some() {
            self.task_time_acc += dt;
            if self.task_time_acc >= 30.0 {
                let secs = self.task_time_acc.floor();
                self.task_time_acc -= secs;
                if let Some(s) = self.tasks.as_mut() {
                    s.add_time(secs as u64);
                }
                self.save_tasks();
            }
        }
    }

    pub(super) fn draw_open_task(&mut self, ctx: &egui::Context, mut st: Box<OpenTaskState>) {
        let theme = self.theme.clone();
        if let Some(rx) = &st.issues_rx {
            if let Ok(res) = rx.try_recv() {
                match res {
                    Ok(list) => {
                        st.issues_status = Some(format!("{} open issue(s)", list.len()));
                        st.issues = list;
                    }
                    Err(e) => st.issues_status = Some(e),
                }
                st.issues_rx = None;
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
            }
        }
        // Rows: (task id or "" for new, label, url)
        let q = st.query.trim().to_lowercase();
        let mut rows: Vec<(String, String, Option<String>)> = Vec::new();
        if !q.is_empty() {
            rows.push((
                String::new(),
                format!("Create new task '{}'", st.query.trim()),
                None,
            ));
        }
        if let Some(store) = self.task_store() {
            for t in store.recent_open() {
                if q.is_empty()
                    || t.summary.to_lowercase().contains(&q)
                    || t.id.to_lowercase().contains(&q)
                {
                    rows.push((
                        t.id.clone(),
                        format!("{}  ({})", t.summary, tasks::format_duration(t.time_spent)),
                        t.url.clone(),
                    ));
                }
            }
            for (id, title, url) in &st.issues {
                if store.get(id).is_some_and(|t| !t.closed) {
                    continue;
                }
                if q.is_empty() || title.to_lowercase().contains(&q) || id.contains(&q) {
                    rows.push((
                        format!("issue:{id}"),
                        format!("{id} {title}"),
                        Some(url.clone()),
                    ));
                }
            }
        }
        st.selected = st.selected.min(rows.len().saturating_sub(1));
        let mut chosen: Option<usize> = None;
        let mut open = true;
        let mut cancel = false;
        egui::Window::new("Open Task")
            .collapsible(false)
            .resizable(true)
            .default_width(560.0)
            .anchor(Align2::CENTER_TOP, Vec2::new(0.0, 90.0))
            .open(&mut open)
            .show(ctx, |ui| {
                let r = ui.add(
                    egui::TextEdit::singleline(&mut st.query)
                        .hint_text("Task name or issue (e.g. #42)")
                        .desired_width(f32::INFINITY),
                );
                r.request_focus();
                if r.changed() {
                    st.selected = 0;
                }
                egui::ScrollArea::vertical()
                    .max_height(280.0)
                    .show(ui, |ui| {
                        for (i, (id, label, url)) in rows.iter().enumerate() {
                            let text = egui::RichText::new(label).color(if id.is_empty() {
                                theme.accent
                            } else {
                                theme.text
                            });
                            let resp = ui.selectable_label(i == st.selected, text);
                            let resp = match url {
                                Some(u) if !u.is_empty() => resp.on_hover_text(u),
                                _ => resp,
                            };
                            if resp.clicked() {
                                chosen = Some(i);
                            }
                        }
                    });
                if let Some(s) = &st.issues_status {
                    ui.label(egui::RichText::new(s).color(theme.text_dim).small());
                }
                ui.horizontal(|ui| {
                    ui.add_enabled(
                        st.has_git,
                        egui::Checkbox::new(&mut st.create_branch, "Create/checkout branch"),
                    );
                    ui.checkbox(&mut st.clear_context, "Clear context (close open files)");
                });
                ui.input(|i| {
                    if i.key_pressed(egui::Key::ArrowDown) {
                        st.selected = (st.selected + 1).min(rows.len().saturating_sub(1));
                    }
                    if i.key_pressed(egui::Key::ArrowUp) {
                        st.selected = st.selected.saturating_sub(1);
                    }
                    if i.key_pressed(egui::Key::Enter) && !rows.is_empty() {
                        chosen = Some(st.selected);
                    }
                    if i.key_pressed(egui::Key::Escape) {
                        cancel = true;
                    }
                });
            });
        if let Some(i) = chosen {
            let (id, _, url) = rows[i].clone();
            let summary = st.query.trim().to_string();
            let id = if id.is_empty() {
                self.task_store()
                    .map(|s| s.create_local(&summary))
                    .unwrap_or_default()
            } else if let Some(issue) = id.strip_prefix("issue:") {
                let title = st
                    .issues
                    .iter()
                    .find(|(k, _, _)| k == issue)
                    .map(|(_, t, _)| t.clone())
                    .unwrap_or_default();
                if let Some(s) = self.task_store() {
                    s.upsert_issue(issue, &title, url);
                }
                issue.to_string()
            } else {
                id
            };
            self.switch_task(&id, st.create_branch, st.clear_context);
            return;
        }
        if open && !cancel {
            self.dialog = Dialog::OpenTask(st);
        } else {
            self.focus_editor = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_remote_urls() {
        assert_eq!(
            github_repo("https://github.com/rustpy/rustpy.git"),
            Some(("rustpy".into(), "rustpy".into()))
        );
        assert_eq!(
            github_repo("git@github.com:owner/repo.git"),
            Some(("owner".into(), "repo".into()))
        );
        assert_eq!(
            github_repo("ssh://git@github.com/owner/repo"),
            Some(("owner".into(), "repo".into()))
        );
        assert_eq!(github_repo("https://gitlab.com/owner/repo.git"), None);
        assert_eq!(github_repo("https://github.com/owner"), None);
    }

    #[test]
    fn issues_json_skips_pull_requests() {
        let json = r#"[{"number":1,"title":"Bug","html_url":"https://github.com/o/r/issues/1"},{"number":2,"title":"PR","html_url":"u","pull_request":{}}]"#;
        let list = parse_github_issues(json).unwrap();
        assert_eq!(
            list,
            vec![(
                "#1".to_string(),
                "Bug".to_string(),
                "https://github.com/o/r/issues/1".to_string()
            )]
        );
        assert_eq!(
            parse_github_issues(r#"{"message":"Not Found"}"#),
            Err("Not Found".to_string())
        );
    }
}
