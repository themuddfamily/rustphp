use super::*;
use ::redis::{Client, Connection};
// One server turn owns the type, page, TTL and exact value token. Separate
// DUMP/read/DUMP calls admit an A->B->A race even when their tokens agree.
const READ_SNAPSHOT: &str = r#"
local k=KEYS[1]; local kind=redis.call('TYPE',k).ok
local v=redis.call('DUMP',k); if v and #v>1048576 then return redis.error_reply('Snapshot exceeds 1 MiB') end
local ttl=redis.call('PTTL',k); local start=tonumber(ARGV[1]); local limit=tonumber(ARGV[2]); local data={}; local next=0
if (kind=='string' or kind=='list') and start>9007199254739992 then return redis.error_reply('Range exceeds exact integer precision') end
if kind=='string' then
 data=redis.call('GETRANGE',k,start,start+limit-1); if start+#data<redis.call('STRLEN',k) then next=start+#data end
elseif kind=='list' then
 data=redis.call('LRANGE',k,start,start+limit-1); if start+#data<redis.call('LLEN',k) then next=start+#data end
elseif kind=='hash' or kind=='set' or kind=='zset' then
 local cmd=({hash='HSCAN',set='SSCAN',zset='ZSCAN'})[kind]; local page=redis.call(cmd,k,ARGV[1],'COUNT',limit); next=page[1]; data=page[2]
 if #data>(kind=='set' and 1000 or 2000) then return redis.error_reply('Page exceeds 1000 rows') end
elseif kind~='none' then return redis.error_reply('Unsupported typed Redis value') end
return {kind,ttl,v or false,data,tostring(next)}
"#;
pub(super) fn connect(source: &Source, secret: &str, timeout: Duration) -> Result<Connection> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let tls = source.options.get("tls").is_some_and(|v| v == "true");
    let mut url = url::Url::parse(if tls {
        "rediss://localhost/"
    } else {
        "redis://localhost/"
    })?;
    url.set_host(Some(&source.host))
        .map_err(|_| anyhow::anyhow!("Invalid Redis host"))?;
    url.set_port(Some(source.port))
        .map_err(|_| anyhow::anyhow!("Invalid Redis port"))?;
    url.set_username(&source.user)
        .map_err(|_| anyhow::anyhow!("Invalid Redis user"))?;
    if !secret.is_empty() {
        url.set_password(Some(secret))
            .map_err(|_| anyhow::anyhow!("Invalid Redis credential"))?;
    }
    let database = if source.database.is_empty() {
        0
    } else {
        source.database.parse::<u32>()?
    };
    url.set_path(&database.to_string());
    ensure!(
        !source.options.contains_key("authSource")
            && !source.options.contains_key("tlsCertificateKeyFile"),
        "Mongo-specific options cannot configure Redis"
    );
    let read = |key: &str| -> Result<Option<Vec<u8>>> {
        source
            .options
            .get(key)
            .map(std::fs::read)
            .transpose()
            .map_err(Into::into)
    };
    let cert = read("tlsClientCert")?;
    let key = read("tlsClientKey")?;
    ensure!(
        cert.is_some() == key.is_some(),
        "Redis client certificate and key must both be selected"
    );
    let client = if tls {
        Client::build_with_tls(
            url.as_str(),
            ::redis::TlsCertificates {
                client_tls: cert.zip(key).map(|(client_cert, client_key)| {
                    ::redis::ClientTlsConfig {
                        client_cert,
                        client_key,
                    }
                }),
                root_cert: read("tlsCAFile")?,
            },
        )?
    } else {
        Client::open(url.as_str())?
    };
    let mut connection = client.get_connection_with_timeout(timeout)?;
    connection.set_read_timeout(Some(timeout))?;
    connection.set_write_timeout(Some(timeout))?;
    let _: String = ::redis::cmd("PING").query(&mut connection)?;
    Ok(connection)
}
pub(super) fn request(c: &mut Connection, request: NativeRequest) -> Result<NativeEvent> {
    let event = match request {
        NativeRequest::RedisScan {
            cursor,
            pattern,
            count,
        } => {
            let (cursor, keys): (u64, Vec<Vec<u8>>) = ::redis::cmd("SCAN")
                .arg(cursor)
                .arg("MATCH")
                .arg(pattern)
                .arg("COUNT")
                .arg(count.clamp(1, MAX_ROWS))
                .query(c)?;
            ensure!(
                keys.len() <= MAX_ROWS,
                "Redis SCAN returned more than1000 keys; narrow pattern"
            );
            NativeEvent::RedisKeys { cursor, keys }
        }
        NativeRequest::RedisRead { key, cursor, limit } => {
            ensure!(key.len() <= MAX_BYTES, "Redis key exceeds limit");
            let limit = limit.clamp(1, MAX_ROWS);
            let (kind, ttl_ms, version, raw, next): (
                String,
                i64,
                Option<Vec<u8>>,
                ::redis::Value,
                u64,
            ) = ::redis::cmd("EVAL")
                .arg(READ_SNAPSHOT)
                .arg(1)
                .arg(&key)
                .arg(cursor)
                .arg(limit)
                .query(c)?;
            let (value, next_cursor) = match kind.as_str() {
                "none" => (RedisValue::Missing, None),
                "string" => {
                    let bytes = ::redis::from_redis_value(raw)?;
                    (RedisValue::String(bytes), (next != 0).then_some(next))
                }
                "list" => {
                    let items = ::redis::from_redis_value(raw)?;
                    (RedisValue::List(items), (next != 0).then_some(next))
                }
                "hash" => {
                    let items: Vec<(Vec<u8>, Vec<u8>)> = ::redis::from_redis_value(raw)?;
                    ensure!(
                        items.len() <= MAX_ROWS,
                        "Redis hash page exceeds row budget"
                    );
                    (RedisValue::Hash(items), (next != 0).then_some(next))
                }
                "set" => {
                    let items: Vec<Vec<u8>> = ::redis::from_redis_value(raw)?;
                    ensure!(items.len() <= MAX_ROWS, "Redis set page exceeds row budget");
                    (RedisValue::Set(items), (next != 0).then_some(next))
                }
                "zset" => {
                    let items: Vec<(Vec<u8>, f64)> = ::redis::from_redis_value(raw)?;
                    ensure!(
                        items.len() <= MAX_ROWS,
                        "Redis sorted-set page exceeds row budget"
                    );
                    (RedisValue::SortedSet(items), (next != 0).then_some(next))
                }
                _ => bail!("Redis type {kind} is not supported for typed editing"),
            };
            NativeEvent::RedisValue(RedisRecord {
                key,
                kind,
                ttl_ms,
                value,
                next_cursor,
                version,
            })
        }
        NativeRequest::RedisCompare {
            key,
            expected,
            mutation,
        } => {
            ensure!(
                key.len() <= MAX_BYTES && expected.as_ref().is_none_or(|v| v.len() <= MAX_BYTES),
                "Redis edit exceeds budget"
            );
            let (mut args, command) = match mutation {
                // Editing the value must not silently discard an existing TTL.
                RedisMutation::SetString(value) => (vec![value, b"KEEPTTL".to_vec()], "SET"),
                RedisMutation::Delete => (vec![], "DEL"),
                RedisMutation::Expire { millis } => {
                    ensure!(millis >= -1, "Choose expiration >=0 or -1 for PERSIST");
                    if millis == -1 {
                        (vec![], "PERSIST")
                    } else {
                        (vec![millis.to_string().into_bytes()], "PEXPIRE")
                    }
                }
                RedisMutation::HashSet { field, value } => (vec![field, value], "HSET"),
                RedisMutation::HashDelete { field } => (vec![field], "HDEL"),
                RedisMutation::ListSet { index, value } => {
                    (vec![index.to_string().into_bytes(), value], "LSET")
                }
                RedisMutation::SetAdd(value) => (vec![value], "SADD"),
                RedisMutation::ListPush { value, left } => {
                    (vec![value], if left { "LPUSH" } else { "RPUSH" })
                }
                RedisMutation::SetRemove(value) => (vec![value], "SREM"),
                RedisMutation::SortedSetRemove(member) => (vec![member], "ZREM"),
                RedisMutation::SortedSetAdd { member, score } => {
                    ensure!(score.is_finite(), "Sorted-set score must be finite");
                    (vec![score.to_string().into_bytes(), member], "ZADD")
                }
            };
            ensure!(
                args.iter().map(Vec::len).sum::<usize>() <= MAX_BYTES,
                "Redis mutation exceeds budget"
            );
            // Atomic compare and mutation; opaque DUMP comparison never becomes executable Lua.
            let script="local v=redis.call('DUMP',KEYS[1]); if ARGV[1]=='missing' then if v then return 0 end else if not v or v~=ARGV[2] then return 0 end end; local a={KEYS[1]}; for i=4,#ARGV do a[#a+1]=ARGV[i] end; redis.call(ARGV[3],unpack(a)); return 1";
            let mut query = ::redis::cmd("EVAL");
            query
                .arg(script)
                .arg(1)
                .arg(key)
                .arg(if expected.is_some() {
                    "present"
                } else {
                    "missing"
                })
                .arg(expected.unwrap_or_default())
                .arg(command);
            for arg in args.drain(..) {
                query.arg(arg);
            }
            let changed: i64 = query.query(c)?;
            if changed == 0 {
                NativeEvent::Conflict
            } else {
                NativeEvent::Mutation { affected: 1 }
            }
        }
        _ => bail!("This request requires a MongoDB session"),
    };
    bounded(event)
}
