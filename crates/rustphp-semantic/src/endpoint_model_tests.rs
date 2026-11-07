//! Inert request-template fixtures; no PHP, browser or endpoint is executed.
use super::*;
fn endpoint(path: &str) -> Endpoint {
    Endpoint {
        framework: "Laravel",
        methods: vec!["GET".into()],
        path: path.into(),
        handler: "Users::show".into(),
        file: PathBuf::from("routes/web.php"),
        line: 0,
        params: Vec::new(),
        body: None,
        target: None,
    }
}
#[test]
fn declared_domains_and_static_defaults_do_not_replace_the_route_path() {
    let mut e = endpoint("/users/{id}/{tab?}");
    e.target = Some(EndpointTarget {
        domain: Some("{tenant}.example.test".into()),
        defaults: BTreeMap::from([
            ("tenant".into(), serde_json::json!("acme")),
            ("id".into(), serde_json::json!(42)),
            ("tab".into(), serde_json::Value::Null),
        ]),
    });
    assert_eq!(
        request_url(&e, "https://127.0.0.1:8443").unwrap(),
        "https://acme.example.test:8443/users/42"
    );
    assert_eq!(e.path, "/users/{id}/{tab?}");
    assert!(checked_http_request(&e, "https://127.0.0.1:8443")
        .unwrap()
        .contains("GET https://acme.example.test:8443/users/42\n"));
    assert!(browser_url(&e, "https://127.0.0.1:8443").is_ok());
}
#[test]
fn unfilled_host_path_and_query_values_remain_valid_http_variables() {
    let mut e = endpoint("/users/{user:slug}/{tab?}");
    e.target = Some(EndpointTarget {
        domain: Some("{tenant}.example.test:{port}".into()),
        defaults: BTreeMap::new(),
    });
    e.params.push(EndpointParam {
        name: "filter".into(),
        location: ParamLocation::Query,
        annotation: String::new(),
    });
    assert_eq!(
        request_url(&e, "http://localhost:8000").unwrap(),
        "http://{{tenant}}.example.test:{{port}}/users/{{user}}/{{tab}}?filter={{filter}}"
    );
    assert!(browser_url(&e, "http://localhost:8000").is_err());
}
#[test]
fn path_defaults_encode_delimiters_unicode_controls_and_literal_template_text() {
    let mut e = endpoint("/files/{name}");
    e.target = Some(EndpointTarget {
        domain: Some("files.example.test".into()),
        defaults: BTreeMap::from([("name".into(), serde_json::json!("a/b?c#d\r\n{{secret}} λ"))]),
    });
    let url = request_url(&e, "http://localhost:8000").unwrap();
    assert_eq!(
        url,
        "http://files.example.test:8000/files/a%2Fb%3Fc%23d%0D%0A%7B%7Bsecret%7D%7D%20%CE%BB"
    );
    assert!(!url.contains(['\r', '\n']));
    assert!(!url.contains("{{secret}}"));
}
#[test]
fn invalid_domain_authority_methods_and_template_names_never_emit_active_requests() {
    for domain in [
        "https://evil.test",
        "user@evil.test",
        "good.test/other",
        "good.test\r\nX-Test: injected",
        "good.test#fragment",
        "good.test:70000",
        "{bad-name}.test",
    ] {
        let mut e = endpoint("/ok");
        e.target = Some(EndpointTarget {
            domain: Some(domain.into()),
            ..Default::default()
        });
        assert!(
            checked_http_request(&e, "http://localhost:8000").is_err(),
            "{domain:?}"
        );
        let compatibility = http_request(&e, "http://localhost:8000");
        assert!(compatibility.starts_with("### Cannot generate endpoint request:"));
        assert_eq!(compatibility.lines().count(), 1);
    }
    let mut e = endpoint("/ok");
    e.methods = vec!["GET\r\nX-Evil: value".into()];
    assert!(checked_http_request(&e, "http://localhost:8000").is_err());
    e.methods = vec!["GET".into()];
    e.path = "/ok\nGET http://evil.test".into();
    assert!(request_url(&e, "http://localhost:8000").is_err());
    e.path = "/{value\nInjected}".into();
    assert!(request_url(&e, "http://localhost:8000").is_err());
}
#[test]
fn domain_defaults_cannot_smuggle_http_variables_or_authority_controls() {
    for value in [
        "{{secret}}",
        "evil.test/path",
        "a\r\nX-Injected: value",
        "user@host",
        "host#fragment",
    ] {
        let mut e = endpoint("/ok");
        e.target = Some(EndpointTarget {
            domain: Some("{tenant}.example.test".into()),
            defaults: BTreeMap::from([("tenant".into(), serde_json::json!(value))]),
        });
        assert!(
            request_url(&e, "http://localhost:8000").is_err(),
            "{value:?}"
        );
    }
}
#[test]
fn safe_comments_and_json_body_do_not_create_additional_http_requests() {
    let mut e = endpoint("/ok");
    e.handler = "handler\r\n### injected\nGET http://evil.test\u{2028}header".into();
    let request = checked_http_request(&e, "http://localhost:8000").unwrap();
    assert_eq!(request.lines().count(), 2);
    assert_eq!(
        request
            .lines()
            .filter(|line| line.starts_with("GET "))
            .count(),
        1
    );
    e.methods = vec!["POST".into()];
    e.body = Some("{}\n### injected\nGET http://evil.test".into());
    assert!(checked_http_request(&e, "http://localhost:8000").is_err());
    e.body = Some("{\"text\":\"### not a delimiter\"}".into());
    assert!(checked_http_request(&e, "http://localhost:8000").is_ok());
}
#[cfg(feature = "python")]
#[test]
fn old_plain_python_requests_keep_their_exact_shape_and_framework_converters() {
    let mut e = endpoint("/items/<int:item_id>");
    e.framework = "Flask";
    e.handler = "item".into();
    e.methods = vec!["POST".into()];
    assert_eq!(http_request(&e,"http://127.0.0.1:5000/"),"### item /items/<int:item_id>\nPOST http://127.0.0.1:5000/items/{{item_id}}\nContent-Type: application/json\n\n{}\n");
    e.path = "/users/{user_id}".into();
    e.methods = vec!["GET".into()];
    assert!(http_request(&e, "http://localhost:8000")
        .contains("GET http://localhost:8000/users/{{user_id}}\n"));
}
#[test]
fn explicit_domain_ports_ipv6_and_base_paths_are_preserved_without_host_guessing() {
    let mut e = endpoint("/status");
    e.target = Some(EndpointTarget {
        domain: Some("[::1]:9443".into()),
        ..Default::default()
    });
    assert_eq!(
        request_url(&e, "https://localhost:8000/dev").unwrap(),
        "https://[::1]:9443/dev/status"
    );
    e.target = None;
    assert_eq!(
        request_url(&e, "https://localhost:8000/dev/").unwrap(),
        "https://localhost:8000/dev/status"
    );
    assert!(request_url(&e, "https://localhost:8000/dev?injected=1").is_err());
}
#[test]
fn compound_defaults_stay_unfilled_and_null_required_values_are_not_fabricated() {
    let mut e = endpoint("/{id}/{data}");
    e.target = Some(EndpointTarget {
        domain: None,
        defaults: BTreeMap::from([
            ("id".into(), serde_json::Value::Null),
            ("data".into(), serde_json::json!([1, 2])),
        ]),
    });
    assert_eq!(
        request_url(&e, "http://localhost:8000").unwrap(),
        "http://localhost:8000/{{id}}/{{data}}"
    );
}

#[test]
fn route_dto_conversion_retains_domain_defaults_and_original_route_identity() {
    let mut route = crate::php::laravel::routes::parse_routes(
        std::path::Path::new("routes/web.php"),
        "<?php Route::get('users/{id}', [UserController::class, 'show']);",
    )
    .remove(0);
    route.details.domain = Some("{tenant}.example.test".into());
    route.details.defaults = BTreeMap::from([
        ("tenant".into(), serde_json::json!("acme")),
        ("id".into(), serde_json::json!(7)),
    ]);
    let endpoint = Endpoint::from(route);
    assert_eq!(endpoint.path, "/users/{id}");
    assert_eq!(endpoint.file, PathBuf::from("routes/web.php"));
    assert_eq!(
        request_url(&endpoint, "http://localhost:8000").unwrap(),
        "http://acme.example.test:8000/users/7"
    );
}
