//! Recover modified Copy chords swallowed by the native clipboard transport.

#[derive(Default)]
pub(super) struct ClipboardShortcuts {
    modifiers: egui::Modifiers,
}

impl ClipboardShortcuts {
    pub(super) fn normalize(&mut self, raw: &mut egui::RawInput) {
        for event in &mut raw.events {
            match event {
                egui::Event::ModifiersChanged(modifiers) | egui::Event::Key { modifiers, .. } => {
                    self.modifiers = *modifiers
                }
                egui::Event::WindowFocused(false) => self.modifiers = egui::Modifiers::NONE,
                egui::Event::Copy
                    if self.modifiers.command && (self.modifiers.alt || self.modifiers.shift) =>
                {
                    *event = egui::Event::Key {
                        key: egui::Key::C,
                        physical_key: Some(egui::Key::C),
                        pressed: true,
                        repeat: false,
                        modifiers: self.modifiers,
                    };
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_copy_remains_a_clipboard_event() {
        let mut state = ClipboardShortcuts::default();
        let mut raw = egui::RawInput {
            events: vec![
                egui::Event::ModifiersChanged(egui::Modifiers::CTRL),
                egui::Event::Copy,
            ],
            ..Default::default()
        };
        state.normalize(&mut raw);
        assert!(matches!(raw.events[1], egui::Event::Copy));
    }

    #[test]
    fn modifiers_survive_frames_but_focus_loss_clears_them() {
        let mut state = ClipboardShortcuts::default();
        let modifiers = egui::Modifiers::CTRL | egui::Modifiers::SHIFT | egui::Modifiers::COMMAND;
        let mut raw = egui::RawInput {
            events: vec![egui::Event::ModifiersChanged(modifiers)],
            ..Default::default()
        };
        state.normalize(&mut raw);
        raw.events = vec![egui::Event::Copy];
        state.normalize(&mut raw);
        assert!(
            matches!(raw.events[0], egui::Event::Key { key: egui::Key::C, pressed: true, modifiers: actual, .. } if actual == modifiers)
        );
        raw.events = vec![egui::Event::WindowFocused(false), egui::Event::Copy];
        state.normalize(&mut raw);
        assert!(matches!(raw.events[1], egui::Event::Copy));
    }
}
