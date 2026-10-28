//! Bounded native reader for PHP-serialized XHProf callgraph maps. This is
//! deliberately not a general PHP unserializer: no objects, references,
//! callbacks, nested values or PHP execution are accepted.

use anyhow::{bail, ensure, Context, Result};
use serde_json::{Map, Number, Value};

use crate::profile::ProfileReport;

use super::xhprof;

pub const MAX_SERIALIZED_BYTES: u64 = xhprof::MAX_JSON_BYTES;
const MAX_DEPTH: usize = 3;
const MAX_METRICS: usize = 16;
const MAX_METRIC_NAME_BYTES: usize = 32;

struct Reader<'a> {
    bytes: &'a [u8],
    offset: usize,
    records: usize,
}

impl Reader<'_> {
    fn take(&mut self, expected: u8) -> Result<()> {
        ensure!(
            self.bytes.get(self.offset) == Some(&expected),
            "Invalid PHP serialization at byte {}",
            self.offset
        );
        self.offset += 1;
        Ok(())
    }

    fn decimal(&mut self, delimiter: u8) -> Result<usize> {
        let start = self.offset;
        while self.bytes.get(self.offset).is_some_and(u8::is_ascii_digit) {
            self.offset += 1;
        }
        ensure!(
            self.offset > start,
            "Expected decimal length at byte {start}"
        );
        let value = std::str::from_utf8(&self.bytes[start..self.offset])?
            .parse::<usize>()
            .context("PHP serialized length is too large")?;
        self.take(delimiter)?;
        Ok(value)
    }

    fn array(&mut self, depth: usize, maximum: usize) -> Result<usize> {
        ensure!(depth <= MAX_DEPTH, "PHP serialized callgraph is too deep");
        self.take(b'a')?;
        self.take(b':')?;
        let count = self.decimal(b':')?;
        ensure!(
            count <= maximum,
            "PHP serialized callgraph has too many entries"
        );
        self.take(b'{')?;
        Ok(count)
    }

    fn string(&mut self, maximum: usize) -> Result<String> {
        self.take(b's')?;
        self.take(b':')?;
        let length = self.decimal(b':')?;
        ensure!(length <= maximum, "PHP serialized string is too long");
        self.take(b'"')?;
        let end = self.offset + length;
        let string = std::str::from_utf8(
            self.bytes
                .get(self.offset..end)
                .context("PHP serialized string length exceeds input")?,
        )
        .context("PHP serialized function name is not UTF-8")?
        .to_string();
        self.offset = end;
        self.take(b'"')?;
        self.take(b';')?;
        Ok(string)
    }

    fn number(&mut self) -> Result<Value> {
        let kind = *self
            .bytes
            .get(self.offset)
            .context("PHP serialized metric is missing")?;
        ensure!(
            matches!(kind, b'i' | b'd'),
            "XHProf metrics must be numbers"
        );
        self.offset += 1;
        self.take(b':')?;
        let start = self.offset;
        while self
            .bytes
            .get(self.offset)
            .is_some_and(|byte| *byte != b';')
        {
            self.offset += 1;
        }
        ensure!(
            self.offset - start <= 32,
            "PHP serialized metric is too long"
        );
        let number = std::str::from_utf8(&self.bytes[start..self.offset])?;
        self.take(b';')?;
        if kind == b'i' {
            return Ok(Value::Number(
                number
                    .parse::<i64>()
                    .context("Invalid PHP serialized integer")?
                    .into(),
            ));
        }
        let float = number
            .parse::<f64>()
            .context("Invalid PHP serialized float")?;
        let finite = Number::from_f64(float).context("XHProf metric must be finite")?;
        Ok(Value::Number(finite))
    }

    fn metrics(&mut self, depth: usize) -> Result<Value> {
        let count = self.array(depth, MAX_METRICS)?;
        let mut metrics = Map::new();
        for _ in 0..count {
            let name = self.string(MAX_METRIC_NAME_BYTES)?;
            let value = self.number()?;
            ensure!(
                metrics.insert(name, value).is_none(),
                "Duplicate XHProf metric"
            );
        }
        self.take(b'}')?;
        Ok(Value::Object(metrics))
    }

    fn callgraph(&mut self, depth: usize, count: usize) -> Result<Value> {
        let mut records = Map::new();
        for _ in 0..count {
            self.records += 1;
            ensure!(
                self.records <= xhprof::MAX_RECORDS,
                "PHP serialized callgraph has too many records"
            );
            let name = self.string(xhprof::MAX_SYMBOL_BYTES)?;
            let metrics = self.metrics(depth + 1)?;
            ensure!(
                records.insert(name, metrics).is_none(),
                "Duplicate XHProf edge"
            );
        }
        self.take(b'}')?;
        Ok(Value::Object(records))
    }
}

/// Parse an XHProf metric map, optionally inside a single `xhprof` wrapper.
pub fn parse(bytes: &[u8]) -> Result<ProfileReport> {
    ensure!(
        bytes.len() as u64 <= MAX_SERIALIZED_BYTES,
        "PHP serialized XHProf snapshot exceeds the import limit"
    );
    let mut reader = Reader {
        bytes,
        offset: 0,
        records: 0,
    };
    let count = reader.array(1, xhprof::MAX_RECORDS)?;
    ensure!(count > 0, "XHProf snapshot has no records");
    let first = reader.string(xhprof::MAX_SYMBOL_BYTES)?;
    let value = if first == "xhprof" && count == 1 {
        let inner_count = reader.array(2, xhprof::MAX_RECORDS)?;
        let records = reader.callgraph(2, inner_count)?;
        reader.take(b'}')?;
        records
    } else {
        reader.records = 1;
        let mut records = Map::new();
        records.insert(first, reader.metrics(2)?);
        for _ in 1..count {
            reader.records += 1;
            ensure!(
                reader.records <= xhprof::MAX_RECORDS,
                "Too many XHProf records"
            );
            let name = reader.string(xhprof::MAX_SYMBOL_BYTES)?;
            let metrics = reader.metrics(2)?;
            ensure!(
                records.insert(name, metrics).is_none(),
                "Duplicate XHProf edge"
            );
        }
        reader.take(b'}')?;
        Value::Object(records)
    };
    ensure!(
        reader.bytes[reader.offset..]
            .iter()
            .all(u8::is_ascii_whitespace),
        "Trailing content after PHP serialized XHProf snapshot"
    );
    if reader.records == 0 {
        bail!("XHProf snapshot has no records");
    }
    xhprof::parse(&value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_utf8_and_delimiters_using_byte_lengths() {
        let report = parse(include_bytes!(
            "../../tests/fixtures/php-xhprof-serialized.txt"
        ))
        .unwrap();
        assert_eq!(report.engine, "xhprof");
        assert_eq!(report.elapsed, 0.01);
        let run = report
            .functions
            .iter()
            .find(|f| f.name == "App\\Café::go")
            .unwrap();
        assert_eq!(run.ncalls, 2);
        assert_eq!(run.total_memory_bytes, Some(120));
        assert_eq!(run.peak_memory_bytes, Some(4096));
        assert!(report.functions.iter().any(|f| f.name == "say(\"};\")"));
    }

    #[test]
    fn rejects_wrong_lengths_trailing_bytes_objects_and_deep_values() {
        let raw = include_bytes!("../../tests/fixtures/php-xhprof-serialized.txt");
        let mut bad_length = raw.to_vec();
        let text = String::from_utf8(bad_length.clone()).unwrap();
        bad_length = text
            .replacen("s:22:\"main()==>App", "s:21:\"main()==>App", 1)
            .into_bytes();
        for bad in [
            bad_length,
            [raw.as_slice(), b"a"].concat(),
            b"a:1:{s:6:\"main()\";a:2:{s:2:\"ct\";i:1;s:2:\"wt\";O:1:\"X\":0:{}}}".to_vec(),
            b"a:1:{s:6:\"main()\";a:2:{s:2:\"ct\";i:1;s:2:\"wt\";a:1:{i:0;i:1;}}}".to_vec(),
            b"a:1:{s:6:\"main()\";a:2:{s:2:\"ct\";i:1;s:2:\"wt\";d:INF;}}".to_vec(),
            b"a:1:{s:6:\"main()\";a:2:{s:2:\"ct\";i:1;s:2:\"wt\";i:1;}}\x00".to_vec(),
        ] {
            assert!(parse(&bad).is_err(), "accepted {} bytes", bad.len());
        }
        assert!(parse(&vec![b'x'; MAX_SERIALIZED_BYTES as usize + 1]).is_err());
    }

    #[test]
    fn wrapper_and_empty_or_duplicate_records_are_bounded() {
        let wrapped =
            b"a:1:{s:6:\"xhprof\";a:1:{s:6:\"main()\";a:2:{s:2:\"ct\";i:1;s:2:\"wt\";i:20;}}}";
        assert_eq!(parse(wrapped).unwrap().elapsed, 0.00002);
        for bad in [
            &b"a:0:{}"[..],
            &b"a:100001:{}"[..],
            &b"a:2:{s:6:\"main()\";a:2:{s:2:\"ct\";i:1;s:2:\"wt\";i:1;}s:6:\"main()\";a:2:{s:2:\"ct\";i:1;s:2:\"wt\";i:1;}}"[..],
            &b"a:1:{s:6:\"main()\";a:2:{s:2:\"ct\";i:1;s:2:\"ct\";i:2;}}"[..],
        ] {
            assert!(parse(bad).is_err());
        }
    }
}
