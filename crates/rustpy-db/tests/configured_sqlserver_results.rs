//! Actual leading/interleaved ODBC row-count results; explicit disposable admission.
use rustpy_db::{
    session::{Reply, Request, Session},
    workspace::{Dialect, Settings, Source},
};
use std::time::{Duration, Instant};

struct Owner(Session);
impl Drop for Owner {
    fn drop(&mut self) {
        self.0.stop();
        let end = Instant::now() + Duration::from_secs(20);
        while self.0.alive() {
            self.0.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        if !std::thread::panicking() {
            assert!(
                Instant::now() < end,
                "worker retirement exceeded its deadline (ownership retained until retirement)"
            );
        }
    }
}
fn required(key: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| panic!("explicit {key} required"))
}

#[test]
#[ignore = "requires admitted SQL Server ODBC driver and disposable loopback server"]
fn configured_sqlserver_leading_and_interleaved_rowcounts_preserve_later_results() {
    assert_eq!(required("RUSTPY_TEST_SQLSERVER_DISPOSABLE"), "yes");
    let source: Source = serde_json::from_str(&required("RUSTPY_TEST_SQLSERVER_SOURCE_JSON"))
        .expect("explicit source JSON must decode");
    assert_eq!(source.dialect, Dialect::SqlServer);
    assert_eq!(source.host, "127.0.0.1");
    assert!(source.port > 0 && !source.driver.is_empty() && !source.database.is_empty());
    assert!(source.ssh.is_none() && !source.ddl_only);
    let secret = required("RUSTPY_TEST_SQLSERVER_PASSWORD");
    assert!(!secret.is_empty());
    let mut owner = Owner(
        Session::start(
            1,
            source,
            "rowcount chain".into(),
            secret,
            Settings::default(),
        )
        .expect("start owner"),
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut connected = false;
    let mut sent = false;
    let mut complete = false;
    while !complete {
        for reply in owner.0.poll() {
            match reply {
                Reply::Connected => connected = true,
                Reply::Error(_) => panic!("actual SQL Server request failed (driver diagnostic suppressed to protect credentials)"),
                Reply::Retired => panic!("worker retired prematurely"),
                Reply::Results(sets) => {
                    let rows = sets.iter().filter(|(_, result)| !result.columns.is_empty()).collect::<Vec<_>>();
                    assert_eq!(rows.len(), 2, "both SELECT results must survive row counts");
                    assert_eq!(rows[0].1.rows[0][0].display(), "41");
                    assert_eq!(rows[1].1.rows[0][0].display(), "42");
                    assert!(sets.iter().any(|(_, result)| result.columns.is_empty() && result.affected == Some(1)));
                    complete = true;
                }
                _ => {}
            }
        }
        if connected && !sent {
            owner.0.send(Request::Query { sql: "EXEC sys.sp_executesql N'SET NOCOUNT OFF; CREATE TABLE #rustpy_results (n int); INSERT INTO #rustpy_results VALUES (41); SELECT n AS first_result FROM #rustpy_results; UPDATE #rustpy_results SET n=n+1; SELECT n AS last_result FROM #rustpy_results; DROP TABLE #rustpy_results'".into(), limit: 10 }).expect("idle owner accepts query");
            sent = true;
        }
        assert!(
            Instant::now() < deadline,
            "actual SQL Server acceptance timed out"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}
