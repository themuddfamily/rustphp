//! Read-only Zend stack values, decoded separately from eval's PHP serialize().
//! Protocol facts from Eclipse PDT 763c2a80879ad9fc1c3f712efbb6da2998224179:
//! GetCallStackResponse, GetStackVariableValueRequest/Response,
//! ContextManager and ExpressionsValueDeserializer. No frame eval is implied.
use super::{Reader, Writer};
use crate::php::dbgp::Property;
use std::sync::Arc;
const LIMIT: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug)]
pub(super) struct Value {
    kind: String,
    scalar: Option<String>,
    class: Option<String>,
    pub count: usize,
    /// None for a depth-truncated container, never a fabricated empty array.
    pub children: Option<Vec<(String, Arc<Value>)>>,
}
impl Value {
    pub fn property(&self, name: &str) -> Property {
        Property {
            name: name.into(),
            kind: self.kind.clone(),
            value: self.scalar.clone(),
            classname: self.class.clone(),
            has_children: self.count > 0,
            numchildren: self.count,
            ..Default::default()
        }
    }
    pub fn same_container(&self, other: &Self) -> bool {
        self.kind == other.kind && self.class == other.class
    }
}
#[derive(Clone, Debug)]
pub(super) struct Layer {
    pub caller_file: String,
    pub caller_line: i32,
    pub caller_function: String,
    // Retain the exact record, but top source locations come from READY.
    #[allow(dead_code)]
    pub called_file: String,
    #[allow(dead_code)]
    pub called_line: i32,
    pub called_function: String,
    pub values: Vec<(String, Arc<Value>)>,
}
fn bytes(reader: &mut Reader<'_>) -> anyhow::Result<Vec<u8>> {
    let length = usize::try_from(
        reader
            .int()
            .ok_or_else(|| anyhow::anyhow!("Missing Zend byte-string length"))?,
    )?;
    anyhow::ensure!(length <= LIMIT, "Zend captured byte-string exceeds 8 MiB");
    let value = reader
        .0
        .get(..length)
        .ok_or_else(|| anyhow::anyhow!("Incomplete Zend byte string"))?
        .to_vec();
    reader.0 = &reader.0[length..];
    Ok(value)
}
fn text(reader: &mut Reader<'_>) -> anyhow::Result<String> {
    Ok(String::from_utf8(bytes(reader)?)?)
}
fn integer(reader: &mut Reader<'_>) -> anyhow::Result<i32> {
    reader
        .int()
        .ok_or_else(|| anyhow::anyhow!("Incomplete Zend stack fields"))
}

/// Response 1034 is ID (removed by request()) then layer count; it has no
/// status prefix before that count. Each record starts with CALLER fields.
/// https://raw.githubusercontent.com/eclipse-pdt/pdt/763c2a80879ad9fc1c3f712efbb6da2998224179/plugins/org.eclipse.php.debug.core/src/org/eclipse/php/internal/debug/core/zend/debugger/messages/GetCallStackResponse.java
pub(super) fn stack(payload: &[u8]) -> anyhow::Result<Vec<Layer>> {
    anyhow::ensure!(payload.len() <= LIMIT, "Zend stack capture exceeds 8 MiB");
    let mut reader = Reader::new(payload);
    let count = usize::try_from(integer(&mut reader)?)?;
    anyhow::ensure!(count <= 4096, "Zend stack exceeds 4096 layers");
    let mut layers = Vec::with_capacity(count);
    let mut remaining = 100_000usize;
    for _ in 0..count {
        let caller_file = text(&mut reader)?;
        let caller_line = integer(&mut reader)?;
        let caller_function = text(&mut reader)?;
        let called_file = text(&mut reader)?;
        let called_line = integer(&mut reader)?;
        let called_function = text(&mut reader)?;
        let count = usize::try_from(integer(&mut reader)?)?;
        anyhow::ensure!(
            count <= 10_000 && count <= remaining,
            "Zend captured variable budget exceeded"
        );
        let mut values = Vec::with_capacity(count);
        for _ in 0..count {
            remaining -= 1;
            let name = text(&mut reader)?.trim().to_owned();
            anyhow::ensure!(
                !name.is_empty() && name.len() <= 64 * 1024,
                "Invalid captured Zend variable identity"
            );
            let raw = bytes(&mut reader)?;
            values.push((name, decode_with_budget(&raw, &mut remaining)?));
        }
        layers.push(Layer {
            caller_file,
            caller_line,
            caller_function,
            called_file,
            called_line,
            called_function,
            values,
        });
    }
    anyhow::ensure!(reader.0.is_empty(), "Unexpected trailing Zend stack fields");
    Ok(layers)
}

/// Type 35: layerDepth, captured root, requested expansion depth, raw path.
/// layerDepth comes from the ORIGINAL value-owning StackLayer, not DAP depth.
/// https://raw.githubusercontent.com/eclipse-pdt/pdt/763c2a80879ad9fc1c3f712efbb6da2998224179/plugins/org.eclipse.php.debug.core/src/org/eclipse/php/internal/debug/core/zend/debugger/messages/GetStackVariableValueRequest.java
pub(super) fn expansion(layer: usize, root: &str, path: &[String]) -> anyhow::Result<Writer> {
    anyhow::ensure!(
        layer < 4096
            && path.len() <= 32
            && root.len() <= 64 * 1024
            && path.iter().all(|part| part.len() <= 64 * 1024),
        "Zend captured value path exceeds limits"
    );
    let mut fields = Writer::default()
        .int(layer as i32)
        .string(root)
        .int(1)
        .int(path.len() as i32);
    for part in path {
        fields = fields.string(part);
    }
    Ok(fields)
}
/// Response 1035: status followed by a length-prefixed native value payload.
/// https://raw.githubusercontent.com/eclipse-pdt/pdt/763c2a80879ad9fc1c3f712efbb6da2998224179/plugins/org.eclipse.php.debug.core/src/org/eclipse/php/internal/debug/core/zend/debugger/messages/GetStackVariableValueResponse.java
pub(super) fn expanded(payload: &[u8]) -> anyhow::Result<Arc<Value>> {
    anyhow::ensure!(
        payload.len() <= LIMIT,
        "Zend captured value response exceeds 8 MiB"
    );
    let mut reader = Reader::new(payload);
    let status = integer(&mut reader)?;
    anyhow::ensure!(
        status == 0,
        "Zend rejected captured frame expansion (status {status})"
    );
    let raw = bytes(&mut reader)?;
    anyhow::ensure!(
        reader.0.is_empty(),
        "Unexpected trailing Zend value response fields"
    );
    decode(&raw)
}

/// PDT accepts truncated array/object containers (a:N; / O:class:N;),
/// primitive values and resource metadata in addition to full containers.
/// Preserve those counts and raw keys; never convert them into PHP expressions.
/// https://raw.githubusercontent.com/eclipse-pdt/pdt/763c2a80879ad9fc1c3f712efbb6da2998224179/plugins/org.eclipse.php.debug.core/src/org/eclipse/php/internal/debug/core/zend/debugger/ExpressionsValueDeserializer.java
pub(super) fn decode(raw: &[u8]) -> anyhow::Result<Arc<Value>> {
    decode_with_budget(raw, &mut 100_000)
}
fn decode_with_budget(raw: &[u8], budget: &mut usize) -> anyhow::Result<Arc<Value>> {
    anyhow::ensure!(raw.len() <= LIMIT, "Zend native value exceeds 8 MiB");
    let mut parser = Parser { raw, at: 0, budget };
    let value = parser.value(0)?;
    anyhow::ensure!(
        parser.at == raw.len(),
        "Unexpected trailing Zend native value bytes"
    );
    Ok(value)
}
struct Parser<'a, 'b> {
    raw: &'a [u8],
    at: usize,
    budget: &'b mut usize,
}
impl Parser<'_, '_> {
    fn byte(&mut self) -> anyhow::Result<u8> {
        let value = *self
            .raw
            .get(self.at)
            .ok_or_else(|| anyhow::anyhow!("Incomplete Zend native value"))?;
        self.at += 1;
        Ok(value)
    }
    fn expect(&mut self, expected: u8) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.byte()? == expected,
            "Invalid Zend native value delimiter"
        );
        Ok(())
    }
    fn token(&mut self, end: u8) -> anyhow::Result<String> {
        let start = self.at;
        let size = self
            .raw
            .get(start..)
            .and_then(|tail| tail.iter().position(|byte| *byte == end))
            .ok_or_else(|| anyhow::anyhow!("Unterminated Zend native scalar"))?;
        self.at += size + 1;
        Ok(std::str::from_utf8(&self.raw[start..start + size])?.to_owned())
    }
    fn number(&mut self, delimiter: u8) -> anyhow::Result<usize> {
        Ok(self.token(delimiter)?.parse()?)
    }
    fn string(&mut self) -> anyhow::Result<String> {
        let size = self.number(b':')?;
        self.expect(b'"')?;
        let end = self
            .at
            .checked_add(size)
            .ok_or_else(|| anyhow::anyhow!("Zend native string length overflow"))?;
        let value = std::str::from_utf8(
            self.raw
                .get(self.at..end)
                .ok_or_else(|| anyhow::anyhow!("Incomplete Zend native string"))?,
        )?
        .to_owned();
        self.at = end;
        self.expect(b'"')?;
        Ok(value)
    }
    fn value(&mut self, depth: usize) -> anyhow::Result<Arc<Value>> {
        anyhow::ensure!(
            depth < 64 && *self.budget > 0,
            "Zend native value nesting/node budget exceeded"
        );
        *self.budget -= 1;
        let tag = self.byte()?;
        let mut value = Value {
            kind: "null".into(),
            scalar: None,
            class: None,
            count: 0,
            children: None,
        };
        if tag == b'N' {
            if self.raw.get(self.at) == Some(&b';') {
                self.at += 1;
            }
            return Ok(Arc::new(value));
        }
        self.expect(b':')?;
        match tag {
            b'i' | b'd' | b'b' => {
                let scalar = self.token(b';')?;
                match tag {
                    b'i' => {
                        scalar.parse::<i64>()?;
                        value.kind = "int".into();
                    }
                    b'd' => {
                        if !matches!(scalar.as_str(), "INF" | "-INF" | "NAN") {
                            scalar.parse::<f64>()?;
                        }
                        value.kind = "float".into();
                    }
                    _ => {
                        anyhow::ensure!(
                            scalar == "0" || scalar == "1",
                            "Invalid Zend native boolean"
                        );
                        value.kind = "bool".into();
                    }
                }
                value.scalar = Some(scalar);
            }
            b's' => {
                value.kind = "string".into();
                value.scalar = Some(self.string()?);
                self.expect(b';')?;
            }
            b'r' => {
                let id = self.token(b':')?;
                id.parse::<i64>()?;
                self.number(b':')?;
                let kind = self.token(b';')?;
                value.kind = "resource".into();
                value.scalar = Some(format!("resource ({id}) of type {kind}"));
            }
            b'a' | b'O' => {
                value.kind = if tag == b'a' { "array" } else { "object" }.into();
                if tag == b'O' {
                    value.class = Some(self.string()?);
                    self.expect(b':')?;
                }
                let start = self.at;
                while self.raw.get(self.at).is_some_and(u8::is_ascii_digit) {
                    self.at += 1;
                }
                value.count = std::str::from_utf8(&self.raw[start..self.at])?.parse()?;
                anyhow::ensure!(
                    value.count <= 100_000,
                    "Zend native container count exceeds limits"
                );
                if self.byte()? == b';' {
                    if value.count == 0 {
                        value.children = Some(Vec::new());
                    }
                } else {
                    anyhow::ensure!(
                        self.raw.get(self.at - 1) == Some(&b':'),
                        "Invalid Zend container delimiter"
                    );
                    self.expect(b'{')?;
                    anyhow::ensure!(
                        value.count <= *self.budget,
                        "Zend native container exceeds remaining node budget"
                    );
                    let mut children = Vec::with_capacity(value.count.min(4096));
                    for _ in 0..value.count {
                        let tag = self.byte()?;
                        self.expect(b':')?;
                        let key = match tag {
                            b'i' => {
                                let key = self.token(b';')?;
                                key.parse::<i64>()?;
                                key
                            }
                            b's' => {
                                let key = self.string()?;
                                self.expect(b';')?;
                                key
                            }
                            _ => anyhow::bail!("Unsupported Zend native child-key type"),
                        };
                        children.push((key, self.value(depth + 1)?));
                    }
                    self.expect(b'}')?;
                    value.children = Some(children);
                }
            }
            _ => anyhow::bail!("Unsupported Zend native value tag {tag}"),
        }
        Ok(Arc::new(value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_depth_truncation_is_not_empty_and_objects_keep_raw_keys() {
        let value = decode(b"a:2:{i:7;a:3;s:1:\"o\";O:1:\"C\":1:{s:7:\"*::prop\";N;}}").unwrap();
        let children = value.children.as_ref().unwrap();
        assert_eq!(children[0].0, "7");
        assert_eq!(children[0].1.count, 3);
        assert!(children[0].1.children.is_none());
        assert_eq!(children[1].1.children.as_ref().unwrap()[0].0, "*::prop");
        assert_eq!(decode(b"O:1:\"C\":8;").unwrap().count, 8);
        assert_eq!(decode(b"a:0;").unwrap().children.as_ref().unwrap().len(), 0);
        assert_eq!(
            decode(b"r:4:2:stream;").unwrap().property("r").kind,
            "resource"
        );
    }
    #[test]
    fn native_codec_refuses_incomplete_lossy_or_trailing_values() {
        for raw in [
            b"a:1:{i:0;i:1;".as_slice(),
            b"s:1:\"\xff\";",
            b"a:100001;",
            b"i:1;junk",
            b"b:2;",
            b"O:1:\"C\":1:{s:1:\"p\";x:1;}",
        ] {
            assert!(decode(raw).is_err(), "{raw:?}");
        }
        assert!(expanded(&Writer::default().int(7).string("i:1;").0).is_err());
        assert!(expanded(&Writer::default().int(0).string("a:1;").int(0).0).is_err());
    }
    #[test]
    fn stack_response_has_no_status_and_expansion_preserves_raw_paths() {
        let raw = Writer::default()
            .int(1)
            .string("caller.php")
            .int(9)
            .string("caller")
            .string("called.php")
            .int(20)
            .string("called")
            .int(1)
            .string(" x ")
            .string("a:3;");
        let layers = stack(&raw.0).unwrap();
        assert_eq!(layers[0].caller_file, "caller.php");
        assert_eq!(layers[0].caller_line, 9);
        assert_eq!(layers[0].called_file, "called.php");
        assert_eq!(layers[0].called_line, 20);
        assert_eq!(layers[0].values[0].0, "x");
        let request = expansion(3, "x", &["a'b".into(), "*::prop".into()]).unwrap();
        assert_eq!(
            request.0,
            Writer::default()
                .int(3)
                .string("x")
                .int(1)
                .int(2)
                .string("a'b")
                .string("*::prop")
                .0
        );
        assert!(stack(&raw.int(0).0).is_err());
    }
}
