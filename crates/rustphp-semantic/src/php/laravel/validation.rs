//! Source-only Laravel validation rule strings. Parameters and dynamic rule
//! expressions are opaque; regex array elements are never split at a pipe.
use super::{Problem, Toks};
use rustphp_core::{TextRange, TextSize};
use rustphp_syntax::php::PhpTokenKind as T;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct RuleContext {
    pub name: String,
    pub range: TextRange,
}
#[derive(Clone, Debug)]
pub struct Rule {
    pub name: String,
    pub file: PathBuf,
    pub range: TextRange,
    pub custom: bool,
}
#[derive(Clone, Debug, Default)]
pub struct Index {
    pub rules: Vec<Rule>,
    pub dynamic_custom: bool,
}

// Common rules offered when dependencies have not been installed. Installed
// validate* methods supply the version-specific set and navigation targets.
const COMMON: &str = "accepted accepted_if active_url after after_or_equal alpha alpha_dash alpha_num array ascii bail before before_or_equal between boolean confirmed contains current_password date date_equals date_format decimal declined declined_if different digits digits_between dimensions distinct doesnt_start_with doesnt_end_with email ends_with exclude exclude_if exclude_unless exclude_with exclude_without exists extensions file filled gt gte hex_color image in in_array integer ip ipv4 ipv6 json list lowercase lt lte mac_address max max_digits mimetypes mimes min min_digits missing missing_if missing_unless missing_with missing_with_all multiple_of not_in not_regex nullable numeric present present_if present_unless present_with present_with_all prohibited prohibited_if prohibited_unless prohibits regex required required_if required_if_accepted required_if_declined required_unless required_with required_with_all required_without required_without_all same size sometimes starts_with string timezone unique uppercase url ulid uuid int bool double";
fn snake(name: &str) -> String {
    let mut out = String::new();
    for (at, ch) in name.chars().enumerate() {
        if ch.is_uppercase() && at > 0 {
            out.push('_');
        }
        out.extend(ch.to_lowercase());
    }
    out
}
fn read(path: &Path, overlays: &[(PathBuf, String)]) -> Option<String> {
    if let Some((_, text)) = overlays.iter().rev().find(|(p, _)| p == path) {
        return (text.len() <= 2 * 1024 * 1024).then(|| text.clone());
    }
    if std::fs::metadata(path).ok()?.len() > 2 * 1024 * 1024 {
        return None;
    }
    std::fs::read_to_string(path).ok()
}
impl Index {
    pub fn build(root: &Path, overlays: &[(PathBuf, String)]) -> Self {
        let mut index = Self::default();
        let builtin = root.join(
            "vendor/laravel/framework/src/Illuminate/Validation/Concerns/ValidatesAttributes.php",
        );
        if let Some(text) = read(&builtin, overlays) {
            let t = Toks::new(&text);
            for at in 0..t.len().saturating_sub(1) {
                if !t.is(at, T::Function) {
                    continue;
                }
                let name = t.text(at + 1);
                if let Some(name) = name
                    .strip_prefix("validate")
                    .filter(|s| !s.is_empty() && s.starts_with(char::is_uppercase))
                {
                    index.rules.push(Rule {
                        name: snake(name),
                        file: builtin.clone(),
                        range: t.range(at + 1),
                        custom: false,
                    });
                }
            }
        }
        let installed = !index.rules.is_empty();
        let names = if installed {
            "bail nullable sometimes int bool double"
        } else {
            COMMON
        };
        for name in names.split_whitespace() {
            if !index.rules.iter().any(|r| r.name == name) {
                index.rules.push(Rule {
                    name: name.into(),
                    file: PathBuf::new(),
                    range: TextRange::default(),
                    custom: false,
                });
            }
        }
        let mut files = Vec::new();
        let mut stack = vec![
            root.join("app"),
            root.join("bootstrap"),
            root.join("routes"),
        ];
        let mut budget = 10_000usize;
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                if budget == 0 {
                    break;
                }
                budget -= 1;
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_symlink() {
                    continue;
                }
                let path = entry.path();
                if kind.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|ext| ext == "php") {
                    files.push(path);
                }
            }
        }
        files.extend(
            overlays
                .iter()
                .filter(|(p, _)| p.starts_with(root) && p.extension().is_some_and(|e| e == "php"))
                .map(|(p, _)| p.clone()),
        );
        files.sort();
        files.dedup();
        for file in files {
            let Some(text) = read(&file, overlays) else {
                continue;
            };
            let t = Toks::new(&text);
            let imports = super::Imports::parse(&text);
            for at in 2..t.len().saturating_sub(1) {
                if !matches!(t.text(at), "extend" | "extendImplicit" | "extendDependent")
                    || !t.is(at - 1, T::DoubleColon)
                    || !t.is(at + 1, T::LParen)
                {
                    continue;
                }
                let class = imports.resolve(t.text(at - 2));
                if class != "Illuminate\\Support\\Facades\\Validator"
                    && t.text(at - 2) != "Validator"
                {
                    continue;
                }
                let args = t.args(at + 1);
                if let Some(&(start, end)) = args.first() {
                    if end == start + 1 {
                        if let Some((name, range)) = t.string(start) {
                            index.rules.push(Rule {
                                name,
                                range,
                                file: file.clone(),
                                custom: true,
                            });
                            continue;
                        }
                    }
                }
                index.dynamic_custom = true;
            }
        }
        for (alias, actual) in [
            ("int", "integer"),
            ("bool", "boolean"),
            ("double", "numeric"),
        ] {
            if let Some(target) = index.rules.iter().find(|rule| rule.name == actual).cloned() {
                if let Some(rule) = index
                    .rules
                    .iter_mut()
                    .find(|rule| rule.name == alias && !rule.custom)
                {
                    rule.file = target.file;
                    rule.range = target.range;
                }
            }
        }
        index
            .rules
            .sort_by(|a, b| a.name.cmp(&b.name).then(b.custom.cmp(&a.custom)));
        index.rules.dedup_by(|a, b| a.name == b.name);
        index
    }
    pub fn find(&self, name: &str) -> Option<&Rule> {
        let normalized = snake(name);
        self.rules
            .iter()
            .find(|rule| rule.name.eq_ignore_ascii_case(name) || rule.name == normalized)
    }
    pub fn problems(&self, contexts: &[RuleContext]) -> Vec<Problem> {
        if self.dynamic_custom {
            return Vec::new();
        }
        contexts
            .iter()
            .filter(|ctx| !ctx.name.is_empty() && self.find(&ctx.name).is_none())
            .filter_map(|ctx| {
                // Unknown custom extensions may be provided by packages at runtime.
                // Restrict warnings to close misspellings of known built-in rules.
                let suggested = self
                    .rules
                    .iter()
                    .filter(|r| !r.custom)
                    .find(|r| near_typo(&ctx.name, &r.name))?;
                Some(Problem {
                    range: ctx.range,
                    message: format!(
                        "Unknown validation rule '{}'; did you mean '{}'?",
                        ctx.name, suggested.name
                    ),
                })
            })
            .collect()
    }
}
fn near_typo(a: &str, b: &str) -> bool {
    if a.len() < 4 || !a.is_ascii() || !b.is_ascii() {
        return false;
    }
    let mut previous: Vec<_> = (0..=b.len()).collect();
    for (i, left) in a.bytes().enumerate() {
        let mut row = vec![i + 1];
        for (j, right) in b.bytes().enumerate() {
            row.push(
                (previous[j + 1] + 1)
                    .min(row[j] + 1)
                    .min(previous[j] + usize::from(left != right)),
            );
        }
        previous = row;
    }
    previous[b.len()] == 1
}
fn string_rules(t: &Toks, at: usize, pipe: bool, out: &mut Vec<RuleContext>) {
    let Some((value, range)) = t.string(at) else {
        return;
    };
    let raw = &t.src[range];
    // Decoding escapes changes source offsets. Keep such literals opaque.
    if raw != value {
        return;
    }
    let mut offset = 0;
    for part in if pipe {
        value.split('|').collect::<Vec<_>>()
    } else {
        vec![value.as_str()]
    } {
        let name = part.split(':').next().unwrap_or("");
        if name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            let start = usize::from(range.start()) + offset;
            out.push(RuleContext {
                name: name.to_owned(),
                range: TextRange::new(
                    TextSize::from(start as u32),
                    TextSize::from((start + name.len()) as u32),
                ),
            });
        }
        offset += part.len() + 1;
    }
}
fn array_open(t: &Toks, at: usize) -> Option<usize> {
    if t.is(at, T::LBracket) {
        Some(at)
    } else if t.is(at, T::Array) && t.is(at + 1, T::LParen) {
        Some(at + 1)
    } else {
        None
    }
}
fn rules_array(t: &Toks, start: usize, end: usize, out: &mut Vec<RuleContext>) {
    let Some(open) = array_open(t, start) else {
        return;
    };
    if t.close_of(open).is_none_or(|close| close + 1 != end) {
        return;
    }
    for (from, to) in t.args(open) {
        if !t.is(from + 1, T::DoubleArrow) || t.string(from).is_none() {
            continue;
        }
        let value = from + 2;
        if value + 1 == to {
            string_rules(t, value, true, out);
        } else if let Some(inner) = array_open(t, value) {
            if t.close_of(inner) != Some(to - 1) {
                continue;
            }
            for (from, to) in t.args(inner) {
                if from + 1 == to {
                    string_rules(t, from, false, out);
                }
            }
        }
    }
}
pub fn contexts(source: &str) -> Vec<RuleContext> {
    if source.len() > 2 * 1024 * 1024 {
        return Vec::new();
    }
    let t = Toks::new(source);
    let imports = super::Imports::parse(source);
    let mut out = Vec::new();
    for at in 2..t.len().saturating_sub(1) {
        if !t.is(at + 1, T::LParen) {
            continue;
        }
        let method = t.text(at);
        let rule_argument = if t.is(at - 1, T::DoubleColon) && matches!(method, "make" | "validate")
        {
            let class = imports.resolve(t.text(at - 2));
            (class == "Illuminate\\Support\\Facades\\Validator" || t.text(at - 2) == "Validator")
                .then_some(1)
        } else if t.is(at - 1, T::ObjectOperator)
            && matches!(method, "validate" | "validateWithBag")
        {
            match t.text(at - 2) {
                "$request" if method == "validateWithBag" => Some(1),
                "$request" => Some(0),
                "$this" => Some(1),
                _ => None,
            }
        } else {
            None
        };
        if let Some(argument) = rule_argument {
            if let Some(&(start, end)) = t.args(at + 1).get(argument) {
                rules_array(&t, start, end, &mut out);
            }
        }
    }
    // FormRequest rules() return arrays, admitted only in an explicitly
    // declared FormRequest subclass; unrelated rules() methods are ignored.
    for class in 0..t.len() {
        if !t.is(class, T::Class) || class > 0 && t.is(class - 1, T::DoubleColon) {
            continue;
        }
        let Some(open) = (class + 1..t.len()).find(|&at| t.is(at, T::LBrace)) else {
            continue;
        };
        let Some(close) = t.close_of(open) else {
            continue;
        };
        let base = (class + 1..open)
            .find(|&at| t.is(at, T::Extends))
            .map(|at| imports.resolve(t.text(at + 1)));
        if !base.is_some_and(|base| {
            base == "Illuminate\\Foundation\\Http\\FormRequest" || base == "FormRequest"
        }) {
            continue;
        }
        let mut depth = 0usize;
        for at in open + 1..close {
            if t.is(at, T::LBrace) {
                depth += 1;
            }
            if t.is(at, T::RBrace) {
                depth = depth.saturating_sub(1);
            }
            if depth != 0 {
                continue;
            }
            if !t.is(at, T::Function) || t.text(at + 1) != "rules" {
                continue;
            }
            let Some(body) = (at + 2..close)
                .find(|&at| t.is(at, T::LBrace) || t.is(at, T::Semicolon))
                .filter(|&at| t.is(at, T::LBrace))
            else {
                continue;
            };
            let Some(end) = t.close_of(body) else {
                continue;
            };
            let mut cursor = body + 1;
            while cursor < end {
                if t.is(cursor, T::Return) {
                    let start = cursor + 1;
                    if let Some(array) = array_open(&t, start) {
                        if let Some(last) = t.close_of(array) {
                            rules_array(&t, start, last + 1, &mut out);
                            cursor = last;
                        }
                    }
                }
                cursor += 1;
            }
        }
    }
    out.sort_by_key(|ctx| ctx.range.start());
    out.dedup_by_key(|ctx| ctx.range);
    out
}
pub fn at(source: &str, offset: usize) -> Option<RuleContext> {
    contexts(source).into_iter().find(|ctx| {
        usize::from(ctx.range.start()) <= offset && offset <= usize::from(ctx.range.end())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scalar_pipes_array_regex_and_form_request_rules_have_precise_ranges() {
        let source = r#"<?php
use Illuminate\Support\Facades\Validator;
use Illuminate\Foundation\Http\FormRequest as RequestBase;
$request->validate(['name' => 'required|string|max:255']);
Validator::make($input, ['code' => ['regex:/a|b/', 'required', new Rule]]);
class StoreRequest extends RequestBase {
 public function rules(): array { return ['email' => 'required|email']; }
}
foo(['unrelated' => 'required']);
$other->validate(['unrelated' => 'required']);
"#;
        let found = contexts(source);
        assert_eq!(
            found.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            ["required", "string", "max", "regex", "required", "required", "email"]
        );
        for context in &found {
            assert_eq!(&source[context.range], context.name);
        }
        assert!(at(source, source.find("255").unwrap()).is_none());
        let request = "<?php $request->validateWithBag('post', ['title'=>'required']);";
        assert_eq!(contexts(request)[0].name, "required");
    }
    #[test]
    fn builtin_and_custom_definitions_use_unsaved_source_without_execution() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let builtin = root.join(
            "vendor/laravel/framework/src/Illuminate/Validation/Concerns/ValidatesAttributes.php",
        );
        let provider = root.join("app/Providers/Rules.php");
        let overlays = vec![
            (builtin.clone(), "<?php trait ValidatesAttributes { function validateRequired() {} function validateEmail() {} function validateInteger() {} }".into()),
            (provider.clone(), "<?php use Illuminate\\Support\\Facades\\Validator as V; V::extend('tiny', fn()=>true);".into()),
        ];
        let index = Index::build(root, &overlays);
        assert_eq!(index.find("required").unwrap().file, builtin);
        assert_eq!(index.find("int").unwrap().file, builtin);
        assert_eq!(index.find("tiny").unwrap().file, provider);
        assert!(index.find("Required").is_some());
        assert!(index.find("future_unknown_rule").is_none());
        assert!(
            index.find("list").is_none(),
            "installed framework methods govern rule versions"
        );
        let source = "<?php $request->validate(['x'=>'requird|tiny|package_specific']);";
        let problems = index.problems(&contexts(source));
        assert_eq!(problems.len(), 1);
        assert_eq!(&source[problems[0].range], "requird");
        let overlays = vec![(
            provider,
            "<?php Validator::extend($runtimeName, fn()=>true);".into(),
        )];
        let index = Index::build(root, &overlays);
        assert!(index.dynamic_custom);
        assert!(index.problems(&contexts(source)).is_empty());
    }
}
