//! Exact bounded property_value reads, without executing or inventing expressions.
//! DBGp §7.13 and Xdebug handler_dbgp.c DBGP_FUNC(property_value): -d selects
//! stack depth, -c context, -n engine fullname, -m overrides max_data for this read.
//! https://xdebug.org/docs/dbgp#property-get-property-set-property-value
use super::*;
const MAX_VALUE: usize = 8 * 1024 * 1024;
impl DbgpBackend {
    pub(super) fn retrieve_full_value(
        &mut self,
        container: Option<i64>,
        name: &str,
        frame: Option<i64>,
    ) -> anyhow::Result<Value> {
        let requested_depth = self.query_depth(frame)?;
        let (depth, context, fullname) = if let Some(id) = container {
            anyhow::ensure!(self.handles.contains_key(&id), "Stale scalar container");
            let (depth,context,fullname,size)=self.scalar_children.get(&(id,name.to_owned())).cloned().ok_or_else(||anyhow::anyhow!("Scalar child has no captured engine identity; inline results cannot be retrieved"))?;
            self.scalar_sizes.insert((depth, fullname.clone()), size);
            (depth, context, fullname)
        } else {
            let key = (requested_depth, name.to_owned());
            let context = *self.property_contexts.get(&key).ok_or_else(|| {
                anyhow::anyhow!("Scalar has no captured engine identity in the selected frame")
            })?;
            (requested_depth, context, name.to_owned())
        };
        anyhow::ensure!(
            depth == requested_depth,
            "Scalar belongs to a different selected frame"
        );
        self.validate_depth(depth)?;
        let size = *self
            .scalar_sizes
            .get(&(depth, fullname.clone()))
            .ok_or_else(|| anyhow::anyhow!("Scalar byte length is unavailable"))?;
        anyhow::ensure!(size <= MAX_VALUE, "Full scalar exceeds the 8 MiB limit");
        let response = self.call(
            Command::new("property_value")
                .arg('d', depth.to_string())
                .arg('c', context.to_string())
                .arg('n', fullname)
                .arg('m', MAX_VALUE.to_string()),
        )?;
        let actual = response
            .attr("size")
            .and_then(|v| v.parse::<usize>().ok())
            .ok_or_else(|| anyhow::anyhow!("Scalar response has no byte length"))?;
        let bytes = response
            .value_bytes
            .ok_or_else(|| anyhow::anyhow!("Scalar response has no exact value"))?;
        encode_value(bytes, actual)
    }
}
fn encode_value(bytes: Vec<u8>, actual: usize) -> anyhow::Result<Value> {
    anyhow::ensure!(
        actual <= MAX_VALUE && bytes.len() == actual,
        "Scalar response is truncated or exceeds the 8 MiB limit"
    );
    // Clipboard text cannot faithfully represent arbitrary PHP byte strings or NUL.
    match String::from_utf8(bytes) {
        Ok(text) if !text.contains('\0') => {
            Ok(json!({"encoding":"utf-8","value":text,"byteLength":actual}))
        }
        result => {
            let bytes = match result {
                Ok(s) => s.into_bytes(),
                Err(e) => e.into_bytes(),
            };
            Ok(
                json!({"encoding":"base64","value":super::super::dbgp::base64_encode(&bytes),"byteLength":actual}),
            )
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_text_is_not_display_quoted_or_escaped() {
        let v = encode_value("é\n\"\\".as_bytes().to_vec(), 5).unwrap();
        assert_eq!(v["value"], "é\n\"\\");
        assert_eq!(v["encoding"], "utf-8");
    }
    #[test]
    fn binary_and_nul_are_explicitly_base64() {
        for bytes in [vec![255, 0], vec![b'a', 0]] {
            let v = encode_value(bytes.clone(), 2).unwrap();
            assert_eq!(v["encoding"], "base64");
            assert_eq!(
                super::super::super::dbgp::base64_decode(v["value"].as_str().unwrap()).unwrap(),
                bytes
            );
        }
    }
    #[test]
    fn incomplete_or_over_budget_is_never_called_full() {
        assert!(encode_value(vec![1], 2).is_err());
        assert!(encode_value(vec![], MAX_VALUE + 1).is_err());
    }
}
