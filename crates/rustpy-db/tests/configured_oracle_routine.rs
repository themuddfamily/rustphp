//! Genuine Oracle OUT/INOUT roundtrip, including selected-driver implicit results.
//! Root must admit an owned disposable loopback server; no ambient defaults.
use rustpy_db::{
    injection::bind_user_parameters,
    routine::invocation_with_prefix,
    session::{Reply, Request, Session},
    workspace::{Dialect, Settings, Source},
};
use std::time::{Duration, Instant};

struct Owner(Session);
impl Drop for Owner {
    fn drop(&mut self) {
        self.0.stop();
        let deadline = Instant::now() + Duration::from_secs(30);
        while self.0.alive() {
            self.0.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        if !std::thread::panicking() {
            assert!(
                Instant::now() < deadline,
                "worker retirement exceeded deadline; ownership was retained until retirement"
            );
        }
    }
}
fn required(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("explicit {name} admission required"))
}
fn receive(session: &mut Session, connected: bool) -> Reply {
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut response = None;
    let mut state = false;
    loop {
        for reply in session.poll() {
            match reply {
                Reply::Error(_) => panic!("actual Oracle request failed; driver diagnostic suppressed to protect session credentials"),
                Reply::Retired => panic!("Oracle worker retired prematurely"),
                Reply::Connected if connected => return Reply::Connected,
                Reply::State { .. } => state = true,
                other => response = Some(other),
            }
        }
        if state {
            if let Some(response) = response.take() {
                return response;
            }
        }
        assert!(Instant::now() < deadline, "actual Oracle request timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn request(session: &mut Session, value: Request) -> Reply {
    session
        .send(value)
        .expect("idle retained Oracle owner accepts request");
    receive(session, false)
}
fn query(session: &mut Session, sql: String) -> Reply {
    request(session, Request::Query { sql, limit: 20 })
}

#[test]
#[ignore = "requires admitted Oracle ODBC driver with genuine implicit results and disposable loopback database"]
fn configured_oracle_catalog_out_inout_and_implicit_result_roundtrip() {
    assert_eq!(required("RUSTPY_TEST_ORACLE_DISPOSABLE"), "yes");
    let source: Source = serde_json::from_str(&required("RUSTPY_TEST_ORACLE_SOURCE_JSON"))
        .expect("explicit source JSON");
    assert_eq!(source.dialect, Dialect::Oracle);
    assert_eq!(source.host, "127.0.0.1");
    assert!(source.port > 0 && !source.driver.is_empty() && !source.database.is_empty());
    assert!(source.ssh.is_none() && !source.ddl_only);
    let secret = required("RUSTPY_TEST_ORACLE_PASSWORD");
    assert!(!secret.is_empty());
    let mut owner = Owner(
        Session::start(
            1,
            source,
            "owned Oracle outputs".into(),
            secret,
            Settings {
                timeout_seconds: 10,
                ..Default::default()
            },
        )
        .expect("start worker"),
    );
    receive(&mut owner.0, true);
    // Unique fixture-only identity; root owns and destroys the whole database.
    let name = format!("RUSTPY_OUT_{}", std::process::id());
    query(&mut owner.0, format!("CREATE PROCEDURE {name}(n IN NUMBER, answer OUT NUMBER, text_value IN OUT VARCHAR2) AS BEGIN answer := n + 1; text_value := text_value || ':owned'; END;"));
    let Reply::Catalog(objects) = request(&mut owner.0, Request::Catalog) else {
        panic!("actual Oracle catalog required");
    };
    let object = objects
        .iter()
        .find(|object| object.name == name)
        .expect("created procedure must be introspected");
    let routine = object
        .routine
        .as_ref()
        .expect("typed real Oracle arguments");
    assert!(
        routine.oracle_implicit_results.is_some(),
        "selected server AND selected ODBC driver must actually return the capability sentinel"
    );
    let call = invocation_with_prefix(
        Dialect::Oracle,
        &object.schema,
        &object.name,
        routine,
        false,
        "@",
    )
    .unwrap();
    assert_eq!(call.parameters, ["arg_1", "arg_3"]);
    let values = [
        ("arg_1".into(), "41".into()),
        ("arg_3".into(), "'seed'".into()),
    ]
    .into_iter()
    .collect();
    let sql = bind_user_parameters(&call.sql, "@", &values).unwrap();
    let Reply::Results(results) = query(&mut owner.0, sql) else {
        panic!("actual implicit output results required");
    };
    let result = results
        .iter()
        .map(|(_, result)| result)
        .find(|result| result.columns == ["arg_2", "arg_3"])
        .expect("driver must return real output columns");
    assert_eq!(result.rows.len(), 1);
    assert_eq!(result.rows[0][0].display(), "42");
    assert_eq!(result.rows[0][1].display(), "seed:owned");
    let mut legacy = routine.clone();
    legacy.oracle_implicit_results = None;
    assert!(invocation_with_prefix(
        Dialect::Oracle,
        &object.schema,
        &object.name,
        &legacy,
        false,
        "@"
    )
    .is_err());
    query(&mut owner.0, format!("DROP PROCEDURE {name}"));
}
