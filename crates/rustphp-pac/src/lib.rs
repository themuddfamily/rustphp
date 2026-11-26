//! The JavaScript engine for proxy auto-configuration (PAC) scripts: evaluates
//! `FindProxyForURL(url, host)` with Boa and the standard PAC helper functions.
//!
//! `rustphp-net` fetches, caches and applies PAC scripts; it calls this engine through
//! `rustphp_net::pac::set_engine`, which the `rustphp` binary does via [`install`] at
//! start-up. Libraries and their tests that only make HTTP requests therefore do not link
//! a JavaScript interpreter. Standard helper semantics: Mozilla's PAC reference.
use boa_engine::{
    js_string, module::IdleModuleLoader, Context, JsResult, JsString, JsValue, NativeFunction,
    Source,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::net::{IpAddr, ToSocketAddrs, UdpSocket};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const MAX_SCRIPT: usize = 256 * 1024;
const MAX_RESULT: usize = 8192;

/// Registers this engine for `rustphp_net`'s PAC proxy mode.
pub fn install() {
    rustphp_net::pac::set_engine(evaluate);
}

fn reserve_worker(counter: &AtomicUsize, limit: usize) -> bool {
    let mut current = counter.load(Ordering::SeqCst);
    loop {
        if current >= limit {
            return false;
        }
        match counter.compare_exchange_weak(
            current,
            current + 1,
            Ordering::SeqCst,
            Ordering::SeqCst,
        ) {
            Ok(_) => return true,
            Err(observed) => current = observed,
        }
    }
}
struct DnsBudget {
    started: Instant,
    calls: usize,
    answers: HashMap<String, Option<String>>,
}
thread_local! { static DNS:RefCell<DnsBudget>=RefCell::new(DnsBudget {started:Instant::now(),calls:0,answers:HashMap::new()}); }
static DNS_WORKERS: AtomicUsize = AtomicUsize::new(0);
fn dns_lookup(host: String) -> Option<String> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Some(ip.to_string());
    }
    let allowed = DNS.with(|state| {
        let mut state = state.borrow_mut();
        if let Some(v) = state.answers.get(&host) {
            return Some(v.clone());
        }
        if state.calls >= 16 || state.started.elapsed() > Duration::from_secs(3) {
            return Some(None);
        }
        state.calls += 1;
        None
    });
    if let Some(cached) = allowed {
        return cached;
    }
    if !reserve_worker(&DNS_WORKERS, 4) {
        return None;
    }
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let lookup = host.clone();
    let spawned = std::thread::Builder::new()
        .name("rustphp-pac-dns".into())
        .spawn(move || {
            struct Permit;
            impl Drop for Permit {
                fn drop(&mut self) {
                    DNS_WORKERS.fetch_sub(1, Ordering::SeqCst);
                }
            }
            let _permit = Permit;
            let answer = (lookup.as_str(), 0)
                .to_socket_addrs()
                .ok()
                .and_then(|addresses| {
                    let ips: Vec<_> = addresses.map(|a| a.ip()).collect();
                    ips.iter()
                        .find(|ip| ip.is_ipv4())
                        .or(ips.first())
                        .map(ToString::to_string)
                });
            let _ = tx.send(answer);
        });
    if spawned.is_err() {
        DNS_WORKERS.fetch_sub(1, Ordering::SeqCst);
        return None;
    }
    let answer = rx.recv_timeout(Duration::from_millis(750)).ok().flatten();
    DNS.with(|state| {
        state.borrow_mut().answers.insert(host, answer.clone());
    });
    answer
}
fn dns_native(_this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let host = args
        .first()
        .cloned()
        .unwrap_or_default()
        .to_string(context)?
        .to_std_string_escaped();
    if host.len() > 253 || host.contains(['\r', '\n', '\0']) {
        return Ok(JsValue::null());
    }
    Ok(dns_lookup(host)
        .map(|ip| JsValue::from(JsString::from(ip.as_str())))
        .unwrap_or_else(JsValue::null))
}
fn local_ip(_this: &JsValue, _args: &[JsValue], _context: &mut Context) -> JsResult<JsValue> {
    let ip = UdpSocket::bind("0.0.0.0:0")
        .and_then(|socket| {
            socket.connect("192.0.2.1:9")?;
            socket.local_addr()
        })
        .map(|a| a.ip().to_string())
        .unwrap_or_else(|_| "127.0.0.1".into());
    Ok(JsValue::from(JsString::from(ip.as_str())))
}
/// No filesystem, process, HTTP or module-loader globals are exposed. DNS has a
/// per-evaluation time/query budget and a process-wide cap on outstanding lookups.
pub fn evaluate(script: &str, target: &str) -> Result<String, String> {
    if script.len() > MAX_SCRIPT || target.len() > 8192 {
        return Err("PAC input exceeds its size limit".into());
    }
    let mut url = url::Url::parse(target).map_err(|_| "Invalid PAC target URL")?;
    let host = url.host_str().ok_or("PAC target has no host")?.to_owned();
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.set_fragment(None);
    if matches!(url.scheme(), "https" | "wss") {
        url.set_path("/");
        url.set_query(None);
    }
    DNS.with(|state| {
        *state.borrow_mut() = DnsBudget {
            started: Instant::now(),
            calls: 0,
            answers: HashMap::new(),
        }
    });
    // Do not inherit Boa's default filesystem module loader or permit
    // Atomics.wait to suspend this synchronous PAC evaluation thread.
    let mut context = Context::builder()
        .module_loader(Rc::new(IdleModuleLoader))
        .can_block(false)
        .build()
        .map_err(|error| format!("PAC context: {error}"))?;
    context.runtime_limits_mut().set_loop_iteration_limit(10000);
    context.runtime_limits_mut().set_recursion_limit(64);
    context.runtime_limits_mut().set_stack_size_limit(1024);
    context
        .register_global_builtin_callable(
            js_string!("dnsResolve"),
            1,
            NativeFunction::from_fn_ptr(dns_native),
        )
        .map_err(|e| e.to_string())?;
    context
        .register_global_builtin_callable(
            js_string!("myIpAddress"),
            0,
            NativeFunction::from_fn_ptr(local_ip),
        )
        .map_err(|e| e.to_string())?;
    context
        .eval(Source::from_bytes(include_str!("pac_helpers.js")))
        .map_err(|e| format!("PAC helpers: {e}"))?;
    context
        .eval(Source::from_bytes(script))
        .map_err(|e| format!("PAC script: {e}"))?;
    let call = format!(
        "FindProxyForURL({}, {})",
        serde_json::to_string(url.as_str()).map_err(|e| e.to_string())?,
        serde_json::to_string(&host).map_err(|e| e.to_string())?
    );
    let value = context
        .eval(Source::from_bytes(&call))
        .map_err(|e| format!("FindProxyForURL: {e}"))?;
    let result = value
        .as_string()
        .ok_or("FindProxyForURL must return a string")?
        .to_std_string_escaped();
    if result.len() > MAX_RESULT {
        return Err("PAC result exceeds 8 KiB".into());
    }
    Ok(result)
}
#[cfg(test)]
mod fixtures {
    use super::*;
    use rustphp_net::pac::parse_result;
    use rustphp_net::{ProxyChoice, ProxySettings, SocksVersion};
    #[test]
    fn javascript_routes_real_host_and_path_and_strips_https_secrets() {
        let script = r#"function FindProxyForURL(url,host) {
            if (dnsDomainIs(host,'.corp.test') && shExpMatch(url,'http://*/private/*')) return 'PROXY gateway.test:80; SOCKS5 socks.test:1080; DIRECT';
            if (url.indexOf('secret')>=0 || url.indexOf('password')>=0) throw Error('leaked URL information');
            return 'DIRECT';
        }"#;
        let result = evaluate(script, "http://service.corp.test/private/report").unwrap();
        let routes = parse_result(&result, &ProxySettings::default()).unwrap();
        assert_eq!(routes.len(), 3);
        assert!(
            matches!(&routes[0],ProxyChoice::Http(proxy) if proxy.host == "gateway.test" && proxy.port == 80)
        );
        assert_eq!(
            evaluate(
                script,
                "https://user:password@service.corp.test/secret?token=secret"
            )
            .unwrap(),
            "DIRECT"
        );
    }
    #[test]
    fn dns_literal_globs_and_complete_calendar_helpers_do_not_need_external_services() {
        let script = r#"const OriginalDate=Date; Date=function(){return new OriginalDate('2026-10-15T12:30:45Z');};
            function FindProxyForURL() {
                if (!isInNet('192.0.2.7','192.0.2.0','255.255.255.0')) throw Error('subnet');
                if (dnsResolve('192.0.2.7')!=='192.0.2.7') throw Error('literal DNS');
                if (!shExpMatch('a.b[1]','a.b[?]') || shExpMatch('axb[1]','a.b[?]')) throw Error('glob escaping');
                if (!localHostOrDomainIs('server','server.corp.test') || dnsDomainLevels('server.corp.test')!==2) throw Error('host helpers');
                if (!weekdayRange('THU','THU','GMT') || !timeRange(12,30,12,31,'GMT')) throw Error('time');
                if (!dateRange(15,'OCT',2026,15,'OCT',2026,'GMT')) throw Error('date');
                return 'DIRECT';
            }"#;
        assert_eq!(evaluate(script, "http://calendar.test/").unwrap(), "DIRECT");
    }
    #[test]
    fn javascript_engine_upgrade_keeps_pac_capabilities_and_result_contract() {
        let script = r#"function FindProxyForURL() {
            if (typeof process !== 'undefined' || typeof require !== 'undefined' ||
                typeof fetch !== 'undefined' || typeof readFile !== 'undefined')
                throw Error('unexpected host capability');
            return 'DIRECT';
        }"#;
        assert_eq!(evaluate(script, "https://sandbox.test/").unwrap(), "DIRECT");
        // PAC is synchronous: promise results do not run queued module/jobs or
        // get coerced into a valid proxy route by the embedding layer.
        assert!(evaluate(
            "async function FindProxyForURL(){ return 'DIRECT'; }",
            "https://sandbox.test/"
        )
        .unwrap_err()
        .contains("must return a string"));
        assert!(evaluate(
            "function FindProxyForURL(){ return 'x'.repeat(8193); }",
            "https://sandbox.test/"
        )
        .unwrap_err()
        .contains("exceeds 8 KiB"));
        assert!(evaluate(
            "function FindProxyForURL(){ return FindProxyForURL(); }",
            "https://sandbox.test/"
        )
        .is_err());
    }
    #[test]
    fn malformed_and_unbounded_scripts_fail_without_implicit_direct() {
        assert!(evaluate(
            "function FindProxyForURL(){while(true){}}",
            "https://limit.test/"
        )
        .is_err());
        assert!(evaluate(
            "function FindProxyForURL(){return 42}",
            "https://limit.test/"
        )
        .is_err());
        assert!(parse_result(
            "PROXY user:password@proxy.test:8080",
            &ProxySettings::default()
        )
        .is_err());
        assert!(parse_result("INVALID proxy.test:80", &ProxySettings::default()).is_err());
        assert!(parse_result("", &ProxySettings::default()).is_err());
        assert!(evaluate(&"x".repeat(MAX_SCRIPT + 1), "https://limit.test/").is_err());
        let routes = parse_result(
            "SOCKS5 [2001:db8::1]:1080; DIRECT",
            &ProxySettings::default(),
        )
        .unwrap();
        assert!(
            matches!(&routes[0],ProxyChoice::Socks(proxy,SocksVersion::V5) if proxy.host == "2001:db8::1")
        );
    }
    #[test]
    fn install_registers_the_engine_for_rustphp_net() {
        install();
        assert!(rustphp_net::pac::has_engine());
        assert_eq!(
            rustphp_net::pac::evaluate(
                "function FindProxyForURL(){return 'DIRECT'}",
                "http://a.test/"
            )
            .unwrap(),
            "DIRECT"
        );
    }
}
