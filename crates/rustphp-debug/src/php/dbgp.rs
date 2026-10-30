//! DBGp wire format (<https://xdebug.org/docs/dbgp>): commands are
//! `name -i TID -a value … [-- base64(data)]\0`; the engine answers with
//! `LENGTH\0<xml>\0` packets — `init`, `response`, `stream` and `notify`.

use std::collections::BTreeMap;

/// Standard base64 (RFC 4648) without line breaks.
pub fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Decodes base64, ignoring whitespace; `None` on invalid input.
pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let value = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let clean: Vec<u8> = text.bytes().filter(|c| !c.is_ascii_whitespace()).collect();
    let trimmed: &[u8] = {
        let mut end = clean.len();
        while end > 0 && clean[end - 1] == b'=' {
            end -= 1;
        }
        &clean[..end]
    };
    let mut out = Vec::with_capacity(trimmed.len() * 3 / 4);
    for chunk in trimmed.chunks(4) {
        if chunk.len() == 1 {
            return None;
        }
        let mut n = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            n |= value(c)? << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
    }
    Some(out)
}

/// A DBGp command ready to be sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    pub name: String,
    /// `(-flag, value)` arguments other than `-i`.
    pub args: Vec<(char, String)>,
    /// Data after `--` (sent base64 encoded).
    pub data: Option<String>,
}

impl Command {
    pub fn new(name: &str) -> Self {
        Command {
            name: name.into(),
            args: Vec::new(),
            data: None,
        }
    }

    pub fn arg(mut self, flag: char, value: impl Into<String>) -> Self {
        self.args.push((flag, value.into()));
        self
    }

    pub fn data(mut self, data: impl Into<String>) -> Self {
        self.data = Some(data.into());
        self
    }

    /// The wire bytes for transaction `tid` (NUL terminated).
    pub fn encode(&self, tid: u64) -> Vec<u8> {
        let mut line = format!("{} -i {tid}", self.name);
        for (flag, value) in &self.args {
            line.push_str(&format!(" -{flag} {}", quote_arg(value)));
        }
        if let Some(data) = &self.data {
            line.push_str(" -- ");
            line.push_str(&base64_encode(data.as_bytes()));
        }
        let mut bytes = line.into_bytes();
        bytes.push(0);
        bytes
    }
}

/// Quotes an argument value when it contains spaces, quotes or NULs.
pub fn quote_arg(value: &str) -> String {
    if !value.is_empty()
        && !value
            .chars()
            .any(|c| c.is_whitespace() || c == '"' || c == '\\' || c == '\0')
    {
        return value.to_string();
    }
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\0' => out.push_str("\\0"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Splits engine output into complete packet bodies (`LENGTH\0xml\0`).
#[derive(Default, Debug)]
pub struct PacketReader {
    buffer: Vec<u8>,
}

impl PacketReader {
    pub fn push(&mut self, bytes: &[u8]) {
        self.buffer.extend_from_slice(bytes);
    }

    /// The next complete packet body, if any. Malformed length prefixes are
    /// reported as errors (the stream cannot be resynchronised).
    pub fn next_packet(&mut self) -> Result<Option<String>, String> {
        let Some(nul) = self.buffer.iter().position(|&b| b == 0) else {
            if self.buffer.len() > 32 {
                return Err("DBGp: missing packet length".into());
            }
            return Ok(None);
        };
        let length: usize = std::str::from_utf8(&self.buffer[..nul])
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .ok_or_else(|| "DBGp: invalid packet length".to_string())?;
        if length > 12 * 1024 * 1024 {
            return Err("DBGp packet exceeds 12 MiB limit".into());
        }
        let start = nul + 1;
        if self.buffer.len() < start + length + 1 {
            return Ok(None);
        }
        let body = self.buffer[start..start + length].to_vec();
        self.buffer.drain(..start + length + 1);
        // Xdebug declares iso-8859-1 but sends UTF-8 (values are base64).
        Ok(Some(match String::from_utf8(body) {
            Ok(text) => text,
            Err(error) => error.into_bytes().iter().map(|&b| b as char).collect(),
        }))
    }
}

/// `<init>` packet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Init {
    pub fileuri: String,
    pub idekey: Option<String>,
    pub appid: Option<String>,
    pub language: String,
    pub language_version: Option<String>,
    pub protocol_version: String,
    pub engine: String,
    pub engine_version: String,
    /// `xdebug:ctrl_socket` (Xdebug 3.3+ control socket for pausing).
    pub ctrl_socket: Option<String>,
}

/// One frame of `stack_get`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StackEntry {
    pub level: u32,
    pub where_: String,
    pub kind: String,
    pub filename: String,
    pub lineno: usize,
}

/// A variable (`property`), possibly with its first-level children.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Property {
    pub name: String,
    pub fullname: String,
    /// `int`, `float`, `bool`, `string`, `null`, `array`, `object`,
    /// `resource`, `uninitialized`, …
    pub kind: String,
    pub classname: Option<String>,
    /// `public`, `protected`, `private`, `static` …
    pub facet: Option<String>,
    pub has_children: bool,
    pub numchildren: usize,
    pub page: usize,
    pub pagesize: usize,
    /// String length (`size`).
    pub size: Option<usize>,
    /// Byte count before lossy UTF-8 display conversion.
    pub received_bytes: Option<usize>,
    /// The decoded scalar value.
    pub value: Option<String>,
    pub children: Vec<Property>,
}

impl Property {
    /// The value as the Variables view shows it.
    pub fn display(&self) -> String {
        match self.kind.as_str() {
            "string" => format!(
                "\"{}\"",
                self.value.as_deref().unwrap_or("").replace('"', "\\\"")
            ),
            "array" => format!("array({})", self.numchildren),
            "object" => match &self.classname {
                Some(class) => format!("{{{class}}}"),
                None => "object".into(),
            },
            "null" => "null".into(),
            "uninitialized" => "uninitialized".into(),
            "bool" => match self.value.as_deref() {
                Some("1") => "true".into(),
                Some("0") => "false".into(),
                other => other.unwrap_or("").to_string(),
            },
            _ => self.value.clone().unwrap_or_default(),
        }
    }

    /// The type shown next to the value (`ClassName` for objects).
    pub fn type_label(&self) -> String {
        match (&self.kind[..], &self.classname) {
            ("object", Some(class)) => class.clone(),
            _ => self.kind.clone(),
        }
    }
}

/// Execution state returned by the DBGp status/continuation commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecutionStatus {
    Starting,
    Stopping,
    Stopped,
    Running,
    Break,
    Detached,
}
impl ExecutionStatus {
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "starting" => Self::Starting,
            "stopping" => Self::Stopping,
            "stopped" => Self::Stopped,
            "running" => Self::Running,
            "break" => Self::Break,
            "detached" => Self::Detached,
            _ => return None,
        })
    }
}
/// A breakpoint as reported by `breakpoint_list` / `breakpoint_resolved`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BreakpointInfo {
    pub id: String,
    pub kind: String,
    pub filename: Option<String>,
    pub lineno: Option<usize>,
    pub state: String,
    pub resolved: Option<String>,
    pub hit_count: usize,
    pub hit_value: usize,
    pub hit_condition: String,
    pub expression: Option<String>,
}

/// A `<response>` packet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Response {
    /// Exact bytes of property_value, never a lossy display conversion.
    pub value_bytes: Option<Vec<u8>>,
    pub command: String,
    pub transaction_id: u64,
    pub status: Option<String>,
    pub reason: Option<String>,
    /// `(code, message)` of an `<error>` child.
    pub error: Option<(u32, String)>,
    /// Attributes of the response element (`id`, `success`, `feature`, …).
    pub attrs: BTreeMap<String, String>,
    /// `xdebug:message` location of a break: `(fileuri, line)`.
    pub location: Option<(String, usize)>,
    /// Text content (`feature_get`, `source`; base64 decoded when encoded).
    pub text: Option<String>,
    pub stack: Vec<StackEntry>,
    /// `(name, id)` of `context_names`.
    pub contexts: Vec<(String, u32)>,
    pub properties: Vec<Property>,
    pub breakpoints: Vec<BreakpointInfo>,
    /// `xdebug:message` text of exception breaks (`exception` / `code`).
    pub exception: Option<(String, String)>,
    /// `typemap_get`: `(name, type, xsi:type)` of each `<map>`.
    pub typemap: Vec<(String, String, String)>,
}

impl Response {
    pub fn is_ok(&self) -> bool {
        self.error.is_none()
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.get(name).map(String::as_str)
    }
}

/// A parsed engine packet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Packet {
    Init(Init),
    Response(Response),
    /// `stdout` / `stderr` output.
    Stream {
        kind: String,
        text: String,
    },
    /// `breakpoint_resolved`, `error`, … notifications.
    Notify {
        name: String,
        breakpoint: Option<BreakpointInfo>,
        message: Option<String>,
    },
}

fn attr(node: roxmltree::Node, name: &str) -> Option<String> {
    node.attributes()
        .find(|a| a.name() == name)
        .map(|a| a.value().to_string())
}

/// Text of a node, base64 decoded when `encoding="base64"`.
fn node_text(node: roxmltree::Node) -> Option<String> {
    let raw: String = node
        .children()
        .filter(|c| c.is_text())
        .filter_map(|c| c.text())
        .collect();
    if attr(node, "encoding").as_deref() == Some("base64") {
        base64_decode(raw.trim()).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
    } else if raw.is_empty() {
        None
    } else {
        Some(raw)
    }
}

fn parse_property(node: roxmltree::Node) -> Property {
    // Extended properties put name/fullname/value in base64 child elements.
    let child = |name: &str| {
        node.children()
            .find(|c| c.is_element() && c.tag_name().name() == name)
    };
    let name = attr(node, "name")
        .or_else(|| child("name").and_then(node_text))
        .unwrap_or_default();
    let fullname = attr(node, "fullname")
        .or_else(|| child("fullname").and_then(node_text))
        .unwrap_or_else(|| name.clone());
    let value = match child("value") {
        Some(v) => node_text(v),
        None => node_text(node),
    };
    let number = |key: &str| attr(node, key).and_then(|v| v.parse().ok());
    Property {
        name,
        fullname,
        kind: attr(node, "type").unwrap_or_default(),
        classname: attr(node, "classname"),
        facet: attr(node, "facet"),
        has_children: attr(node, "children").as_deref() == Some("1"),
        numchildren: number("numchildren").unwrap_or(0),
        page: number("page").unwrap_or(0),
        pagesize: number("pagesize").unwrap_or(0),
        size: number("size"),
        received_bytes: {
            let v = child("value").unwrap_or(node);
            let raw: String = v
                .children()
                .filter(|c| c.is_text())
                .filter_map(|c| c.text())
                .collect();
            if attr(v, "encoding").as_deref() == Some("base64") {
                base64_decode(raw.trim()).map(|b| b.len())
            } else {
                Some(raw.len())
            }
        },
        value,
        children: node
            .children()
            .filter(|c| c.is_element() && c.tag_name().name() == "property")
            .map(parse_property)
            .collect(),
    }
}

fn parse_breakpoint(node: roxmltree::Node) -> BreakpointInfo {
    BreakpointInfo {
        id: attr(node, "id").unwrap_or_default(),
        kind: attr(node, "type").unwrap_or_default(),
        filename: attr(node, "filename"),
        lineno: attr(node, "lineno").and_then(|v| v.parse().ok()),
        state: attr(node, "state").unwrap_or_default(),
        resolved: attr(node, "resolved"),
        hit_value: attr(node, "hit_value")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0),
        hit_condition: attr(node, "hit_condition").unwrap_or_else(|| ">=".into()),
        expression: node
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "expression")
            .and_then(node_text)
            .or_else(|| attr(node, "expression")),
        hit_count: attr(node, "hit_count")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0),
    }
}

/// Parses one packet body.
pub fn parse_packet(xml: &str) -> Result<Packet, String> {
    if xml.len() > 12 * 1024 * 1024 {
        return Err("DBGp XML exceeds 12 MiB limit".into());
    }
    let document = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 4_000_000,
            ..Default::default()
        },
    )
    .map_err(|e| format!("DBGp: invalid XML: {e}"))?;
    let root = document.root_element();
    let elements = |name: &'static str| {
        root.children()
            .filter(move |c| c.is_element() && c.tag_name().name() == name)
    };
    match root.tag_name().name() {
        "init" => {
            let engine = elements("engine").next();
            Ok(Packet::Init(Init {
                fileuri: attr(root, "fileuri").unwrap_or_default(),
                idekey: attr(root, "idekey").filter(|k| !k.is_empty()),
                appid: attr(root, "appid"),
                language: attr(root, "language").unwrap_or_default(),
                language_version: attr(root, "language_version"),
                protocol_version: attr(root, "protocol_version").unwrap_or_default(),
                engine: engine.and_then(node_text).unwrap_or_default(),
                engine_version: engine.and_then(|e| attr(e, "version")).unwrap_or_default(),
                ctrl_socket: attr(root, "ctrl_socket"),
            }))
        }
        "stream" => Ok(Packet::Stream {
            kind: attr(root, "type").unwrap_or_else(|| "stdout".into()),
            text: node_text(root).unwrap_or_default(),
        }),
        "notify" => Ok(Packet::Notify {
            name: attr(root, "name").unwrap_or_default(),
            breakpoint: elements("breakpoint").next().map(parse_breakpoint),
            message: root
                .descendants()
                .find(|c| c.is_element() && c.tag_name().name() == "message")
                .and_then(node_text),
        }),
        "response" => {
            let mut response = Response {
                command: attr(root, "command").unwrap_or_default(),
                transaction_id: attr(root, "transaction_id")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0),
                status: attr(root, "status"),
                reason: attr(root, "reason"),
                attrs: root
                    .attributes()
                    .map(|a| (a.name().to_string(), a.value().to_string()))
                    .collect(),
                text: node_text(root),
                ..Default::default()
            };
            if response.command == "property_value"
                && !root
                    .children()
                    .any(|n| n.is_element() && n.tag_name().name() == "error")
            {
                let raw: String = root
                    .children()
                    .filter(|n| n.is_text())
                    .filter_map(|n| n.text())
                    .collect();
                if raw.len() > 12 * 1024 * 1024 {
                    return Err("Scalar response exceeds encoded limit".into());
                }
                let declared = response
                    .attr("size")
                    .and_then(|v| v.parse::<usize>().ok())
                    .ok_or_else(|| "Scalar response has no valid byte length".to_string())?;
                if declared > 8 * 1024 * 1024 {
                    return Err("Scalar exceeds 8 MiB decoded limit".into());
                }
                if attr(root, "encoding").as_deref() == Some("base64") {
                    let data = raw
                        .bytes()
                        .filter(|b| !b.is_ascii_whitespace() && *b != b'=')
                        .count();
                    if data * 6 / 8 != declared {
                        return Err("Scalar encoded length disagrees with byte length".into());
                    }
                } else if raw.len() != declared {
                    return Err("Scalar response is incomplete".into());
                }
                response.value_bytes =
                    Some(if attr(root, "encoding").as_deref() == Some("base64") {
                        base64_decode(raw.trim())
                            .ok_or_else(|| "Invalid scalar base64".to_string())?
                    } else {
                        if !attr(root, "encoding")
                            .as_deref()
                            .is_none_or(|e| e == "none" || e == "utf-8")
                        {
                            return Err("Unsupported scalar encoding".into());
                        }
                        raw.into_bytes()
                    });
            }
            for node in root.children().filter(|c| c.is_element()) {
                match node.tag_name().name() {
                    "error" => {
                        let code = attr(node, "code").and_then(|v| v.parse().ok()).unwrap_or(0);
                        let message = node
                            .children()
                            .find(|c| c.is_element() && c.tag_name().name() == "message")
                            .and_then(node_text)
                            .unwrap_or_default();
                        response.error = Some((code, message));
                    }
                    "message" => {
                        if let (Some(file), Some(line)) =
                            (attr(node, "filename"), attr(node, "lineno"))
                        {
                            response.location = Some((file, line.parse().unwrap_or(0)));
                        }
                        if let Some(exception) = attr(node, "exception") {
                            response.exception =
                                Some((exception, node_text(node).unwrap_or_default()));
                        }
                    }
                    "stack" => response.stack.push(StackEntry {
                        level: attr(node, "level")
                            .and_then(|v| v.parse().ok())
                            .unwrap_or(0),
                        where_: attr(node, "where").unwrap_or_default(),
                        kind: attr(node, "type").unwrap_or_default(),
                        filename: attr(node, "filename").unwrap_or_default(),
                        lineno: attr(node, "lineno")
                            .and_then(|v| v.parse().ok())
                            .unwrap_or(0),
                    }),
                    "context" => response.contexts.push((
                        attr(node, "name").unwrap_or_default(),
                        attr(node, "id").and_then(|v| v.parse().ok()).unwrap_or(0),
                    )),
                    "property" => response.properties.push(parse_property(node)),
                    "breakpoint" => response.breakpoints.push(parse_breakpoint(node)),
                    "map" => response.typemap.push((
                        attr(node, "name").unwrap_or_default(),
                        attr(node, "type").unwrap_or_default(),
                        node.attributes()
                            .find(|a| a.name() == "type" && a.namespace().is_some())
                            .map(|a| a.value().to_string())
                            .unwrap_or_default(),
                    )),
                    _ => {}
                }
            }
            Ok(Packet::Response(response))
        }
        other => Err(format!("DBGp: unexpected packet <{other}>")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trip() {
        for text in ["", "a", "ab", "abc", "$x == 21", "héllo ✓\0"] {
            let encoded = base64_encode(text.as_bytes());
            assert_eq!(base64_decode(&encoded).unwrap(), text.as_bytes());
        }
        assert_eq!(base64_encode(b"$x == 21"), "JHggPT0gMjE=");
        assert_eq!(base64_decode("aMOpbGxv").unwrap(), "héllo".as_bytes());
        assert!(base64_decode("a").is_none());
        assert!(base64_decode("@@@@").is_none());
    }

    #[test]
    fn commands_encode_with_quoting_and_base64_data() {
        let cmd = Command::new("breakpoint_set")
            .arg('t', "conditional")
            .arg('f', "file:///a b/c.php")
            .arg('n', "5")
            .data("$x == 21");
        assert_eq!(
            cmd.encode(7),
            b"breakpoint_set -i 7 -t conditional -f \"file:///a b/c.php\" -n 5 -- JHggPT0gMjE=\0"
        );
        assert_eq!(Command::new("run").encode(1), b"run -i 1\0");
        assert_eq!(quote_arg("$a[\"k\"]"), "\"$a[\\\"k\\\"]\"");
        assert_eq!(quote_arg(""), "\"\"");
    }

    #[test]
    fn packet_reader_splits_and_waits_for_complete_packets() {
        let mut reader = PacketReader::default();
        reader.push(b"4\0<a/>");
        assert_eq!(reader.next_packet().unwrap(), None);
        reader.push(b"\x004\0<b/");
        assert_eq!(reader.next_packet().unwrap().as_deref(), Some("<a/>"));
        assert_eq!(reader.next_packet().unwrap(), None);
        reader.push(b">\0");
        assert_eq!(reader.next_packet().unwrap().as_deref(), Some("<b/>"));
        let mut bad = PacketReader::default();
        bad.push(b"x\0<a/>\0");
        assert!(bad.next_packet().is_err());
    }

    const NS: &str =
        r#"xmlns="urn:debugger_protocol_v1" xmlns:xdebug="https://xdebug.org/dbgp/xdebug""#;

    #[test]
    fn parses_init_and_break_responses() {
        let init = format!(
            r#"<?xml version="1.0" encoding="iso-8859-1"?><init {NS} fileuri="file:///t.php" language="PHP" xdebug:language_version="8.4.26" protocol_version="1.0" appid="17" idekey="RUSTPHP" xdebug:ctrl_socket="xdebug-ctrl.17"><engine version="3.5.3"><![CDATA[Xdebug]]></engine></init>"#
        );
        let Packet::Init(init) = parse_packet(&init).unwrap() else {
            panic!()
        };
        assert_eq!(init.fileuri, "file:///t.php");
        assert_eq!(init.idekey.as_deref(), Some("RUSTPHP"));
        assert_eq!(
            (init.engine.as_str(), init.engine_version.as_str()),
            ("Xdebug", "3.5.3")
        );
        assert_eq!(init.ctrl_socket.as_deref(), Some("xdebug-ctrl.17"));
        let run = format!(
            r#"<response {NS} command="run" transaction_id="9" status="break" reason="ok"><xdebug:message filename="file:///t.php" lineno="5"></xdebug:message></response>"#
        );
        let Packet::Response(r) = parse_packet(&run).unwrap() else {
            panic!()
        };
        assert_eq!((r.command.as_str(), r.transaction_id), ("run", 9));
        assert_eq!(r.status.as_deref(), Some("break"));
        assert_eq!(r.location, Some(("file:///t.php".into(), 5)));
        let exception = format!(
            r#"<response {NS} command="run" transaction_id="3" status="break" reason="ok"><xdebug:message filename="file:///t.php" lineno="3" exception="RuntimeException" code="0"><![CDATA[boom]]></xdebug:message></response>"#
        );
        let Packet::Response(r) = parse_packet(&exception).unwrap() else {
            panic!()
        };
        assert_eq!(
            r.exception,
            Some(("RuntimeException".into(), "boom".into()))
        );
    }

    #[test]
    fn parses_properties_including_extended_and_paged_ones() {
        let xml = format!(
            r#"<response {NS} command="context_get" transaction_id="12" context="0"><property name="$arr" fullname="$arr" type="array" children="1" numchildren="3" page="0" pagesize="32"><property name="k" fullname="$arr[&quot;k&quot;]" type="array" children="1" numchildren="3"></property><property name="o" fullname="$arr[&quot;o&quot;]" type="object" classname="P" children="1" numchildren="4"></property><property type="string" size="6"><name encoding="base64"><![CDATA[cw==]]></name><fullname encoding="base64"><![CDATA[JGFyclsicyJd]]></fullname><value encoding="base64"><![CDATA[aMOpbGxv]]></value></property></property><property name="$x" fullname="$x" type="int"><![CDATA[21]]></property><property name="$c" fullname="$c" facet="private" type="string" size="1" encoding="base64"><![CDATA[eA==]]></property><property name="$y" fullname="$y" type="uninitialized"></property></response>"#
        );
        let Packet::Response(r) = parse_packet(&xml).unwrap() else {
            panic!()
        };
        assert_eq!(r.properties.len(), 4);
        let arr = &r.properties[0];
        assert_eq!(
            (arr.kind.as_str(), arr.numchildren, arr.pagesize),
            ("array", 3, 32)
        );
        assert_eq!(arr.display(), "array(3)");
        assert_eq!(arr.children[0].fullname, "$arr[\"k\"]");
        assert_eq!(arr.children[1].display(), "{P}");
        assert_eq!(arr.children[1].type_label(), "P");
        let s = &arr.children[2];
        assert_eq!((s.name.as_str(), s.fullname.as_str()), ("s", "$arr[\"s\"]"));
        assert_eq!(s.display(), "\"héllo\"");
        assert_eq!(r.properties[1].display(), "21");
        assert_eq!(r.properties[2].value.as_deref(), Some("x"));
        assert_eq!(r.properties[2].facet.as_deref(), Some("private"));
        assert_eq!(r.properties[3].display(), "uninitialized");
    }

    #[test]
    fn parses_stack_contexts_errors_notifications_and_streams() {
        let stack = format!(
            r#"<response {NS} command="stack_get" transaction_id="10"><stack where="f" level="0" type="file" filename="file:///t.php" lineno="5"></stack><stack where="{{main}}" level="1" type="file" filename="file:///t.php" lineno="8"></stack></response>"#
        );
        let Packet::Response(r) = parse_packet(&stack).unwrap() else {
            panic!()
        };
        assert_eq!(r.stack.len(), 2);
        assert_eq!(
            (r.stack[1].where_.as_str(), r.stack[1].lineno),
            ("{main}", 8)
        );
        let contexts = format!(
            r#"<response {NS} command="context_names" transaction_id="11"><context name="Locals" id="0"></context><context name="Superglobals" id="1"></context><context name="User defined constants" id="2"></context></response>"#
        );
        let Packet::Response(r) = parse_packet(&contexts).unwrap() else {
            panic!()
        };
        assert_eq!(r.contexts[2], ("User defined constants".into(), 2));
        let error = format!(
            r#"<response {NS} command="eval" transaction_id="16" status="break" reason="ok"><error code="206"><message><![CDATA[error evaluating code: Call to undefined function nosuchfn()]]></message></error></response>"#
        );
        let Packet::Response(r) = parse_packet(&error).unwrap() else {
            panic!()
        };
        assert_eq!(r.error.as_ref().map(|e| e.0), Some(206));
        assert!(!r.is_ok());
        let notify = format!(
            r#"<notify {NS} name="breakpoint_resolved"><breakpoint type="line" resolved="resolved" filename="file:///t.php" lineno="6" state="enabled" hit_count="0" hit_value="0" id="184840001"></breakpoint></notify>"#
        );
        let Packet::Notify {
            name, breakpoint, ..
        } = parse_packet(&notify).unwrap()
        else {
            panic!()
        };
        assert_eq!(name, "breakpoint_resolved");
        let bp = breakpoint.unwrap();
        assert_eq!((bp.id.as_str(), bp.lineno), ("184840001", Some(6)));
        let stream =
            format!(r#"<stream {NS} type="stdout" encoding="base64"><![CDATA[aGkK]]></stream>"#);
        assert_eq!(
            parse_packet(&stream).unwrap(),
            Packet::Stream {
                kind: "stdout".into(),
                text: "hi\n".into()
            }
        );
        assert!(parse_packet("<bogus/>").is_err());
        assert!(parse_packet("not xml").is_err());
    }
}

#[cfg(test)]
mod full_scalar_tests {
    use super::*;
    #[test]
    fn binary_payload_remains_exact_despite_lossy_display_text() {
        let Packet::Response(response)=parse_packet(r#"<response command="property_value" transaction_id="1" size="3" encoding="base64">/wBh</response>"#).unwrap() else {panic!()};
        assert_eq!(response.value_bytes, Some(vec![255, 0, b'a']));
    }
    #[test]
    fn malformed_encoding_and_packet_lengths_fail_before_waiting_for_payload() {
        assert!(parse_packet(
            r#"<response command="property_value" encoding="base64">!</response>"#
        )
        .is_err());
        assert!(parse_packet(
            r#"<response command="property_value" encoding="rot13">abc</response>"#
        )
        .is_err());
        let mut reader = PacketReader::default();
        reader.push(b"16777217\0");
        assert!(reader.next_packet().is_err());
    }
    #[test]
    fn empty_string_is_an_exact_empty_value() {
        let Packet::Response(r) = parse_packet(
            r#"<response command="property_value" size="0" encoding="base64"></response>"#,
        )
        .unwrap() else {
            panic!()
        };
        assert_eq!(r.value_bytes, Some(Vec::new()));
    }
}

#[cfg(test)]
mod breakpoint_inventory_tests {
    use super::*;
    #[test]
    fn status_is_typed_without_treating_starting_or_unknown_as_paused() {
        for s in [
            "starting", "stopping", "stopped", "running", "break", "detached",
        ] {
            assert!(ExecutionStatus::parse(s).is_some());
        }
        assert_ne!(
            ExecutionStatus::parse("starting"),
            Some(ExecutionStatus::Break)
        );
        assert_eq!(ExecutionStatus::parse("paused"), None);
    }
    #[test]
    fn list_preserves_conditions_hit_operators_counts_and_non_line_kinds() {
        let Packet::Response(r)=parse_packet(r#"<response command="breakpoint_list" transaction_id="1"><breakpoint id="native-1" type="conditional" filename="file:///a.php" lineno="12" state="enabled" resolved="resolved" hit_value="3" hit_condition="%" hit_count="9"><expression>$n &gt; 2</expression></breakpoint><breakpoint id="other" type="watch" state="enabled"/></response>"#).unwrap() else{panic!()};
        let bp = &r.breakpoints[0];
        assert_eq!(bp.expression.as_deref(), Some("$n > 2"));
        assert_eq!(bp.hit_value, 3);
        assert_eq!(bp.hit_condition, "%");
        assert_eq!(bp.hit_count, 9);
        assert_eq!(r.breakpoints[1].kind, "watch");
    }
}
