//! Target metadata/validation UI fixtures; never connect to a route or execute PHP.
use super::*;

fn endpoint() -> Endpoint {
    Endpoint {
        framework: "Laravel",
        methods: vec!["GET".into()],
        path: "/users/{id}/{tab?}".into(),
        handler: "UserController@show".into(),
        file: PathBuf::from("routes/web.php"),
        line: 2,
        params: vec![
            EndpointParam {
                name: "id".into(),
                location: ParamLocation::Path,
                annotation: String::new(),
            },
            EndpointParam {
                name: "tab".into(),
                location: ParamLocation::Path,
                annotation: String::new(),
            },
        ],
        body: None,
        target: Some(EndpointTarget {
            domain: Some("api.example.test".into()),
            defaults: [
                ("id".into(), serde_json::json!(7)),
                ("tab".into(), serde_json::json!("profile")),
            ]
            .into_iter()
            .collect(),
        }),
    }
}
#[test]
fn metadata_is_visible_filterable_and_does_not_replace_the_raw_route_path() {
    let e = endpoint();
    assert_eq!(e.path, "/users/{id}/{tab?}");
    assert_eq!(declared_domain(&e), "api.example.test");
    assert_eq!(params_summary(&e), "{id}, {tab}");
    let details = params_details(&e);
    assert!(
        details.contains("Defaults:\nid = 7\ntab = \"profile\""),
        "{details}"
    );
    for query in [
        "api.example.test",
        "profile",
        "id = 7",
        "get",
        "usercontroller",
    ] {
        assert!(matches_filter(&e, query), "{query}");
    }
    assert!(!matches_filter(&e, "unrelated"));
    let (request, browser) = action_targets(&e);
    assert!(request.is_ok());
    assert!(browser.is_ok());
    assert_eq!(e.path, "/users/{id}/{tab?}");
}
#[test]
fn unresolved_domain_variables_allow_request_templates_but_block_browser_action() {
    let mut e = endpoint();
    e.target.as_mut().unwrap().domain = Some("{tenant}.example.test".into());
    let (request, browser) = action_targets(&e);
    assert!(request.is_ok(), "{request:?}");
    assert!(
        browser.is_err(),
        "A browser must not receive an unresolved host variable"
    );
    assert_eq!(declared_domain(&e), "{tenant}.example.test");
    assert_eq!(e.path, "/users/{id}/{tab?}");
}
#[test]
fn invalid_targets_disable_every_generated_target_and_plain_routes_keep_default_base() {
    let mut e = endpoint();
    e.target.as_mut().unwrap().domain = Some("example.test\r\nX-Injected: yes".into());
    let (request, browser) = action_targets(&e);
    assert!(request.is_err() && browser.is_err());
    e.target = None;
    e.path = "/health".into();
    e.params.clear();
    let (request, browser) = action_targets(&e);
    assert_eq!(request.unwrap(), "http://127.0.0.1:8000/health");
    assert_eq!(browser.unwrap(), "http://127.0.0.1:8000/health");
    assert_eq!(declared_domain(&e), "—");
    assert_eq!(params_details(&e), "");
    e.framework = "Flask";
    assert_eq!(
        action_targets(&e).0.unwrap(),
        "http://127.0.0.1:5000/health"
    );
}
#[test]
fn actual_panel_renders_raw_path_and_declared_domain_and_filters_by_metadata() {
    let ctx = egui::Context::default();
    crate::theme::install_fonts(&ctx);
    let mut panel = EndpointsPanel {
        endpoints: vec![endpoint()],
        scanned: true,
        files_scanned: 1,
        ..Default::default()
    };
    let theme = UiTheme::dark();
    let draw = |panel: &mut EndpointsPanel| {
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(1400.0, 400.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default()
                    .show(ui, |ui| panel.ui(ui, &theme, std::path::Path::new(".")));
            },
        );
        let labels = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            })
            .collect::<Vec<_>>();
        output.drop_without_applying_deltas();
        labels
    };
    let labels = draw(&mut panel);
    assert!(labels.iter().any(|label| label == "Declared domain"));
    assert!(labels.iter().any(|label| label == "/users/{id}/{tab?}"));
    assert!(labels.iter().any(|label| label == "api.example.test"));
    assert!(
        !labels
            .iter()
            .any(|label| label == "http://api.example.test/users/7/profile"),
        "The route path column must remain a route path"
    );
    panel.filter = "profile".into();
    assert!(draw(&mut panel)
        .iter()
        .any(|label| label == "/users/{id}/{tab?}"));
    panel.filter = "unrelated".into();
    assert!(!draw(&mut panel)
        .iter()
        .any(|label| label == "/users/{id}/{tab?}"));
}
