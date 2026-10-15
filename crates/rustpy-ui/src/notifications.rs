//! Notifications (roadmap §5.1 "balloons/notifications", §6 "Notifications"
//! tool window): balloons at the bottom right with actions and "Don't show
//! again", and a timeline (the Event Log) to review them later. Info balloons
//! expire, errors stay until they are closed.

use std::collections::BTreeSet;
use std::path::PathBuf;

use egui::{Align2, Color32, Pos2, Sense, Stroke, Vec2};

use crate::actions::Action;
use crate::theme::UiTheme;

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NotificationKind {
    Info,
    Warning,
    Error,
}

impl NotificationKind {
    pub fn color(self, theme: &UiTheme) -> Color32 {
        match self {
            NotificationKind::Info => theme.accent,
            NotificationKind::Warning => theme.warning,
            NotificationKind::Error => theme.error,
        }
    }

    fn glyph(self) -> &'static str {
        match self {
            NotificationKind::Info => "i",
            NotificationKind::Warning => "!",
            NotificationKind::Error => "×",
        }
    }

    /// How long a balloon stays (None = until closed).
    pub fn balloon_secs(self) -> Option<f64> {
        match self {
            NotificationKind::Info => Some(INFO_BALLOON_SECS),
            NotificationKind::Warning => Some(WARNING_BALLOON_SECS),
            NotificationKind::Error => None,
        }
    }
}

/// What a notification link does; the application carries it out.
#[derive(Clone, Debug, PartialEq)]
pub enum NotificationAction {
    GitContinuation {
        root: PathBuf,
        operation: String,
        action: String,
    },
    GitLog {
        root: PathBuf,
        revision: String,
    },
    RetrySetupWorkspace,
    RestoreBranch {
        root: PathBuf,
        name: String,
        oid: String,
    },
    /// Open a file (at a 0-based line).
    OpenFile(PathBuf, Option<usize>),
    RunAction(Action),
    /// Open Settings on a page (see `IdeApp::open_settings_page`).
    OpenSettings(&'static str),
    /// Install a requirements file into the project interpreter.
    InstallRequirements(PathBuf),
    /// Show a bottom tool window by title ("Git", "Python Packages",
    /// "Notifications"); unlike its toggle action it never hides it.
    ShowToolWindow(&'static str),
}

/// Groups the IDE posts to (Settings › Appearance & Behavior › Notifications
/// lists them even before they posted anything).
pub const KNOWN_GROUPS: &[&str] = &[
    "Background Tasks",
    "Docker",
    "External Tools",
    "File Watcher",
    "Git",
    "GitHub",
    "Project Setup",
    "Project Structure",
    "Python Interpreter",
    "Python Packages",
    "Safe Mode",
    "Settings",
];

#[derive(Clone, Debug)]
pub struct Notification {
    pub id: u64,
    /// Notification group ("Git", "Python Packages", …): "Don't show again" applies to it.
    pub group: String,
    pub kind: NotificationKind,
    pub title: String,
    pub body: String,
    pub actions: Vec<(String, NotificationAction)>,
    /// UI time it was (last) posted.
    pub posted: f64,
    /// Wall-clock time for the timeline ("14:03:12").
    pub clock: String,
    /// Captured wall clock; rendered using the current region after locale changes.
    pub timestamp_millis: i64,
    pub read: bool,
    /// The balloon stays until closed, whatever the kind.
    pub sticky: bool,
    /// How many identical notifications were merged into this one.
    pub count: u32,
}

/// A request from a balloon or the tool window.
#[derive(Clone, Debug, PartialEq)]
pub enum NotificationEvent {
    Action(NotificationAction),
    /// "Don't show again": no more balloons for this group (stored in the settings).
    DisableGroup(String),
    /// Balloons for this group are shown again.
    EnableGroup(String),
}

pub const INFO_BALLOON_SECS: f64 = 8.0;
pub const WARNING_BALLOON_SECS: f64 = 15.0;
/// Timeline length; older entries are dropped.
const MAX_ITEMS: usize = 300;
/// Balloons on screen at once; older ones leave the stack (they stay in the timeline).
const MAX_BALLOONS: usize = 4;
const BALLOON_WIDTH: f32 = 380.0;

#[derive(Clone, Debug)]
struct Balloon {
    id: u64,
    /// When the balloon was shown or last hovered (expiry counts from here).
    since: f64,
}

#[derive(Default)]
pub struct NotificationCenter {
    /// Oldest first.
    items: Vec<Notification>,
    balloons: Vec<Balloon>,
    disabled_groups: BTreeSet<String>,
    next_id: u64,
    /// Tool window group filter (None = all groups).
    pub filter: Option<String>,
    category: usize,
    query: String,
    collapsed: BTreeSet<u64>,
    pin: Option<u64>,
    autoscroll: bool,
    last_visible: Option<u64>,
}

impl NotificationCenter {
    pub fn set_disabled_groups(&mut self, groups: &[String]) {
        self.disabled_groups = groups.iter().cloned().collect();
        self.balloons.retain(|b| {
            self.items
                .iter()
                .find(|n| n.id == b.id)
                .is_none_or(|n| !self.disabled_groups.contains(&n.group))
        });
    }

    pub fn disabled_groups(&self) -> Vec<String> {
        self.disabled_groups.iter().cloned().collect()
    }

    pub fn is_group_disabled(&self, group: &str) -> bool {
        self.disabled_groups.contains(group)
    }

    /// Posts a notification at UI time `now` and shows it as a balloon unless its
    /// group is disabled. An identical notification whose balloon is still up is
    /// merged into it (its count goes up) instead of stacking. Returns the id.
    pub fn notify(
        &mut self,
        now: f64,
        kind: NotificationKind,
        group: &str,
        title: &str,
        body: &str,
        actions: Vec<(String, NotificationAction)>,
    ) -> u64 {
        if let Some(n) = self.items.last_mut() {
            let showing = self.balloons.iter().any(|b| b.id == n.id);
            if showing && n.kind == kind && n.group == group && n.title == title && n.body == body {
                n.count += 1;
                n.posted = now;
                n.read = false;
                n.clock = clock_now();
                n.timestamp_millis = chrono::Local::now().timestamp_millis();
                let id = n.id;
                if let Some(b) = self.balloons.iter_mut().find(|b| b.id == id) {
                    b.since = now;
                }
                return id;
            }
        }
        self.next_id += 1;
        let id = self.next_id;
        self.items.push(Notification {
            id,
            group: group.to_string(),
            kind,
            title: title.to_string(),
            body: body.to_string(),
            actions,
            posted: now,
            clock: clock_now(),
            timestamp_millis: chrono::Local::now().timestamp_millis(),
            read: false,
            sticky: false,
            count: 1,
        });
        if self.items.len() > MAX_ITEMS {
            let drop = self.items.len() - MAX_ITEMS;
            let gone: Vec<u64> = self.items.drain(..drop).map(|n| n.id).collect();
            self.balloons.retain(|b| !gone.contains(&b.id));
            self.collapsed.retain(|id| !gone.contains(id));
        }
        if !self.disabled_groups.contains(group) {
            self.balloons.push(Balloon { id, since: now });
            if self.balloons.len() > MAX_BALLOONS {
                let extra = self.balloons.len() - MAX_BALLOONS;
                self.balloons.drain(..extra);
            }
        }
        id
    }

    /// Makes the balloon of `id` stay until it is closed.
    pub fn set_sticky(&mut self, id: u64) {
        if let Some(n) = self.items.iter_mut().find(|n| n.id == id) {
            n.sticky = true;
        }
    }

    pub fn items(&self) -> &[Notification] {
        &self.items
    }

    pub fn get(&self, id: u64) -> Option<&Notification> {
        self.items.iter().find(|n| n.id == id)
    }

    /// Ids of the balloons on screen, oldest first.
    pub fn balloon_ids(&self) -> Vec<u64> {
        self.balloons.iter().map(|b| b.id).collect()
    }

    pub fn unread(&self) -> usize {
        self.items.iter().filter(|n| !n.read).count()
    }

    /// Unread errors (the status-bar bell turns red).
    pub fn unread_errors(&self) -> usize {
        self.items
            .iter()
            .filter(|n| !n.read && n.kind == NotificationKind::Error)
            .count()
    }

    pub fn mark_all_read(&mut self) {
        for n in &mut self.items {
            n.read = true;
        }
    }

    /// Clears the timeline and the balloons.
    pub fn clear(&mut self) {
        self.items.clear();
        self.balloons.clear();
        self.collapsed.clear();
        self.pin = None;
    }

    /// Closes a balloon (the entry stays in the timeline, read).
    pub fn dismiss(&mut self, id: u64) {
        self.balloons.retain(|b| b.id != id);
        if let Some(n) = self.items.iter_mut().find(|n| n.id == id) {
            n.read = true;
        }
    }

    /// Stops showing balloons of `group` (its notifications still reach the timeline).
    pub fn disable_group(&mut self, group: &str) {
        self.disabled_groups.insert(group.to_string());
        let ids: Vec<u64> = self
            .items
            .iter()
            .filter(|n| n.group == group)
            .map(|n| n.id)
            .collect();
        self.balloons.retain(|b| !ids.contains(&b.id));
    }

    pub fn enable_group(&mut self, group: &str) {
        self.disabled_groups.remove(group);
    }

    /// Removes the balloons whose time is up: info after [`INFO_BALLOON_SECS`],
    /// warnings after [`WARNING_BALLOON_SECS`]; errors and sticky ones stay.
    pub fn expire(&mut self, now: f64) {
        let items = &self.items;
        self.balloons
            .retain(|b| match items.iter().find(|n| n.id == b.id) {
                Some(n) if n.sticky => true,
                Some(n) => n
                    .kind
                    .balloon_secs()
                    .is_none_or(|secs| now - b.since < secs),
                None => false,
            });
    }

    /// Seconds until the next balloon expires (to schedule a repaint).
    pub fn next_expiry(&self, now: f64) -> Option<f64> {
        self.balloons
            .iter()
            .filter_map(|b| {
                let n = self.get(b.id)?;
                if n.sticky {
                    return None;
                }
                n.kind.balloon_secs().map(|s| (b.since + s - now).max(0.0))
            })
            .min_by(|a, b| a.total_cmp(b))
    }

    /// Groups that have notifications in the timeline or are disabled.
    pub fn groups(&self) -> Vec<String> {
        let mut g: BTreeSet<String> = self.items.iter().map(|n| n.group.clone()).collect();
        g.extend(self.disabled_groups.iter().cloned());
        g.into_iter().collect()
    }

    /// Draws the balloons at the bottom right of the window.
    pub fn show_balloons(
        &mut self,
        ctx: &egui::Context,
        theme: &UiTheme,
        now: f64,
    ) -> Vec<NotificationEvent> {
        self.show_balloons_at(ctx, theme, now, None)
    }

    /// Anchor the notification stack to the owning tool's actual stripe button.
    pub fn show_balloons_at(
        &mut self,
        ctx: &egui::Context,
        theme: &UiTheme,
        now: f64,
        anchor: Option<Pos2>,
    ) -> Vec<NotificationEvent> {
        self.expire(now);
        let mut events = Vec::new();
        if self.balloons.is_empty() {
            return events;
        }
        let mut close: Vec<u64> = Vec::new();
        let mut hovered: Vec<u64> = Vec::new();
        let shown: Vec<Notification> = self
            .balloons
            .iter()
            .filter_map(|b| self.get(b.id).cloned())
            .collect();
        let area =
            egui::Area::new(egui::Id::new("notification_balloons")).order(egui::Order::Foreground);
        let area = if let Some(pos) = anchor {
            area.fixed_pos(pos).constrain(true)
        } else {
            area.anchor(Align2::RIGHT_BOTTOM, Vec2::new(-12.0, -34.0))
        };
        area.show(ctx, |ui| {
            ui.set_width(BALLOON_WIDTH);
            for n in &shown {
                let accent = n.kind.color(theme);
                let frame = egui::Frame::popup(ui.style()).fill(theme.panel_bg).stroke(Stroke::new(1.0, accent.gamma_multiply(0.8))).inner_margin(egui::Margin::same(10));
                let resp = frame
                    .show(ui, |ui| {
                        ui.set_width(BALLOON_WIDTH - 20.0);
                        ui.horizontal(|ui| {
                            kind_badge(ui, n.kind, theme);
                            let title = if n.count > 1 { format!("{} ({})", crate::i18n::tr(&n.title), n.count) } else { crate::i18n::tr(&n.title).into_owned() };
                            ui.add(egui::Label::new(egui::RichText::new(title).strong().color(theme.text)).wrap());
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                                if ui.add(egui::Button::new(egui::RichText::new(crate::i18n::tr_static("×")).color(theme.text_dim)).frame(false)).on_hover_text("Close").clicked() {
                                    close.push(n.id);
                                }
                            });
                        });
                        if !n.body.is_empty() {
                            ui.add(egui::Label::new(egui::RichText::new(truncate_lines(&crate::i18n::tr(&n.body),6)).color(theme.text)).wrap());
                        }
                        ui.horizontal_wrapped(|ui| {
                            for (label, action) in &n.actions {
                                if ui.link(egui::RichText::new(crate::i18n::tr(label)).color(theme.accent)).clicked() {
                                    events.push(NotificationEvent::Action(action.clone()));
                                    close.push(n.id);
                                }
                            }
                            if ui.link(egui::RichText::new(crate::i18n::tr_static("Don't show again")).color(theme.text_dim)).on_hover_text(format!("No more balloons for \"{}\" notifications (they still appear in View › Tool Windows › Notifications)", n.group)).clicked() {
                                events.push(NotificationEvent::DisableGroup(n.group.clone()));
                            }
                        });
                    })
                    .response;
                if resp.contains_pointer() {
                    hovered.push(n.id);
                }
                ui.add_space(6.0);
            }
        });
        for b in &mut self.balloons {
            if hovered.contains(&b.id) {
                b.since = now;
            }
        }
        for id in close {
            self.dismiss(id);
        }
        for ev in &events {
            if let NotificationEvent::DisableGroup(g) = ev {
                self.disable_group(g);
            }
        }
        if let Some(t) = self.next_expiry(now) {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(t + 0.05));
        }
        events
    }

    /// The Notifications tool window: timeline (newest first), Mark all as read,
    /// Clear all and a group filter. Showing it marks the entries read.
    pub fn tool_window(&mut self, ui: &mut egui::Ui, theme: &UiTheme) -> Vec<NotificationEvent> {
        let mut events = Vec::new();
        ui.horizontal(|ui| {
            let unread = self.unread();
            ui.label(
                egui::RichText::new(crate::i18n::tr_fmt(
                    "{n} notification(s), {unread} unread",
                    &[("n", &self.items.len()), ("unread", &unread)],
                ))
                .color(theme.text_dim),
            );
            if ui
                .add_enabled(
                    unread > 0,
                    egui::Button::new(crate::i18n::tr_static("Mark All as Read")),
                )
                .clicked()
            {
                self.mark_all_read();
            }
            if ui
                .add_enabled(
                    !self.items.is_empty(),
                    egui::Button::new(crate::i18n::tr_static("Clear All")),
                )
                .clicked()
            {
                self.clear();
            }
            let groups = self.groups();
            let current = self.filter.clone().unwrap_or_else(|| "All groups".into());
            egui::ComboBox::from_id_salt("notification_group_filter")
                .selected_text(crate::i18n::tr(&current))
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(
                            self.filter.is_none(),
                            crate::i18n::tr_static("All groups"),
                        )
                        .clicked()
                    {
                        self.filter = None;
                    }
                    for g in &groups {
                        if ui
                            .selectable_label(self.filter.as_deref() == Some(g.as_str()), g)
                            .clicked()
                        {
                            self.filter = Some(g.clone());
                        }
                    }
                });
            if !self.disabled_groups.is_empty() {
                ui.menu_button(crate::i18n::tr_static("Balloons Off"), |ui| {
                    ui.label(
                        egui::RichText::new(crate::i18n::tr_static(
                            "These groups only log to this window:",
                        ))
                        .color(theme.text_dim)
                        .small(),
                    );
                    for g in self.disabled_groups.clone() {
                        if ui
                            .button(crate::i18n::tr_fmt(
                                "Show balloons for {group}",
                                &[("group", &g)],
                            ))
                            .clicked()
                        {
                            self.enable_group(&g);
                            events.push(NotificationEvent::EnableGroup(g));
                            ui.close();
                        }
                    }
                });
            }
        });
        ui.horizontal_wrapped(|ui| {
            for (category, label) in [(0, "Timeline"), (1, "Important"), (2, "Suggestions")] {
                ui.selectable_value(&mut self.category, category, label);
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.query).hint_text("Speed search notifications"),
            );
            if ui.button("Expand all").clicked() {
                self.collapsed.clear();
            }
            if ui.button("Collapse all").clicked() {
                self.collapsed = self.items.iter().map(|item| item.id).collect();
            }
            let mut pin = self.pin.is_some();
            if ui.checkbox(&mut pin, "Pin timeline").changed() {
                self.pin = pin.then(|| self.items.last().map_or(0, |item| item.id));
            }
            ui.checkbox(&mut self.autoscroll, "Autoscroll to latest");
            if ui.link("Notification settings…").clicked() {
                events.push(NotificationEvent::Action(NotificationAction::OpenSettings(
                    "notifications",
                )));
            }
        });
        ui.separator();
        let filter = self.filter.clone();
        let query = self.query.clone();
        let category = self.category;
        let cutoff = self.pin;
        let mut read = Vec::new();
        let newest = self.items.last().map(|item| item.id);
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("notifications_timeline")
            .auto_shrink([false, false]);
        if self.autoscroll && cutoff.is_none() && newest != self.last_visible {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        self.last_visible = newest;
        scroll.show(ui, |ui| {
            if self.items.is_empty() {ui.label(egui::RichText::new(crate::i18n::tr_static("No notifications yet. Errors, warnings and results of background tasks appear here.")).color(theme.text_dim));}
            for n in self.items.iter().rev().filter(|n| filter.as_ref().is_none_or(|f| *f == n.group)
                && cutoff.is_none_or(|cutoff|n.id<=cutoff)
                && notification_category(n,category)
                && crate::project_tree::speed_search_matches(&format!("{} {} {}",n.group,n.title,n.body),&query)) {
                let expanded=!self.collapsed.contains(&n.id);
                ui.horizontal(|ui| {
                    if ui.small_button(if expanded{"▾"}else{"▸"}).clicked(){if expanded{self.collapsed.insert(n.id);}else{self.collapsed.remove(&n.id);}}
                    kind_badge(ui,n.kind,theme);
                    ui.label(egui::RichText::new(rustpy_i18n::regional::time_millis(n.timestamp_millis)).color(theme.text_dim).monospace());
                    ui.label(egui::RichText::new(crate::i18n::tr(&n.group)).color(theme.text_dim));
                    let mut title=egui::RichText::new(if n.count>1{format!("{} ({})",crate::i18n::tr(&n.title),n.count)}else{crate::i18n::tr(&n.title).into_owned()}).color(theme.text);
                    if !n.read{title=title.strong();}
                    ui.add(egui::Label::new(title).wrap());
                    if !n.read && ui.small_button("Mark read").clicked(){read.push(n.id);}
                });
                if expanded {
                    if !n.body.is_empty(){ui.horizontal(|ui|{ui.add_space(22.0);ui.add(egui::Label::new(egui::RichText::new(crate::i18n::tr(&n.body)).color(theme.text)).wrap());});}
                    ui.horizontal_wrapped(|ui|{ui.add_space(22.0);for(label,action)in &n.actions{if ui.link(egui::RichText::new(crate::i18n::tr(label)).color(theme.accent)).clicked(){read.push(n.id);events.push(NotificationEvent::Action(action.clone()));}}});
                }
                ui.add_space(4.0);
            }
        });
        for id in read {
            self.dismiss(id);
        }
        events
    }
}

fn notification_category(notification: &Notification, category: usize) -> bool {
    match category {
        1 => notification.kind != NotificationKind::Info || notification.sticky,
        2 => notification.kind == NotificationKind::Info && !notification.actions.is_empty(),
        _ => true,
    }
}

fn kind_badge(ui: &mut egui::Ui, kind: NotificationKind, theme: &UiTheme) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
    let c = rect.center();
    ui.painter().circle_filled(c, 7.5, kind.color(theme));
    ui.painter().text(
        Pos2::new(c.x, c.y),
        Align2::CENTER_CENTER,
        kind.glyph(),
        egui::FontId::proportional(10.5),
        Color32::WHITE,
    );
}

fn truncate_lines(text: &str, max: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= max {
        return text.to_string();
    }
    format!("{}\n…", lines[..max].join("\n"))
}

fn clock_now() -> String {
    rustpy_i18n::regional::clock_now()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn post(
        c: &mut NotificationCenter,
        now: f64,
        kind: NotificationKind,
        group: &str,
        title: &str,
    ) -> u64 {
        c.notify(now, kind, group, title, "", Vec::new())
    }

    #[test]
    fn info_expires_errors_stay() {
        let mut c = NotificationCenter::default();
        let info = post(&mut c, 0.0, NotificationKind::Info, "Git", "Pushed");
        let warn = post(
            &mut c,
            0.0,
            NotificationKind::Warning,
            "Safe Mode",
            "Not trusted",
        );
        let err = post(&mut c, 0.0, NotificationKind::Error, "Git", "Push failed");
        assert_eq!(c.balloon_ids(), vec![info, warn, err]);
        assert_eq!(c.next_expiry(1.0), Some(INFO_BALLOON_SECS - 1.0));
        c.expire(INFO_BALLOON_SECS + 0.1);
        assert_eq!(c.balloon_ids(), vec![warn, err], "info balloons expire");
        c.expire(1000.0);
        assert_eq!(c.balloon_ids(), vec![err], "errors stay until closed");
        assert_eq!(c.next_expiry(1000.0), None);
        assert_eq!(c.items().len(), 3, "expired balloons stay in the timeline");
        assert_eq!(c.unread(), 3);
        assert_eq!(c.unread_errors(), 1);
        c.dismiss(err);
        assert!(c.balloon_ids().is_empty());
        assert_eq!(c.unread(), 2, "closing a balloon marks it read");
        let sticky = post(&mut c, 2000.0, NotificationKind::Info, "Setup", "Sticky");
        c.set_sticky(sticky);
        c.expire(5000.0);
        assert_eq!(c.balloon_ids(), vec![sticky]);
        c.mark_all_read();
        assert_eq!(c.unread(), 0);
        c.clear();
        assert!(c.items().is_empty() && c.balloon_ids().is_empty());
    }

    #[test]
    fn dont_show_again_suppresses_balloons_not_the_log() {
        let mut c = NotificationCenter::default();
        let first = post(
            &mut c,
            0.0,
            NotificationKind::Error,
            "Docker",
            "docker ps failed",
        );
        c.disable_group("Docker");
        assert!(c.balloon_ids().is_empty(), "the group's balloons close");
        post(
            &mut c,
            1.0,
            NotificationKind::Error,
            "Docker",
            "docker images failed",
        );
        assert!(c.balloon_ids().is_empty());
        assert_eq!(c.items().len(), 2);
        assert!(c.items().iter().any(|n| n.id == first));
        assert_eq!(c.disabled_groups(), vec!["Docker".to_string()]);
        let git = post(&mut c, 2.0, NotificationKind::Info, "Git", "Pushed");
        assert_eq!(c.balloon_ids(), vec![git], "other groups are not affected");
        c.enable_group("Docker");
        let again = post(
            &mut c,
            3.0,
            NotificationKind::Error,
            "Docker",
            "docker ps failed",
        );
        assert!(c.balloon_ids().contains(&again));
        c.set_disabled_groups(&["Git".to_string()]);
        assert_eq!(
            c.balloon_ids(),
            vec![again],
            "loading the settings closes balloons of disabled groups"
        );
        assert_eq!(c.groups(), vec!["Docker".to_string(), "Git".to_string()]);
    }

    #[test]
    fn repeats_merge_and_old_balloons_leave_the_stack() {
        let mut c = NotificationCenter::default();
        let a = post(
            &mut c,
            0.0,
            NotificationKind::Error,
            "File Watchers",
            "black failed",
        );
        let b = post(
            &mut c,
            1.0,
            NotificationKind::Error,
            "File Watchers",
            "black failed",
        );
        assert_eq!(
            a, b,
            "an identical notification with its balloon up is merged"
        );
        assert_eq!(c.items().len(), 1);
        assert_eq!(c.items()[0].count, 2);
        for i in 0..6 {
            post(
                &mut c,
                2.0 + i as f64,
                NotificationKind::Error,
                "Run",
                &format!("failure {i}"),
            );
        }
        assert_eq!(c.balloon_ids().len(), MAX_BALLOONS);
        assert!(
            !c.balloon_ids().contains(&a),
            "the oldest balloons go first"
        );
        assert_eq!(c.items().len(), 7);
        for i in 0..(MAX_ITEMS + 5) {
            post(
                &mut c,
                100.0 + i as f64,
                NotificationKind::Info,
                "Bulk",
                &format!("n{i}"),
            );
        }
        assert_eq!(c.items().len(), MAX_ITEMS);
        assert!(c.balloon_ids().iter().all(|id| c.get(*id).is_some()));
    }
}

#[cfg(test)]
mod timeline_fixtures {
    use super::*;
    #[test]
    fn categories_use_actual_severity_sticky_state_and_suggested_actions() {
        let mut center = NotificationCenter::default();
        let info = center.notify(
            0.0,
            NotificationKind::Info,
            "Build",
            "Done",
            "Built",
            vec![],
        );
        let warning = center.notify(
            1.0,
            NotificationKind::Warning,
            "Build",
            "Failed",
            "Read details",
            vec![],
        );
        assert!(!notification_category(center.get(info).unwrap(), 1));
        assert!(notification_category(center.get(warning).unwrap(), 1));
        assert!(!notification_category(center.get(info).unwrap(), 2));
        center
            .items
            .iter_mut()
            .find(|item| item.id == info)
            .unwrap()
            .actions
            .push((
                "Settings".into(),
                NotificationAction::OpenSettings("notifications"),
            ));
        assert!(notification_category(center.get(info).unwrap(), 2));
        center.set_sticky(info);
        assert!(notification_category(center.get(info).unwrap(), 1));
        assert_eq!(center.unread(), 2);
        center.mark_all_read();
        assert_eq!(center.unread(), 0);
        center.collapsed.insert(info);
        center.pin = Some(info);
        center.clear();
        assert!(center.collapsed.is_empty() && center.pin.is_none());
    }
}

#[cfg(test)]
mod timeline_ui_fixtures {
    use super::*;
    #[test]
    fn opening_timeline_preserves_unread_and_exposes_real_category_and_settings_controls() {
        let mut center = NotificationCenter::default();
        center.notify(
            0.0,
            NotificationKind::Warning,
            "Git",
            "Review failed",
            "Details",
            vec![],
        );
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, 800.0),
                )),
                ..Default::default()
            },
            |ui| {
                center.tool_window(ui, &UiTheme::dark());
            },
        );
        for label in [
            "Timeline",
            "Important",
            "Suggestions",
            "Expand all",
            "Collapse all",
            "Mark All as Read",
            "Notification settings…",
        ] {
            assert!(output.shapes.iter().any(|shape|matches!(&shape.shape,egui::Shape::Text(text) if text.galley.text()==label)),"missing actual event-log control {label}");
        }
        assert_eq!(center.unread(), 1);
        output.drop_without_applying_deltas();
    }
}
