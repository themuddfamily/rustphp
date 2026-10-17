//! Notifications in the IDE (roadmap §5.1, §6): posting them, the balloons and
//! the Notifications tool window, carrying out their actions, turning the
//! results of background jobs into notifications, and the Settings ›
//! Appearance & Behavior › Notifications page (balloons per group).

use super::*;
use crate::notifications::{NotificationAction, NotificationEvent, NotificationKind, KNOWN_GROUPS};

/// Seconds on the clock balloons expire by (wall time, independent of frames).
pub(super) fn notification_clock() -> f64 {
    static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    EPOCH
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_secs_f64()
}

/// Results that start like this are successes even when the rest of the line
/// happens to contain a word such as "error" (a file name in `git pull` output).
const SUCCESS_PREFIXES: &[&str] = &["Pull: ", "Pushed", "Fetched", "Committed", "Updated"];

/// Whether a result message describes a failure ("Push failed: …", "Cannot …",
/// a libgit2 error "…; class=Index (10); code=Locked (-14)").
pub(super) fn is_failure_message(msg: &str) -> bool {
    if SUCCESS_PREFIXES.iter().any(|p| msg.starts_with(p)) {
        return false;
    }
    let m = msg.to_ascii_lowercase();
    [
        "failed",
        "error",
        "cannot ",
        "can't ",
        "could not",
        "not found",
        "denied",
        "fatal",
        "refused",
        "rejected",
        "timed out",
        "; class=",
    ]
    .iter()
    .any(|w| m.contains(w))
}

/// A result message as a one-line title and a body: "Push failed: x" →
/// ("Push failed", "x"); "git pull --ff-only failed:\nfatal: …" → ("git pull
/// --ff-only failed", "fatal: …").
pub(super) fn split_message(msg: &str) -> (String, String) {
    let msg = msg.trim();
    let (first, rest) = msg.split_once('\n').unwrap_or((msg, ""));
    let first = first.trim();
    let (title, inline) = match first.split_once(": ") {
        Some((t, b)) if !t.trim().is_empty() && t.chars().count() <= 60 => (t.trim(), b.trim()),
        _ => (first.trim_end_matches(':').trim(), ""),
    };
    let body: Vec<&str> = [inline, rest.trim()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect();
    (title.to_string(), body.join("\n"))
}

/// Status-bar echo of a notification: the title and the start of the body,
/// short enough not to run into the status-bar widgets (the balloon and the
/// Notifications tool window have the full text).
fn status_text(title: &str, body: &str) -> String {
    const MAX_CHARS: usize = 90;
    let first = body
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let text = if first.is_empty() {
        title.to_string()
    } else {
        format!("{title}: {first}")
    };
    if text.chars().count() <= MAX_CHARS {
        return text;
    }
    let mut short: String = text.chars().take(MAX_CHARS - 1).collect();
    short.push('…');
    short
}

/// Notification group for the message of a background job.
fn background_group(msg: &str) -> &'static str {
    if msg.starts_with("Push")
        || msg.starts_with("Updated")
        || msg.starts_with("Update")
        || msg.starts_with("git")
    {
        "Git"
    } else if msg.starts_with("docker") {
        "Docker"
    } else {
        "Background Tasks"
    }
}

/// `groups` with `group` turned on (`balloons`) or off, sorted.
fn with_group_balloons(groups: &[String], group: &str, balloons: bool) -> Vec<String> {
    let mut out: Vec<String> = groups.iter().filter(|g| *g != group).cloned().collect();
    if !balloons {
        out.push(group.to_string());
    }
    out.sort();
    out
}

impl IdeApp {
    /// Posts a notification: a balloon (unless its group is turned off), an entry
    /// in the Notifications tool window, and the status-bar text.
    pub(super) fn notify(
        &mut self,
        kind: NotificationKind,
        group: &str,
        title: impl Into<String>,
        body: impl Into<String>,
        actions: Vec<(String, NotificationAction)>,
    ) {
        let (title, body) = (title.into(), body.into());
        self.set_status(status_text(&title, &body));
        let id =
            self.notifications
                .notify(notification_clock(), kind, group, &title, &body, actions);
        self.accessibility_notification(id, kind, &title, &body);
    }

    /// An error notification without actions.
    pub(super) fn notify_error(
        &mut self,
        group: &str,
        title: impl Into<String>,
        body: impl Into<String>,
    ) {
        self.notify(NotificationKind::Error, group, title, body, Vec::new());
    }

    /// A run, tool or console was refused because the project is not trusted.
    pub(super) fn notify_safe_mode(&mut self, what: &str) {
        self.notify(
            NotificationKind::Warning,
            "Safe Mode",
            format!("{what} is disabled in safe mode"),
            "This project is not trusted yet, so RustPy does not run its code.",
            vec![(
                "Trust Project".into(),
                NotificationAction::RunAction(Action::TrustProject),
            )],
        );
    }

    /// Something needs an interpreter and the project has none.
    pub(super) fn notify_no_interpreter(&mut self) {
        self.notify(
            NotificationKind::Warning,
            "Python Interpreter",
            "No Python interpreter configured",
            "",
            vec![(
                "Configure Python Interpreter…".into(),
                NotificationAction::OpenSettings("interpreter"),
            )],
        );
    }

    /// The result of a background job (git push, docker): failures become error
    /// notifications, a successful push an info one, anything else a status message.
    pub(super) fn report_background_result(&mut self, msg: String) {
        let group = background_group(&msg);
        if is_failure_message(&msg) {
            let (title, body) = split_message(&msg);
            let actions = if group == "Git" {
                vec![(
                    "Show Git".to_string(),
                    NotificationAction::ShowToolWindow("Git"),
                )]
            } else {
                Vec::new()
            };
            self.notify(NotificationKind::Error, group, title, body, actions);
        } else if msg.starts_with("Pushed") {
            self.notify(NotificationKind::Info, group, msg, "", Vec::new());
        } else {
            self.set_status(msg);
        }
    }

    /// A message from the Git tool window: failures become error notifications.
    pub(super) fn report_git_status(&mut self, msg: String) {
        if is_failure_message(&msg) {
            let (title, body) = split_message(&msg);
            self.notify(
                NotificationKind::Error,
                "Git",
                title,
                body,
                vec![("Show Git".into(), NotificationAction::ShowToolWindow("Git"))],
            );
        } else {
            self.set_status(msg);
        }
    }

    /// Per frame: background work whose failure must not go unnoticed (pip
    /// tasks, Settings › Python Interpreter › Create virtual environment).
    pub(super) fn poll_failure_notifications(&mut self, ctx: &egui::Context) {
        self.poll_package_failures();
        self.poll_interpreter_venv(ctx);
    }

    /// A pip task of the Python Packages tool window that failed. A New Project
    /// setup waiting for its `pip install -r` reports the failure itself.
    fn poll_package_failures(&mut self) {
        if let Some(files) = self.packages_panel.take_lock_notification() {
            self.notify(
                NotificationKind::Info,
                "Python Packages",
                "Dependency files changed",
                format!("{files} changed. Install or sync the project dependencies?"),
                vec![(
                    "Review and install dependencies".into(),
                    NotificationAction::ShowToolWindow("Python Packages"),
                )],
            );
        }
        if self
            .pending_venv
            .as_ref()
            .is_some_and(|s| s.waits_for_pip())
        {
            return;
        }
        if let Some((label, detail)) = self.packages_panel.take_failure() {
            self.notify(
                NotificationKind::Error,
                "Python Packages",
                format!("{label} failed"),
                detail,
                vec![(
                    "Show Python Packages".into(),
                    NotificationAction::ShowToolWindow("Python Packages"),
                )],
            );
        }
    }

    /// Opens Settings on a page by id ("interpreter", "project-structure", "notifications", "appearance").
    pub(super) fn open_settings_page(&mut self, page: &str) {
        self.settings_ui.page = match page {
            "scientific" => settings_ui::SettingsPage::Scientific,
            "interpreter" => settings_ui::SettingsPage::Interpreter,
            "project-structure" => settings_ui::SettingsPage::ProjectStructure,
            "github" => settings_ui::SettingsPage::GitHub,
            "notifications" => settings_ui::SettingsPage::Notifications,
            "todo" => settings_ui::SettingsPage::Todo,
            "accessibility" => settings_ui::SettingsPage::Accessibility,
            "path-variables" => settings_ui::SettingsPage::PathVariables,
            _ => settings_ui::SettingsPage::Appearance,
        };
        self.dialog = Dialog::Settings;
    }

    /// Changes a setting and saves it at once. While the Settings dialog is open
    /// the change also goes into its snapshot, so neither Cancel undoes it nor
    /// does the save write the dialog's unapplied edits.
    pub(super) fn change_setting_now(&mut self, change: impl Fn(&mut Settings)) {
        change(&mut self.settings);
        if let Some(snap) = &mut self.settings_ui.snapshot {
            change(&mut snap.settings);
        }
        if let Err(e) = self.settings_to_persist().save() {
            log::warn!("cannot save the settings: {e}");
        }
    }

    /// The balloons follow the settings (the Notifications page, Cancel, Import).
    fn sync_notification_groups(&mut self) {
        let wanted = &self.settings.notifications.disabled_groups;
        if self.notifications.disabled_groups() != *wanted {
            let wanted = wanted.clone();
            self.notifications.set_disabled_groups(&wanted);
        }
    }

    /// Draws the balloons (after the dialogs, so they stay on top) and runs their actions.
    pub(super) fn draw_notifications(&mut self, ctx: &egui::Context) {
        self.sync_notification_groups();
        let theme = self.theme.clone();
        let anchor = self.tool_notification_anchor(ctx);
        for ev in self
            .notifications
            .show_balloons_at(ctx, &theme, notification_clock(), anchor)
        {
            self.handle_notification_event(ev, ctx);
        }
    }

    /// The Notifications tool window.
    pub(super) fn notifications_view(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme.clone();
        let ctx = ui.ctx().clone();
        for ev in self.notifications.tool_window(ui, &theme) {
            self.handle_notification_event(ev, &ctx);
        }
    }

    pub(super) fn handle_notification_event(&mut self, ev: NotificationEvent, ctx: &egui::Context) {
        match ev {
            NotificationEvent::Action(NotificationAction::RetrySetupWorkspace) => {
                self.retry_setup_workspace_choice();
            }
            NotificationEvent::Action(NotificationAction::GitLog { root, revision }) => {
                self.git_panel.reveal_log_root(root, revision);
                self.bottom = Some(BottomTool::Git);
            }
            NotificationEvent::Action(NotificationAction::GitContinuation {
                root,
                operation,
                action,
            }) => {
                if self.vcs_workspace.mappings.roots.contains(&root) {
                    match rustpy_vcs::operations_workspace::Request::continuation(
                        &operation, &action,
                    ) {
                        Ok(request) => self.git_panel.operations_workspace.queue.push_back(
                            crate::git_jobs::GitOp::BranchNetwork {
                                root,
                                label: request.label,
                                args: request.args,
                            },
                        ),
                        Err(error) => self.set_status(error.to_string()),
                    }
                } else {
                    self.set_status("Open the operation's project before continuing it");
                }
            }
            NotificationEvent::Action(NotificationAction::OpenFile(path, line)) => match line {
                Some(l) => self.goto_file_line(&path, l),
                None => self.open_file(&path),
            },
            NotificationEvent::Action(NotificationAction::RestoreBranch { root, name, oid }) => {
                self.handle_branch_workspace_event(crate::git_panel::branch_workspace::Event {
                    root,
                    command: crate::git_panel::branch_workspace::Command::Local(
                        rustpy_vcs::branches::LocalAction::Restore { branch: name, oid },
                    ),
                })
            }
            NotificationEvent::Action(NotificationAction::RunAction(a)) => {
                self.handle_action(a, ctx)
            }
            NotificationEvent::Action(NotificationAction::OpenSettings(page)) => {
                self.open_settings_page(page)
            }
            NotificationEvent::Action(NotificationAction::InstallRequirements(path)) => {
                let Some(interpreter) = self
                    .project
                    .as_ref()
                    .and_then(|p| p.interpreter.as_ref().map(|i| i.path.clone()))
                else {
                    self.notify_no_interpreter();
                    return;
                };
                self.packages_panel.interpreter = Some(interpreter);
                if let Some(e) = self.packages_panel.install_requirements(&path) {
                    self.notify_error("Python Packages", "Cannot install requirements", e);
                }
                self.bottom = Some(BottomTool::Packages);
            }
            NotificationEvent::Action(NotificationAction::ShowToolWindow(title)) => {
                if let Some(tool) = layout::bottom_tool_by_title(title) {
                    self.bottom = Some(tool);
                }
            }
            NotificationEvent::DisableGroup(g) => {
                self.change_setting_now(|s| {
                    s.notifications.disabled_groups =
                        with_group_balloons(&s.notifications.disabled_groups, &g, false)
                });
                self.set_status(format!(
                    "\"{g}\" notifications now only go to the Notifications tool window"
                ));
            }
            NotificationEvent::EnableGroup(g) => self.change_setting_now(|s| {
                s.notifications.disabled_groups =
                    with_group_balloons(&s.notifications.disabled_groups, &g, true)
            }),
        }
    }

    /// Settings › Appearance & Behavior › Notifications: balloons per group.
    pub(super) fn page_notifications(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme.clone();
        ui.heading(crate::i18n::tr_static("Notifications"));
        ui.label(egui::RichText::new(crate::i18n::tr_static("Notifications show as balloons at the bottom right and are kept in View › Tool Windows › Notifications. Turn balloons off for a group to only log its notifications there (the same as \"Don't show again\" on a balloon).")).color(theme.text_dim));
        ui.add_space(6.0);
        let mut groups: std::collections::BTreeSet<String> =
            KNOWN_GROUPS.iter().map(|g| g.to_string()).collect();
        groups.extend(self.notifications.groups());
        groups.extend(self.settings.notifications.disabled_groups.iter().cloned());
        egui::Grid::new("notification_groups")
            .num_columns(2)
            .striped(true)
            .spacing([24.0, 6.0])
            .show(ui, |ui| {
                ui.label(egui::RichText::new(crate::i18n::tr_static("Group")).strong());
                ui.label(egui::RichText::new(crate::i18n::tr_static("Balloons")).strong());
                ui.end_row();
                for g in groups {
                    let disabled = &mut self.settings.notifications.disabled_groups;
                    let mut balloons = !disabled.contains(&g);
                    ui.label(crate::i18n::tr(&g));
                    if ui
                        .checkbox(&mut balloons, crate::i18n::tr_static("Show balloons"))
                        .changed()
                    {
                        *disabled = with_group_balloons(disabled, &g, balloons);
                    }
                    ui.end_row();
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_are_told_apart_from_results() {
        assert!(is_failure_message("Push failed: authentication required"));
        assert!(is_failure_message(
            "docker ps: Cannot connect to the Docker daemon"
        ));
        assert!(is_failure_message("fatal: not a git repository"));
        assert!(
            is_failure_message("the index is locked; class=Index (10); code=Locked (-14)"),
            "libgit2 errors"
        );
        assert!(!is_failure_message("Pushed: main -> main"));
        assert!(!is_failure_message("docker ps: done"));
        assert!(!is_failure_message("Committed 2 file(s) as 1a2b3c4"));
        assert!(
            !is_failure_message("Pull: error_handler.py | 2 +-"),
            "a successful pull listing a file named error…"
        );
        assert_eq!(background_group("Push failed: x"), "Git");
        assert_eq!(background_group("docker images: done"), "Docker");
        assert_eq!(background_group("Indexing finished"), "Background Tasks");
    }

    #[test]
    fn messages_split_into_title_and_body() {
        assert_eq!(
            split_message("Push failed: authentication required: remote: denied"),
            (
                "Push failed".to_string(),
                "authentication required: remote: denied".to_string()
            )
        );
        assert_eq!(
            split_message(
                "git pull --ff-only failed:\nfatal: Not possible to fast-forward, aborting.\n"
            ),
            (
                "git pull --ff-only failed".to_string(),
                "fatal: Not possible to fast-forward, aborting.".to_string()
            )
        );
        assert_eq!(
            split_message("Cannot create repository"),
            ("Cannot create repository".to_string(), String::new())
        );
        let long = format!("{}: tail", "x".repeat(80));
        assert_eq!(
            split_message(&long).0,
            long,
            "a long first part is not a title"
        );
    }

    #[test]
    fn status_bar_echo_stays_short() {
        assert_eq!(
            status_text("Push failed", "\n  rejected  \nmore"),
            "Push failed: rejected"
        );
        assert_eq!(status_text("Pushed", ""), "Pushed");
        let echo = status_text("Settings not loaded", &"/very/long/path".repeat(20));
        assert_eq!(echo.chars().count(), 90);
        assert!(echo.ends_with('…'));
    }

    #[test]
    fn group_balloons_toggle_in_the_settings_list() {
        let groups = vec!["Docker".to_string()];
        assert_eq!(
            with_group_balloons(&groups, "Git", false),
            vec!["Docker".to_string(), "Git".to_string()]
        );
        assert_eq!(
            with_group_balloons(&groups, "Docker", true),
            Vec::<String>::new()
        );
        assert_eq!(
            with_group_balloons(&groups, "Docker", false),
            groups,
            "turning a group off twice keeps one entry"
        );
    }
}
