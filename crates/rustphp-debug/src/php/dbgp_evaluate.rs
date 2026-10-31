//! Xdebug selected-frame reads. The DBGp draft permits eval -d, but Xdebug's
//! handler_dbgp.c DBGP_FUNC(eval) reads only -p/data before xdebug_do_eval;
//! property_get/property_set explicitly select the requested stack depth.
//! https://xdebug.org/docs/dbgp#eval
//! https://github.com/xdebug/xdebug/blob/master/src/debugger/handler_dbgp.c
//! Never infer support for outer-frame code execution from the generic draft.
use super::*;
#[cfg(test)]
#[path = "dbgp_evaluate_tests.rs"]
mod tests;
const MAX_EXPRESSION: usize = 64 * 1024;
/// A deliberately bounded, non-executing property path. Engine-supplied
/// fullnames have separate provenance and are passed back verbatim (DBGp7.11).
pub(super) fn property_path(expression: &str) -> Option<String> {
    fn ident(bytes: &[u8], at: &mut usize) -> bool {
        let start = *at;
        while *at < bytes.len()
            && (bytes[*at].is_ascii_alphanumeric() || bytes[*at] == b'_' || bytes[*at] >= 128)
        {
            if *at == start && bytes[*at].is_ascii_digit() {
                return false;
            }
            *at += 1
        }
        *at > start
    }
    fn whitespace(bytes: &[u8], at: &mut usize) {
        while bytes.get(*at).is_some_and(u8::is_ascii_whitespace) {
            *at += 1
        }
    }
    let expression = expression.trim();
    if expression.len() > MAX_EXPRESSION {
        return None;
    }
    let bytes = expression.as_bytes();
    if bytes.first() != Some(&b'$') {
        return None;
    }
    let mut at = 1;
    if !ident(bytes, &mut at) {
        return None;
    }
    let mut out = expression[..at].to_owned();
    loop {
        whitespace(bytes, &mut at);
        if at == bytes.len() {
            return Some(out);
        }
        if bytes.get(at..at + 2) == Some(b"->") {
            out.push_str("->");
            at += 2;
            whitespace(bytes, &mut at);
            let start = at;
            if !ident(bytes, &mut at) {
                return None;
            }
            out.push_str(&expression[start..at]);
            continue;
        }
        if bytes.get(at) != Some(&b'[') {
            return None;
        }
        out.push('[');
        at += 1;
        whitespace(bytes, &mut at);
        let start = at;
        if let Some(q) = bytes.get(at).copied().filter(|q| matches!(q, b'\'' | b'"')) {
            at += 1;
            let mut closed = false;
            while at < bytes.len() {
                let c = bytes[at];
                at += 1;
                if c == q {
                    closed = true;
                    break;
                }
                if c == b'\0' || c == b'\n' || c == b'\r' || q == b'"' && c == b'$' {
                    return None;
                }
                if c == b'\\' {
                    let escaped = *bytes.get(at)?;
                    if escaped != q && escaped != b'\\' {
                        return None;
                    }
                    at += 1
                }
            }
            if !closed {
                return None;
            }
        } else {
            if bytes.get(at) == Some(&b'-') {
                at += 1
            }
            let digits = at;
            while bytes.get(at).is_some_and(u8::is_ascii_digit) {
                at += 1
            }
            if digits == at || at - digits > 1 && bytes[digits] == b'0' {
                return None;
            }
        }
        out.push_str(&expression[start..at]);
        whitespace(bytes, &mut at);
        if bytes.get(at) != Some(&b']') {
            return None;
        }
        at += 1;
        out.push(']');
    }
}
fn inline(mut property: Property) -> Property {
    property.fullname.clear();
    property.children = property.children.into_iter().map(inline).collect();
    property
}
impl DbgpBackend {
    pub(super) fn query_depth(&self, frame: Option<i64>) -> anyhow::Result<u32> {
        anyhow::ensure!(
            !self.ended && !self.connection.is_closed(),
            "the PHP script has finished"
        );
        anyhow::ensure!(
            self.running.is_none(),
            "PHP frame values are unavailable while the script is running"
        );
        match frame {
            None => Ok(0),
            Some(id) => id
                .checked_sub(1)
                .filter(|n| *n >= 0)
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| anyhow::anyhow!("Invalid requested PHP stack frame")),
        }
    }
    pub(super) fn validate_depth(&mut self, depth: u32) -> anyhow::Result<()> {
        if depth == 0 {
            return Ok(());
        }
        let response = self.call(Command::new("stack_get").arg('d', depth.to_string()))?;
        anyhow::ensure!(
            response.stack.iter().any(|f| f.level == depth),
            "Selected PHP stack frame at depth {depth} is unavailable or stale"
        );
        Ok(())
    }
    pub(super) fn evaluate_in_frame(
        &mut self,
        expression: &str,
        frame: Option<i64>,
        context: &str,
    ) -> anyhow::Result<VariableInfo> {
        let depth = self.query_depth(frame)?;
        self.validate_depth(depth)?;
        let expression = expression.trim();
        anyhow::ensure!(
            !expression.is_empty() && expression.len() <= MAX_EXPRESSION,
            "PHP evaluation expression is empty or exceeds 64 KiB"
        );
        let known = self
            .property_contexts
            .get(&(depth, expression.to_string()))
            .copied();
        let path = known
            .map(|_| expression.to_owned())
            .or_else(|| property_path(expression));
        if let Some(path) = path {
            let context_id = known.unwrap_or(0);
            let response = self.call(
                Command::new("property_get")
                    .arg('d', depth.to_string())
                    .arg('c', context_id.to_string())
                    .arg('n', path),
            );
            match response {
                Ok(response) => {
                    if let Some(mut property) = response.properties.into_iter().next() {
                        property.name = expression.to_owned();
                        return Ok(self.variable(property, depth, context_id));
                    }
                    if depth > 0 || context == "hover" {
                        anyhow::bail!("No property value in selected PHP frame at depth {depth}")
                    }
                }
                Err(error) => {
                    if depth > 0 || context == "hover" {
                        return Err(error.context(format!(
                            "Cannot read property in selected PHP frame at depth {depth}"
                        )));
                    }
                }
            }
        }
        anyhow::ensure!(depth==0,"Xdebug cannot evaluate arbitrary PHP code in a noncurrent stack frame; select the current frame or inspect a variable/property path");
        let response = self.call(Command::new("eval").data(expression))?;
        let mut property = inline(
            response
                .properties
                .into_iter()
                .next()
                .ok_or_else(|| anyhow::anyhow!("no result"))?,
        );
        property.name = expression.to_owned();
        let mut result = self.variable(property, 0, 0);
        result.evaluate_name = Some(expression.to_owned());
        Ok(result)
    }
    pub(super) fn inline_children(&mut self, children: Vec<Property>) -> Vec<VariableInfo> {
        children
            .into_iter()
            .map(|p| self.variable(inline(p), 0, 0))
            .collect()
    }
}
