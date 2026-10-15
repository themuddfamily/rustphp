use super::workspace::*;
use rustpy_db::workspace::*;
impl DatabaseWorkspace {
    pub(super) fn properties_ui(&mut self, ui: &mut egui::Ui) {
        if !self.properties {
            return;
        }
        egui::CollapsingHeader::new("Data Source Properties → Options → Introspection").default_open(true).show(ui,|ui|{
        ui.horizontal(|ui|{let name_label=ui.label("Name");ui.add(egui::TextEdit::singleline(&mut self.draft.name).id_salt("database-source-name")).labelled_by(name_label.id);egui::ComboBox::from_id_salt("database-dialect").selected_text(format!("{:?}",self.draft.dialect)).show_ui(ui,|ui|{for d in Dialect::ALL{ui.selectable_value(&mut self.draft.dialect,*d,format!("{d:?}"));}});ui.checkbox(&mut self.draft.ddl_only,"Offline DDL data source");});
        if self.draft.dialect==Dialect::Sqlite||self.draft.ddl_only{let mut file=self.draft.file.display().to_string();ui.horizontal(|ui|{let file_label=ui.label("File");if ui.add(egui::TextEdit::singleline(&mut file).id_salt("database-source-file")).labelled_by(file_label.id).changed(){self.draft.file=file.into();}});}else{
            ui.label("External SQL/document sources use a registered native ODBC driver. MongoDB/Redis/Cassandra need a vendor SQL/ODBC driver; install it outside RustPy. H2 and Big Data Tools have no built-in adapter.");
            ui.horizontal(|ui|{ui.label("Driver");ui.text_edit_singleline(&mut self.draft.driver);if ui.button("List installed drivers").clicked()&&self.drivers.is_none(){let(tx,rx)=std::sync::mpsc::sync_channel(1);self.drivers=Some(rx);let _=std::thread::Builder::new().name("database-drivers".into()).spawn(move||{let result=(||->anyhow::Result<Vec<String>>{let env=odbc_api_for_ui_drivers()?;Ok(env)})().map_err(|e|e.to_string());let _=tx.send(result);});}});
            for name in &self.driver_names{if ui.selectable_label(self.draft.driver==*name,name).clicked(){self.draft.driver=name.clone();}}
            ui.horizontal(|ui|{ui.label("Host");ui.text_edit_singleline(&mut self.draft.host);ui.label("Port");ui.add(egui::DragValue::new(&mut self.draft.port));});ui.horizontal(|ui|{ui.label("Database / project");ui.text_edit_singleline(&mut self.draft.database);ui.label("User");ui.text_edit_singleline(&mut self.draft.user);});
            ui.horizontal(|ui|{ui.label("Session password / token");ui.add(egui::TextEdit::singleline(&mut self.secret).password(true));});
            ui.label("Driver options as JSON: SSL certificate paths, verification, warehouse, authentication mode, DSN. Never store passwords/tokens here. Exact option names are driver-specific.");ui.add(egui::TextEdit::multiline(&mut self.options).code_editor().desired_rows(3));
            let mut tunnel=self.draft.ssh.is_some();if ui.checkbox(&mut tunnel,"SSH tunnel (strict known-host verification, key/agent authentication)").changed(){self.draft.ssh=tunnel.then(Default::default);}
if let Some(t)=&mut self.draft.ssh{ui.horizontal(|ui|{ui.label("user@host");ui.text_edit_singleline(&mut t.destination);ui.label("Local port");ui.add(egui::DragValue::new(&mut t.local_port));});ui.horizontal(|ui|{ui.label("Remote DB host");ui.text_edit_singleline(&mut t.remote_host);ui.label("Remote port");ui.add(egui::DragValue::new(&mut t.remote_port));});let mut identity=t.identity.display().to_string();if ui.add(egui::TextEdit::singleline(&mut identity).hint_text("SSH identity file (optional)")).changed(){t.identity=identity.into();}let mut known=t.known_hosts.display().to_string();if ui.add(egui::TextEdit::singleline(&mut known).hint_text("Known hosts file (optional; OpenSSH default otherwise)")).changed(){t.known_hosts=known.into();}}
        }
        ui.checkbox(&mut self.draft.read_only,"Read-only");let mut schemas=self.draft.schemas.join(",");ui.horizontal(|ui|{ui.label("Schemas… (comma separated; empty = all)");if ui.text_edit_singleline(&mut schemas).changed(){self.draft.schemas=schemas.split(',').map(str::trim).filter(|s|!s.is_empty()).map(str::to_string).collect();}});ui.horizontal(|ui|{ui.label("Introspection object limit");ui.add(egui::DragValue::new(&mut self.draft.introspection_depth).range(0..=10000));ui.label("0 uses the workspace limit");});
        ui.horizontal(|ui|{if ui.button("Save properties").clicked(){if !self.options.trim().is_empty(){match serde_json::from_str(&self.options){Ok(v)=>self.draft.options=v,Err(e)=>{self.last_error=e.to_string();return;}}}
if (self.draft.dialect==Dialect::Sqlite||self.draft.ddl_only)&&self.draft.file.is_relative(){if let Some(root)=&self.root{self.draft.file=root.join(&self.draft.file);}}
if let Err(e)=self.draft.validate(){self.last_error=e.to_string();return;}
if let Some(old)=self.model.sources.iter_mut().find(|s|s.id==self.draft.id){*old=self.draft.clone();}else{self.model.sources.push(self.draft.clone());}self.selected=Some(self.draft.id);self.save();self.properties=false;}
if ui.button("Close").clicked(){self.properties=false;}});
    });
    }
    pub(super) fn settings_ui(&mut self, ui: &mut egui::Ui) {
        egui::CollapsingHeader::new("Database → Settings").default_open(true).show(ui,|ui|{
        let s=&mut self.model.settings;ui.horizontal(|ui|{ui.label("Result limit");ui.add(egui::DragValue::new(&mut s.result_limit).range(1..=100000));ui.label("Show first N / page");ui.add(egui::DragValue::new(&mut s.page_size).range(1..=10000));ui.label("Timeout seconds");ui.add(egui::DragValue::new(&mut s.timeout_seconds).range(1..=300));});ui.checkbox(&mut s.auto_commit,"Auto-commit for new consoles (transaction control remains per console)");ui.checkbox(&mut s.allow_local,"Enable local data sources");ui.horizontal(|ui|{ui.label("User parameter prefix");ui.text_edit_singleline(&mut s.parameter_prefix);});for (label,path) in [("Scripts directory",&mut s.scripts_directory),("Extractors directory",&mut s.extractors_directory)]{let mut text=path.display().to_string();ui.horizontal(|ui|{ui.label(label);if ui.text_edit_singleline(&mut text).changed(){*path=text.into();}});}
        ui.separator();ui.label("SQL dialect / resolution scopes (longest file or folder path wins)");ui.text_edit_singleline(&mut self.scope_path);if ui.button("Assign selected source to scope").clicked(){if let Some(source)=self.model.sources.iter().find(|s|Some(s.id)==self.selected){let path=self.root.as_ref().map(|r|r.join(&self.scope_path)).unwrap_or_else(||self.scope_path.clone().into());self.model.settings.scopes.retain(|s|s.path!=path);self.model.settings.scopes.push(Scope{path,source:source.id,dialect:source.dialect});}}let mut remove=None;for(index,scope)in self.model.settings.scopes.iter().enumerate(){ui.horizontal(|ui|{ui.label(format!("{} → {:?} / source {}",scope.path.display(),scope.dialect,scope.source));if ui.small_button("Remove").clicked(){remove=Some(index);}});}
if let Some(index)=remove{self.model.settings.scopes.remove(index);}
        ui.label("Custom extractors: JSON array of {name, program, arguments}. Programs receive exported JSON on stdin, write extracted output to stdout; explicit Run only.");let mut extractors=serde_json::to_string_pretty(&self.model.settings.extractors).unwrap_or_default();if ui.add(egui::TextEdit::multiline(&mut extractors).desired_rows(3)).changed(){match serde_json::from_str(&extractors){Ok(v)=>self.model.settings.extractors=v,Err(e)=>self.last_error=e.to_string()}}
        if ui.button("Save database settings").clicked(){self.save();}});
    }
}
fn odbc_api_for_ui_drivers() -> anyhow::Result<Vec<String>> {
    rustpy_db::session::installed_drivers()
}
