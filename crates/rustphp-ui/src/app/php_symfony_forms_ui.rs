//! Native indexed Symfony form option completion and declaration navigation.
use super::*;
use rustphp_semantic::php::symfony_forms;
impl IdeApp {
    fn symfony_form_context(&mut self, offset: usize) -> Option<symfony_forms::FormContext> {
        let i = self.php_native_tab()?;
        let path = self.tabs[i].state.path.clone()?;
        // Use the same project/enable/safe-mode metadata policy as Symfony's
        // other reference providers; this helper itself never runs project PHP.
        self.symfony_project()?;
        let db = self.php_db();
        db.set_overlay(path.clone(), &self.tabs[i].state.doc.text());
        symfony_forms::context(&db, &path, offset)
    }
    pub(super) fn open_symfony_form_options_completion(&mut self, explicit: bool) -> bool {
        let Some(i) = self.active else { return false };
        let caret = usize::from(self.tabs[i].state.primary().head());
        let Some(context) = self.symfony_form_context(caret) else {
            return false;
        };
        let db = self.php_db();
        let prefix = context.prefix.to_ascii_lowercase();
        let items: Vec<_> = symfony_forms::options(&db, &context.type_class)
            .into_iter()
            .filter(|o| o.name.to_ascii_lowercase().starts_with(&prefix))
            .map(|o| CompletionItem {
                label: o.name.as_str().into(),
                insert: o
                    .name
                    .replace('\\', "\\\\")
                    .replace(context.quote, &format!("\\{}", context.quote))
                    .replace('$', if context.quote == '"' { "\\$" } else { "$" }),
                detail: o.owner,
                kind: CompletionKind::Property,
                caret_offset: None,
                priority: 0,
            })
            .collect();
        // A proven form with no static options is a handled context; generic
        // Symfony all-option suggestions would be misleading here.
        if items.is_empty() {
            self.completion.visible = false;
            self.completion_ui.due = None;
            return true;
        }
        let tab = &self.tabs[i];
        self.completion = CompletionPopup {
            visible: true,
            imports: vec![None; items.len()],
            items,
            selected: if self.settings.completion.preselect_first {
                0
            } else {
                usize::MAX
            },
            prefix_start: context.range.start(),
            doc_version: tab.state.doc.version(),
            caret: tab.state.primary().head(),
            rect: None,
            explicit,
        };
        self.import_completion = None;
        self.completion_ui.due = None;
        true
    }
    pub(super) fn symfony_form_option_navigation(&mut self, offset: TextSize) -> bool {
        let Some(context) = self.symfony_form_context(usize::from(offset)) else {
            return false;
        };
        let name = &context.name;
        let db = self.php_db();
        if let Some(option) = symfony_forms::options(&db, &context.type_class)
            .into_iter()
            .find(|o| &o.name == name)
        {
            self.navigate_to(&option.location.path, option.location.range);
        }
        true
    }
}
