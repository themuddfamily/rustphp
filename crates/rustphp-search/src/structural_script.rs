//! Bounded, non-executable predicates shared by PHP and Python structural search.
#[derive(Clone, Debug)]
pub(crate) struct Script(Vec<Vec<Predicate>>);
#[derive(Clone, Debug)]
enum Predicate {
    Text(String, String),
    Count(String, usize),
}

impl Script {
    /// Script is an OR of AND clauses. No Python evaluation, filesystem, imports or callbacks.
    pub(crate) fn compile(source: &str) -> Result<Self, String> {
        if source.len() > 4096 {
            return Err("Script filter exceeds 4096 bytes".into());
        }
        let ors = split(source, "||")?;
        let mut groups = Vec::new();
        let mut budget = 32usize;
        for group in ors {
            let mut predicates = Vec::new();
            for term in split(group, "&&")? {
                budget = budget
                    .checked_sub(1)
                    .ok_or("Script filter exceeds 32 predicates")?;
                let term = term.trim();
                if let Some(rest) = term.strip_prefix("text.") {
                    let (method, argument) = rest
                        .split_once('(')
                        .ok_or("Expected text.contains(\"value\")")?;
                    if !matches!(method, "contains" | "starts_with" | "ends_with") {
                        return Err("Unknown text method".into());
                    }
                    let argument = argument
                        .strip_suffix(')')
                        .ok_or("Missing closing parenthesis")?;
                    let value: String = serde_json::from_str(argument.trim())
                        .map_err(|e| format!("Script string: {e}"))?;
                    predicates.push(Predicate::Text(method.into(), value));
                } else {
                    let (field, rest) = if let Some(rest) = term.strip_prefix("count") {
                        ("count", rest)
                    } else if let Some(rest) = term.strip_prefix("text") {
                        ("text", rest)
                    } else {
                        return Err("Script operands are text or count".into());
                    };
                    let rest = rest.trim();
                    let op = ["==", "!=", ">=", "<=", ">", "<"]
                        .into_iter()
                        .find(|op| rest.starts_with(op))
                        .ok_or("Expected comparison operator")?;
                    let argument = rest[op.len()..].trim();
                    if field == "count" {
                        predicates.push(Predicate::Count(
                            op.into(),
                            argument
                                .parse()
                                .map_err(|_| "Count must be a nonnegative integer")?,
                        ));
                    } else {
                        if !matches!(op, "==" | "!=") {
                            return Err("Text supports == or !=".into());
                        }
                        predicates.push(Predicate::Text(
                            op.into(),
                            serde_json::from_str(argument)
                                .map_err(|e| format!("Script string: {e}"))?,
                        ));
                    }
                }
            }
            groups.push(predicates);
        }
        Ok(Self(groups))
    }
    pub(crate) fn evaluate(&self, text: &str, count: usize) -> bool {
        self.0.iter().any(|group| {
            group.iter().all(|p| match p {
                Predicate::Text(op, value) => match op.as_str() {
                    "contains" => text.contains(value),
                    "starts_with" => text.starts_with(value),
                    "ends_with" => text.ends_with(value),
                    "==" => text == value,
                    "!=" => text != value,
                    _ => false,
                },
                Predicate::Count(op, value) => match op.as_str() {
                    "==" => count == *value,
                    "!=" => count != *value,
                    ">=" => count >= *value,
                    "<=" => count <= *value,
                    ">" => count > *value,
                    "<" => count < *value,
                    _ => false,
                },
            })
        })
    }
}

fn split<'a>(source: &'a str, delimiter: &str) -> Result<Vec<&'a str>, String> {
    let mut quoted = false;
    let mut escaped = false;
    let mut start = 0;
    let mut out = Vec::new();
    for (index, ch) in source.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if quoted && ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '"' {
            quoted = !quoted;
        }
        if !quoted && source[index..].starts_with(delimiter) {
            out.push(source[start..index].trim());
            start = index + delimiter.len();
        }
    }
    if quoted {
        return Err("Unterminated script string".into());
    }
    out.push(source[start..].trim());
    if out.iter().any(|s| s.is_empty()) {
        return Err("Empty script predicate".into());
    }
    Ok(out)
}
