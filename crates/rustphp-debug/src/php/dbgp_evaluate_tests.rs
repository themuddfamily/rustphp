use super::*;
use std::{
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
};
fn engine(with_this: bool) -> (DbgpBackend, std::thread::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let worker = std::thread::spawn(move || {
        let mut stream = TcpStream::connect(address).unwrap();
        let init = r#"<init fileuri="file:///test.php" language="PHP" protocol_version="1.0"><engine version="3.4">Xdebug</engine></init>"#;
        write!(stream, "{}\0{init}\0", init.len()).unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut commands = Vec::new();
        loop {
            let mut bytes = Vec::new();
            if reader.read_until(0, &mut bytes).unwrap() == 0 {
                break;
            }
            let command = String::from_utf8(bytes[..bytes.len() - 1].to_vec()).unwrap();
            let tid = command
                .split_whitespace()
                .skip_while(|p| *p != "-i")
                .nth(1)
                .unwrap();
            let name = command.split_whitespace().next().unwrap();
            let body=match name{
                "feature_get"=>"line call exception".to_string(),
                "stack_get"=>if command.contains("-d 1"){r#"<stack level="1" filename="file:///test.php" lineno="3" where="caller"/>"#.into()}else{String::new()},
                "context_names"=>r#"<context name="Locals" id="0"/>"#.into(),
                "context_get"=>if with_this&&command.contains("-c 0"){r#"<property name="$this" fullname="$this" type="object" classname="C" children="0"/>"#.into()}else{r#"<property name="$local" fullname="$local" type="int">2</property><property name="$scalar" fullname="$scalar" type="string" size="70000">head</property>"#.into()},
                "property_get"=>if command.contains("-n $this") {r#"<property name="$this" fullname="$this" type="object" classname="C" children="1" numchildren="3" page="0" pagesize="100"><property name="count" fullname="$this->count" type="int" facet="public">2</property><property name="label" fullname="$this->label" type="string" facet="private" size="1">x</property><property name="total" fullname="C::total" type="int" facet="static public">9</property></property>"#.into()} else if command.contains("oversized") {r#"<property name="$oversized" fullname="$oversized" type="string" size="8388609">head</property>"#.into()} else if command.contains("scalar") {r#"<property name="$scalar" fullname="$scalar" type="string" size="70000">head</property>"#.into()} else if command.contains("missing"){r#"<error code="300"><message>Missing outer property</message></error>"#.into()}else{r#"<property name="$array" fullname="$array" type="array" children="1" numchildren="1" page="0" pagesize="100"><property name="key" fullname="$array['key']" type="int">42</property></property>"#.into()},
                "eval"=>r#"<property name="result" fullname="falseIdentity" type="array" children="1" numchildren="1"><property name="child" fullname="$currentWrong" type="array" children="1" numchildren="1"><property name="leaf" fullname="$currentWrong['leaf']" type="int">7</property></property></property>"#.into(),
                _=>String::new(),
            };
            let response = if name == "property_value" {
                format!(
                    r#"<response command="property_value" transaction_id="{tid}" encoding="base64" size="9">cmF3CnZhbHVl</response>"#
                )
            } else if name == "run" {
                format!(
                    r#"<response command="run" transaction_id="{tid}" status="break" reason="ok"/>"#
                )
            } else {
                format!(
                    r#"<response command="{name}" transaction_id="{tid}" success="1">{body}</response>"#
                )
            };
            write!(stream, "{}\0{response}\0", response.len()).unwrap();
            commands.push(command);
        }
        commands
    });
    let (stream, _) = listener.accept().unwrap();
    let connection = DbgpConnection::handshake(stream, Duration::from_secs(2)).unwrap();
    let backend =
        DbgpBackend::new(connection, PathMapper::default(), DbgpOptions::default()).unwrap();
    (backend, worker)
}
#[test]
fn property_paths_preserve_literal_keys_and_refuse_effectful_or_ambiguous_expressions() {
    for path in [
        "$value",
        "$this->field",
        "$array[-1]",
        "$array['some key']",
        "$array[\"key\"]",
        "$this -> array [0]",
    ] {
        assert!(property_path(path).is_some(), "{path}")
    }
    for expr in [
        "$a++",
        "$a+$b",
        "$a[$b]",
        "$a[010]",
        "$a[\"$b\"]",
        "$a['\\n']",
        "$a->method()",
        "$a=1",
        "f()",
        "$$dynamic",
        "$a[]",
    ] {
        assert!(property_path(expr).is_none(), "{expr}")
    }
}
#[test]
fn outer_property_failure_and_complex_expression_never_fall_back_to_current_frame_eval() {
    let (mut backend, worker) = engine(false);
    assert!(backend.evaluate("$missing", Some(2), "watch").is_err());
    assert!(backend.evaluate("$local++", Some(2), "repl").is_err());
    assert!(backend.evaluate("mutate()", Some(2), "repl").is_err());
    drop(backend);
    let commands = worker.join().unwrap();
    assert!(commands
        .iter()
        .any(|c| c.starts_with("property_get") && c.contains("-d 1")));
    assert!(!commands.iter().any(|c| c.starts_with("eval ")));
}
#[test]
fn proven_outer_paths_preserve_depth_through_paging_and_set_value() {
    let (mut backend, worker) = engine(false);
    let result = backend.evaluate("$array", Some(2), "watch").unwrap();
    assert!(result.reference > 0);
    let children = backend.variables(result.reference).unwrap();
    assert_eq!(children[0].value, "42");
    backend.set_variable(result.reference, "key", "43").unwrap();
    drop(backend);
    let commands = worker.join().unwrap();
    for command in commands
        .iter()
        .filter(|c| c.starts_with("property_get") || c.starts_with("property_set"))
    {
        assert!(command.contains("-d 1"), "{command}")
    }
    assert!(!commands.iter().any(|c| c.starts_with("eval ")));
}
#[test]
fn top_frame_arbitrary_eval_returns_recursively_readonly_inline_children() {
    let (mut backend, worker) = engine(false);
    let result = backend.evaluate("make_array()", Some(1), "repl").unwrap();
    let children = backend.variables(result.reference).unwrap();
    assert!(children[0].evaluate_name.is_none());
    let nested = backend.variables(children[0].reference).unwrap();
    assert_eq!(nested[0].value, "7");
    assert!(nested[0].evaluate_name.is_none());
    assert!(backend
        .set_variable(children[0].reference, "leaf", "9")
        .is_err());
    drop(backend);
    let commands = worker.join().unwrap();
    assert_eq!(
        commands.iter().filter(|c| c.starts_with("eval ")).count(),
        1
    );
    assert!(!commands
        .iter()
        .any(|c| c.starts_with("property_get ") || c.starts_with("property_set ")));
}
#[test]
fn completion_only_offers_actual_this_and_checks_requested_outer_frame() {
    for this in [false, true] {
        let (mut backend, worker) = engine(this);
        let items = backend.completions(Some(2), "$t");
        assert_eq!(items.contains(&"$this".into()), this);
        assert!(backend.completions(Some(99), "$").is_empty());
        drop(backend);
        let commands = worker.join().unwrap();
        assert!(!commands
            .iter()
            .any(|c| c.starts_with("context_get") && c.contains("-d 98")));
    }
}
#[test]
fn invalid_and_running_frame_requests_send_no_evaluation_and_handles_never_rebind_after_resume() {
    let (mut backend, worker) = engine(false);
    for frame in [0, -1, i64::MAX] {
        assert!(backend.evaluate("$array", Some(frame), "watch").is_err());
    }
    assert!(backend.evaluate("$array", Some(99), "watch").is_err());
    let old = backend
        .evaluate("$array", Some(2), "watch")
        .unwrap()
        .reference;
    backend.resume(Resume::Continue).unwrap();
    assert!(backend.evaluate("$array", Some(2), "watch").is_err());
    assert!(backend.variables(old).is_err());
    backend.poll_events(Duration::from_secs(1));
    let new = backend
        .evaluate("$array", Some(2), "watch")
        .unwrap()
        .reference;
    assert_ne!(old, new);
    assert!(backend.variables(old).is_err());
    drop(backend);
    let commands = worker.join().unwrap();
    assert!(!commands.iter().any(|c| c.starts_with("eval ")));
    assert!(!commands
        .iter()
        .any(|c| c.starts_with("property_get") && c.contains("-d 98")));
}
#[test]
fn hover_lookup_failure_does_not_execute_a_magic_property_fallback() {
    let (mut backend, worker) = engine(false);
    assert!(backend.evaluate("$missing", Some(1), "hover").is_err());
    drop(backend);
    assert!(!worker
        .join()
        .unwrap()
        .iter()
        .any(|c| c.starts_with("eval ")));
}

#[test]
fn full_scalar_reads_exact_unquoted_bytes_from_the_selected_frame_without_eval() {
    let (mut backend, worker) = engine(false);
    let initial = backend.evaluate("$scalar", Some(2), "watch").unwrap();
    assert!(initial.value.contains("truncated"));
    let full = backend.full_value(None, "$scalar", Some(2)).unwrap();
    assert_eq!(full["value"], "raw\nvalue");
    assert_eq!(full["encoding"], "utf-8");
    assert_eq!(full["byteLength"], 9);
    assert!(backend.full_value(None, "$scalar", Some(1)).is_err());
    assert!(backend.full_value(None, "$unrecorded", Some(2)).is_err());
    drop(backend);
    let commands = worker.join().unwrap();
    let reads: Vec<_> = commands
        .iter()
        .filter(|c| c.starts_with("property_value"))
        .collect();
    assert_eq!(reads.len(), 1);
    assert!(reads[0].contains("-d 1"));
    assert!(reads[0].contains("-c 0"));
    assert!(reads[0].contains("-m 8388608"));
    assert!(!commands.iter().any(|c| c.starts_with("eval ")));
}
#[test]
fn full_scalar_refuses_large_unknown_inline_running_and_stale_provenance() {
    let (mut backend, worker) = engine(false);
    backend.evaluate("$oversized", Some(2), "watch").unwrap();
    assert!(backend.full_value(None, "$oversized", Some(2)).is_err());
    let inline = backend.evaluate("make_array()", Some(1), "repl").unwrap();
    assert!(backend
        .full_value(Some(inline.reference), "child", Some(1))
        .is_err());
    backend.evaluate("$scalar", Some(2), "watch").unwrap();
    backend.resume(Resume::Continue).unwrap();
    assert!(backend.full_value(None, "$scalar", Some(2)).is_err());
    backend.poll_events(Duration::from_secs(1));
    assert!(backend.full_value(None, "$scalar", Some(2)).is_err());
    drop(backend);
    assert!(!worker
        .join()
        .unwrap()
        .iter()
        .any(|c| c.starts_with("property_value")));
}

#[test]
fn full_scalar_bridge_uses_only_captured_container_child_identity() {
    let (mut backend, worker) = engine(false);
    let scope = backend.scopes(2).unwrap().remove(0);
    backend.variables(scope.reference).unwrap();
    let mut sources = Vec::new();
    let result = super::super::super::bridge::handle(
        "rustphp/fullValue",
        &json!({"container":scope.reference,"name":"$scalar","frameId":2}),
        &mut backend,
        "fixture",
        &mut sources,
    )
    .unwrap();
    assert_eq!(result["value"], "raw\nvalue");
    assert!(backend
        .full_value(Some(scope.reference), "$not_in_container", Some(2))
        .is_err());
    drop(backend);
    let commands = worker.join().unwrap();
    assert_eq!(
        commands
            .iter()
            .filter(|c| c.starts_with("property_value"))
            .count(),
        1
    );
}

#[test]
fn member_completion_reads_the_object_path_in_the_selected_frame_without_eval() {
    let (mut backend, worker) = engine(true);
    assert_eq!(
        backend.completions(Some(2), "$this->"),
        vec!["count".to_string(), "label".to_string()]
    );
    assert_eq!(
        backend.completions(Some(1), "$this->la"),
        vec!["label".to_string()]
    );
    assert!(backend.completions(Some(1), "$this->label").is_empty());
    // Effectful or ambiguous bases are never read or executed.
    assert!(backend.completions(Some(1), "make()->na").is_empty());
    assert!(backend.completions(Some(1), "$a[$b]->na").is_empty());
    assert!(backend.completions(Some(99), "$this->").is_empty());
    drop(backend);
    let commands = worker.join().unwrap();
    let reads: Vec<_> = commands
        .iter()
        .filter(|c| c.starts_with("property_get"))
        .collect();
    assert_eq!(reads.len(), 3, "{reads:?}");
    assert!(reads[0].contains("-d 1") && reads[0].contains("-n $this"));
    assert!(reads[1].contains("-d 0") && reads[2].contains("-d 0"));
    assert!(!commands.iter().any(|c| c.starts_with("eval ")));
}
