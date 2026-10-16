use super::*;
#[test]
fn readonly_and_provider_identity_are_checked_before_native_admission() {
    let mut source = Source {
        dialect: Dialect::Redis,
        read_only: true,
        ..Default::default()
    };
    let read = NativeRequest::RedisRead {
        key: vec![0, 255],
        cursor: 0,
        limit: 10,
    };
    assert!(read.validate_for(&source).is_ok());
    let edit = NativeRequest::RedisCompare {
        key: vec![0, 255],
        expected: None,
        mutation: RedisMutation::SetString(vec![255, 0]),
    };
    assert!(edit.validate_for(&source).is_err());
    source.read_only = false;
    assert!(edit.validate_for(&source).is_ok());
    source.dialect = Dialect::Mongo;
    assert!(edit.validate_for(&source).is_err());
    assert!(NativeRequest::MongoCollections
        .validate_for(&source)
        .is_ok());
    source.read_only = true;
    assert!(NativeRequest::MongoDelete {
        collection: "items".into(),
        expected: serde_json::json!({"_id":1})
    }
    .validate_for(&source)
    .is_err());
}
#[test]
fn binary_record_roundtrip_and_reply_bounds_do_not_use_lossy_text() {
    let record = RedisRecord {
        key: vec![0, 255],
        kind: "hash".into(),
        ttl_ms: -1,
        value: RedisValue::Hash(vec![(vec![255], vec![0, 128, 255])]),
        next_cursor: None,
        version: Some(vec![255, 0, 1]),
    };
    let bytes = serde_json::to_vec(&record).unwrap();
    assert_eq!(
        serde_json::from_slice::<RedisRecord>(&bytes).unwrap(),
        record
    );
    assert!(bounded(NativeEvent::RedisValue(record)).is_ok());
    assert!(bounded(NativeEvent::RedisKeys {
        cursor: 0,
        keys: vec![vec![0; MAX_BYTES + 1]]
    })
    .is_err());
}
#[test]
fn session_credentials_are_redacted_in_raw_and_uri_forms() {
    let secret = "private @/pass";
    let mut uri = url::Url::parse("redis://localhost/").unwrap();
    uri.set_password(Some(secret)).unwrap();
    let message = format!("{secret} {}", uri.password().unwrap());
    let clean = redact(&message, secret);
    assert!(!clean.contains(secret));
    assert!(!clean.contains(uri.password().unwrap()));
    assert_eq!(clean, "<credential> <credential>");
}
#[test]
fn unsupported_captured_transports_fail_before_connection() {
    let mut source = Source {
        dialect: Dialect::Redis,
        host: "127.0.0.1".into(),
        port: 6379,
        ..Default::default()
    };
    let config = rustpy_net::NetConfig::default();
    assert!(validate_transport(&source, &config, &[]).is_ok());
    source.ssh = Some(Default::default());
    assert!(validate_transport(&source, &config, &[])
        .unwrap_err()
        .to_string()
        .contains("no SSH process"));
    source.ssh = None;
    source
        .options
        .insert("tlsAllowInvalidCertificates".into(), "true".into());
    assert!(validate_transport(&source, &config, &[]).is_err());
}
struct Owned(NativeSession);
impl Drop for Owned {
    fn drop(&mut self) {
        self.0.stop();
        while self.0.alive() {
            self.0.poll();
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
fn event(owner: &mut Owned, id: u64, request: NativeRequest) -> NativeEvent {
    owner.0.send(id, request).unwrap();
    let end = std::time::Instant::now() + Duration::from_secs(15);
    loop {
        for reply in owner.0.poll() {
            assert_eq!(reply.session_id, owner.0.id);
            assert_eq!(reply.source_id, owner.0.source.id);
            if reply.request_id == id {
                return reply.event;
            }
            assert!(
                !matches!(reply.event, NativeEvent::Error(_) | NativeEvent::Retired),
                "unexpected startup/retirement: {:?}",
                reply.event
            );
        }
        assert!(std::time::Instant::now() < end, "native request deadline");
        std::thread::sleep(Duration::from_millis(10));
    }
}
fn configured(dialect: Dialect, port: u16, database: &str) -> Owned {
    assert_eq!(
        std::env::var("RUSTPY_NATIVE_DISPOSABLE").as_deref(),
        Ok("yes")
    );
    Owned(
        NativeSession::start(
            7,
            Source {
                id: 11,
                dialect,
                host: "127.0.0.1".into(),
                port,
                database: database.into(),
                user: std::env::var("RUSTPY_NATIVE_USER").unwrap_or_default(),
                ..Default::default()
            },
            std::env::var("RUSTPY_NATIVE_PASSWORD").unwrap_or_default(),
            Duration::from_secs(5),
        )
        .unwrap(),
    )
}
#[test]
#[ignore = "explicit disposable loopback Redis; official driver, no provider installed by test"]
fn redis_binary_cas_conflict_and_ttl_use_real_owned_driver() {
    let mut owner = configured(Dialect::Redis, 6379, "15");
    let key = format!("rustpy-native-{}", std::process::id()).into_bytes();
    let request = |expected, mutation| NativeRequest::RedisCompare {
        key: key.clone(),
        expected,
        mutation,
    };
    assert!(matches!(
        event(
            &mut owner,
            1,
            request(None, RedisMutation::SetString(vec![0, 255, 128]))
        ),
        NativeEvent::Mutation { affected: 1 }
    ));
    let snapshot = match event(
        &mut owner,
        2,
        NativeRequest::RedisRead {
            key: key.clone(),
            cursor: 0,
            limit: 20,
        },
    ) {
        NativeEvent::RedisValue(record) => {
            assert_eq!(record.value, RedisValue::String(vec![0, 255, 128]));
            record.version.unwrap()
        }
        other => panic!("{other:?}"),
    };
    assert!(matches!(
        event(&mut owner, 3, request(Some(vec![0]), RedisMutation::Delete)),
        NativeEvent::Conflict
    ));
    assert!(matches!(
        event(
            &mut owner,
            4,
            request(
                Some(snapshot.clone()),
                RedisMutation::Expire { millis: 60000 }
            )
        ),
        NativeEvent::Mutation { .. }
    ));
    assert!(matches!(
        event(
            &mut owner,
            5,
            request(Some(snapshot), RedisMutation::Delete)
        ),
        NativeEvent::Mutation { .. }
    ));
}
#[test]
#[ignore = "explicit disposable loopback MongoDB; official driver, no fake protocol"]
fn mongo_extended_id_cas_and_find_use_real_owned_driver() {
    let mut owner = configured(Dialect::Mongo, 27017, "rustpy_native_disposable");
    let collection = format!("owned_{}", std::process::id());
    let original = serde_json::json!({"_id":{"$oid":"507f1f77bcf86cd799439011"},"n":{"$numberLong":"9007199254740993"}});
    assert!(matches!(
        event(
            &mut owner,
            1,
            NativeRequest::MongoInsert {
                collection: collection.clone(),
                document: original.clone()
            }
        ),
        NativeEvent::Mutation { affected: 1 }
    ));
    let found = event(
        &mut owner,
        2,
        NativeRequest::MongoFind {
            collection: collection.clone(),
            filter: serde_json::json!({}),
            sort: serde_json::json!({}),
            skip: 0,
            limit: 10,
        },
    );
    assert!(
        matches!(found,NativeEvent::MongoDocuments{ref documents,has_more:false} if documents==&vec![original.clone()])
    );
    let mut stale = original.clone();
    stale["n"] = serde_json::json!({"$numberLong":"0"});
    assert!(matches!(
        event(
            &mut owner,
            3,
            NativeRequest::MongoDelete {
                collection: collection.clone(),
                expected: stale
            }
        ),
        NativeEvent::Conflict
    ));
    assert!(matches!(
        event(
            &mut owner,
            4,
            NativeRequest::MongoDelete {
                collection,
                expected: original
            }
        ),
        NativeEvent::Mutation { affected: 1 }
    ));
}
