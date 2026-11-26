use rustphp_project::project::ProjectModel;
use rustphp_project::project_templates::{plan, TemplateOptions};
use rustphp_project::setup::ProjectKind;

#[test]
fn php_frontend_templates_remain_available_in_both_feature_modes() {
    let options = TemplateOptions::default();
    for kind in [
        ProjectKind::Html5,
        ProjectKind::React,
        ProjectKind::Vue,
        ProjectKind::Angular,
    ] {
        let template = plan(kind, &options).expect("PHP frontend template should stay available");
        assert!(!template.entry_files.is_empty());
        assert!(!template.files.is_empty());
        template.validate().unwrap();
    }
}

#[cfg(feature = "python")]
#[test]
fn python_framework_scaffolds_and_project_policy_remain_available() {
    let options = TemplateOptions::default();
    for kind in [
        ProjectKind::Django,
        ProjectKind::Flask,
        ProjectKind::FastApi,
    ] {
        let template = plan(kind, &options).expect("opt-in framework scaffold");
        assert!(!template.entry_files.is_empty());
        assert!(template
            .files
            .iter()
            .any(|file| file.path.extension().is_some_and(|ext| ext == "py")));
    }
    let mut model = ProjectModel::default();
    model.frameworks.django = true;
    let serialized = serde_json::to_value(&model).unwrap();
    assert_eq!(serialized["frameworks"]["django"], true);
    assert!(
        serde_json::from_value::<ProjectModel>(serialized)
            .unwrap()
            .frameworks
            .django
    );
}

#[cfg(not(feature = "python"))]
#[test]
fn php_only_mode_rejects_python_scaffolds_without_losing_python_policy() {
    assert_eq!(
        ProjectKind::all(),
        &[
            ProjectKind::Empty,
            ProjectKind::Angular,
            ProjectKind::React,
            ProjectKind::Vue,
            ProjectKind::Html5
        ]
    );
    for kind in [
        ProjectKind::Django,
        ProjectKind::Flask,
        ProjectKind::FastApi,
    ] {
        let message = plan(kind, &TemplateOptions::default()).unwrap_err();
        assert!(message.contains("python feature"));
    }
    let legacy = serde_json::json!({"frameworks": {"django": true}, "template_dirs": ["views"]});
    let project: ProjectModel = serde_json::from_value(legacy).unwrap();
    let serialized = serde_json::to_value(project).unwrap();
    assert_eq!(serialized["frameworks"]["django"], true);
    assert_eq!(serialized["template_dirs"][0], "views");
}
