//! PHP-only Rename entry point; Python's semantic rename dialogs are optional.
use super::*;

impl IdeApp {
    pub(super) fn open_rename(&mut self, _force_dialog: bool, _seed: Option<String>) {
        if self.php_refactor_action(Action::Rename) {
            return;
        }
        self.set_status("No renamable PHP symbol at the caret");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_php_rename_entry_point_remains_available() {
        let _: fn(&mut IdeApp, bool, Option<String>) = IdeApp::open_rename;
        let _: fn(&mut IdeApp, Action) -> bool = IdeApp::php_refactor_action;
    }
}
