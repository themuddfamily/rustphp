//! Captured placeholder ranges for an explicitly submitted SQL query.
use super::{validate_literal, Dialect};
use anyhow::{bail, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

#[derive(Clone, Debug)]
pub struct QueryParameters {
    sql: String,
    occurrences: Vec<(Range<usize>, String)>,
    pub names: Vec<String>,
    /// A PostgreSQL question-mark operator can also be a PDO placeholder.
    /// Its interpretation must be selected explicitly for this query.
    pub question_marks: bool,
    pub question_positions: Vec<usize>,
}
impl QueryParameters {
    pub fn parse(sql: &str, dialect: Dialect, questions: bool) -> Result<Self> {
        Self::scan(sql, dialect, questions, None)
    }
    /// Bind only the selected question marks (byte positions in the captured SQL).
    /// Others keep their operator meaning.
    pub fn parse_selected(
        sql: &str,
        dialect: Dialect,
        positions: &BTreeSet<usize>,
    ) -> Result<Self> {
        Self::scan(sql, dialect, false, Some(positions))
    }
    fn scan(
        sql: &str,
        dialect: Dialect,
        questions: bool,
        selected: Option<&BTreeSet<usize>>,
    ) -> Result<Self> {
        if sql.len() > 2 * 1024 * 1024 {
            bail!("SQL exceeds the parameter capture limit");
        }
        let mut out = Self {
            sql: sql.into(),
            occurrences: vec![],
            names: vec![],
            question_marks: false,
            question_positions: vec![],
        };
        let b = sql.as_bytes();
        let mut i = 0;
        let mut position = 0usize;
        let mut sqlite_slots = BTreeMap::<usize, String>::new();
        while i < b.len() {
            if (b[i..].starts_with(b"--")
                && (dialect != Dialect::Mysql
                    || b.get(i + 2)
                        .is_none_or(|c| c.is_ascii_whitespace() || c.is_ascii_control())))
                || (dialect == Dialect::Mysql && b[i] == b'#')
            {
                i = sql[i..].find('\n').map_or(b.len(), |n| i + n + 1);
                continue;
            }
            if b[i..].starts_with(b"/*") {
                let mut depth = 1;
                i += 2;
                while i < b.len() && depth > 0 {
                    if b[i..].starts_with(b"*/") {
                        depth -= 1;
                        i += 2;
                    } else if b[i..].starts_with(b"/*")
                        && matches!(
                            dialect,
                            Dialect::Postgres | Dialect::SqlServer | Dialect::DuckDb
                        )
                    {
                        depth += 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                if depth > 0 {
                    bail!("Unclosed SQL comment");
                }
                continue;
            }
            // PostgreSQL dollar strings; $1 is a native positional parameter,
            // not a dollar quote and not an anonymous PDO placeholder.
            if b[i] == b'$'
                && matches!(
                    dialect,
                    Dialect::Postgres | Dialect::Redshift | Dialect::DuckDb
                )
            {
                let start = i;
                let mut end = i + 1;
                while end < b.len() && (b[end].is_ascii_alphanumeric() || b[end] == b'_') {
                    end += 1;
                }
                if b.get(end) == Some(&b'$') && (end == i + 1 || !b[i + 1].is_ascii_digit()) {
                    let tag = &sql[start..=end];
                    i = sql[end + 1..]
                        .find(tag)
                        .map(|n| end + 1 + n + tag.len())
                        .ok_or_else(|| anyhow::anyhow!("Unclosed SQL dollar string"))?;
                    continue;
                }
            }
            // Oracle alternative quoting: q'[text]', q'!text!', etc.
            if matches!(dialect, Dialect::Oracle)
                && matches!(b[i], b'q' | b'Q')
                && b.get(i + 1) == Some(&b'\'')
            {
                let open = *b
                    .get(i + 2)
                    .ok_or_else(|| anyhow::anyhow!("Unclosed SQL alternative string"))?;
                let close = match open {
                    b'[' => b']',
                    b'(' => b')',
                    b'{' => b'}',
                    b'<' => b'>',
                    other => other,
                };
                i += 3;
                while i + 1 < b.len() && !(b[i] == close && b[i + 1] == b'\'') {
                    i += 1;
                }
                if i + 1 >= b.len() {
                    bail!("Unclosed SQL alternative string");
                }
                i += 2;
                continue;
            }
            if matches!(b[i], b'\'' | b'"' | b'`')
                || (b[i] == b'[' && matches!(dialect, Dialect::Sqlite | Dialect::SqlServer))
            {
                let quote = if b[i] == b'[' { b']' } else { b[i] };
                let escape = dialect == Dialect::Mysql
                    || (dialect == Dialect::Postgres
                        && quote == b'\''
                        && i > 0
                        && matches!(b[i - 1], b'E' | b'e')
                        && (i < 2 || !b[i - 2].is_ascii_alphanumeric()));
                i += 1;
                let mut closed = false;
                while i < b.len() {
                    if escape && b[i] == b'\\' {
                        i = (i + 2).min(b.len());
                    } else if b[i] == quote {
                        i += 1;
                        if b.get(i) == Some(&quote) {
                            i += 1;
                        } else {
                            closed = true;
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
                if !closed {
                    bail!("Unclosed SQL string or identifier");
                }
                continue;
            }
            let start = i;
            let name = if b[i] == b':'
                && b.get(i.wrapping_sub(1)) != Some(&b':')
                && b.get(i + 1) != Some(&b':')
                && b.get(i + 1)
                    .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
            {
                i += 2;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
                Some(sql[start..i].to_string())
            } else if b[i] == b'?'
                && !(matches!(dialect, Dialect::Postgres | Dialect::Redshift)
                    && (matches!(b.get(i + 1), Some(b'|' | b'&'))
                        || b.get(i.wrapping_sub(1)) == Some(&b'@')))
            {
                out.question_marks = true;
                out.question_positions.push(start);
                i += 1;
                if questions || selected.is_some_and(|positions| positions.contains(&start)) {
                    if dialect == Dialect::Sqlite {
                        while i < b.len() && b[i].is_ascii_digit() {
                            i += 1;
                        }
                    }
                    let index = if i > start + 1 {
                        sql[start + 1..i]
                            .parse::<usize>()
                            .ok()
                            .filter(|n| *n > 0 && *n <= 32766)
                            .ok_or_else(|| {
                                anyhow::anyhow!("Invalid SQL positional parameter number")
                            })?
                    } else {
                        position + 1
                    };
                    position = position.max(index);
                    let name = sqlite_slots
                        .get(&index)
                        .cloned()
                        .unwrap_or_else(|| format!("?{index}"));
                    if dialect == Dialect::Sqlite {
                        sqlite_slots.entry(index).or_insert_with(|| name.clone());
                    }
                    Some(name)
                } else {
                    None
                }
            } else {
                i += 1;
                None
            };
            if let Some(name) = name {
                if dialect == Dialect::Sqlite && name.starts_with(':') && !out.names.contains(&name)
                {
                    position += 1;
                    sqlite_slots.insert(position, name.clone());
                }
                if !out.names.contains(&name) {
                    out.names.push(name.clone());
                }
                if out.occurrences.len() >= 4096 {
                    bail!("Too many SQL parameters");
                }
                out.occurrences.push((start..i, name));
            }
        }
        Ok(out)
    }
    pub fn bind(&self, values: &BTreeMap<String, String>) -> Result<String> {
        let mut sql = String::with_capacity(self.sql.len());
        let mut previous = 0;
        for (range, name) in &self.occurrences {
            let value = values
                .get(name)
                .ok_or_else(|| anyhow::anyhow!("Missing parameter {name}"))?;
            validate_literal(value)?;
            sql.push_str(&self.sql[previous..range.start]);
            sql.push_str(value.trim());
            previous = range.end;
            if sql.len() > 4 * 1024 * 1024 {
                bail!("Bound SQL exceeds the query limit");
            }
        }
        sql.push_str(&self.sql[previous..]);
        if sql.len() > 4 * 1024 * 1024 {
            bail!("Bound SQL exceeds the query limit");
        }
        Ok(sql)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn binds_repeated_names_and_ordered_positions_without_touching_sql_literals() {
        let p=QueryParameters::parse("SELECT ':x ?', \"quoted:x\", id FROM t WHERE x=:x OR y=:x AND z=? AND w=? -- :skip ?\n/* :skip */",Dialect::Sqlite,true).unwrap();
        assert_eq!(p.names, [":x", "?2", "?3"]);
        let values = BTreeMap::from([
            (":x".into(), "'O''Brien'".into()),
            ("?2".into(), "42".into()),
            ("?3".into(), "NULL".into()),
        ]);
        let bound = p.bind(&values).unwrap();
        assert!(bound.contains("x='O''Brien' OR y='O''Brien' AND z=42 AND w=NULL"));
        assert!(bound.contains("':x ?'"));
        assert!(bound.contains("-- :skip ?"));
    }
    #[test]
    fn postgres_operators_and_dollar_strings_have_explicit_query_interpretation() {
        let sql="SELECT $$:hidden ?$$, E'escaped\\\' :hidden', data ? :key, data ?| array['x'], :key::text";
        let p = QueryParameters::parse(sql, Dialect::Postgres, false).unwrap();
        assert_eq!(p.names, [":key"]);
        assert!(p.question_marks);
        let p = QueryParameters::parse(sql, Dialect::Postgres, true).unwrap();
        assert_eq!(p.names, ["?1", ":key"]);
    }
    #[test]
    fn one_query_can_mix_json_operators_and_pdo_placeholders() {
        let sql = "SELECT data ? :key FROM t WHERE id=?";
        let positions = BTreeSet::from([sql.rfind('?').unwrap()]);
        let p = QueryParameters::parse_selected(sql, Dialect::Postgres, &positions).unwrap();
        let values = BTreeMap::from([(":key".into(), "'field'".into()), ("?1".into(), "7".into())]);
        assert_eq!(
            p.bind(&values).unwrap(),
            "SELECT data ? 'field' FROM t WHERE id=7"
        );
        let p = QueryParameters::parse("SELECT :name, ?1, ?", Dialect::Sqlite, true).unwrap();
        assert_eq!(p.names, [":name", "?2"]);
        assert_eq!(
            p.bind(&BTreeMap::from([
                (":name".into(), "8".into()),
                ("?2".into(), "9".into())
            ]))
            .unwrap(),
            "SELECT 8, 8, 9"
        );
    }
    #[test]
    fn dialect_quotes_comments_and_indexed_positions_are_preserved() {
        let p = QueryParameters::parse(
            "SELECT q'[?:x]', q'!:hidden!' FROM t WHERE x=:real",
            Dialect::Oracle,
            true,
        )
        .unwrap();
        assert_eq!(p.names, [":real"]);
        let p = QueryParameters::parse(
            "SELECT `:a`, ':b\\\'?', ? -- ?\n # ?\n, :c",
            Dialect::Mysql,
            true,
        )
        .unwrap();
        assert_eq!(p.names, ["?1", ":c"]);
        let p =
            QueryParameters::parse("SELECT ?3, ?, ?3, [?:skip]", Dialect::Sqlite, true).unwrap();
        assert_eq!(p.names, ["?3", "?4"]);
    }
    #[test]
    fn missing_invalid_and_unclosed_inputs_cannot_produce_a_query() {
        let p = QueryParameters::parse("SELECT :v", Dialect::Sqlite, true).unwrap();
        assert!(p.bind(&BTreeMap::new()).is_err());
        for value in ["1; DROP TABLE t", "'unterminated", "'a\\b'", "NaN"] {
            assert!(p
                .bind(&BTreeMap::from([(":v".into(), value.into())]))
                .is_err());
        }
        for sql in ["SELECT ':v", "SELECT /* :v", "SELECT ?0"] {
            assert!(QueryParameters::parse(sql, Dialect::Sqlite, true).is_err());
        }
    }
}
