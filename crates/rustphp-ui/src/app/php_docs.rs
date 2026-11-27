//! PHP documentation on the web (roadmap "PHP Quick Documentation", P2):
//! php.net pages for core functions through a configurable URL pattern
//! (Settings › Languages & Frameworks › PHP), External Documentation
//! (Shift+F1) and the link in Quick Documentation, and built-in
//! documentation for PHP keywords. Which functions are core functions comes
//! from the project's local PHP interpreter (`get_defined_functions()`).

use super::*;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

/// the reference IDE's default external documentation URL for core functions.
pub(super) const DEFAULT_FUNCTION_DOC_URL: &str = "https://www.php.net/manual/en/function.%s.php";

/// The php.net page of `function` for a URL pattern (`%s` is the function
/// name with `_` spelled `-`, as php.net does).
pub(super) fn function_doc_url(pattern: &str, function: &str) -> String {
    let pattern = if pattern.trim().is_empty() {
        DEFAULT_FUNCTION_DOC_URL
    } else {
        pattern.trim()
    };
    let name = function
        .trim_start_matches('\\')
        .to_ascii_lowercase()
        .replace('_', "-");
    pattern.replace("%s", &name)
}

fn is_ident(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

/// The word at `offset` (identifier characters; `\` kept for qualified names).
pub(super) fn word_at(text: &str, offset: usize) -> Option<(usize, usize, &str)> {
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    let start = text[..offset]
        .char_indices()
        .rev()
        .take_while(|(_, c)| is_ident(*c) || *c == '\\')
        .last()
        .map_or(offset, |(i, _)| i);
    let end = text[offset..]
        .char_indices()
        .find(|(_, c)| !is_ident(*c))
        .map_or(text.len(), |(i, _)| offset + i);
    (start < end).then(|| (start, end, &text[start..end]))
}

/// The global function called at `offset` (`strlen` in `strlen($s)` or
/// `\strlen(…)`); `None` for methods, static calls, declarations and `new`.
pub(super) fn function_call_at(text: &str, offset: usize) -> Option<String> {
    let (start, end, word) = word_at(text, offset)?;
    if word.trim_start_matches('\\').contains('\\')
        || word.starts_with(|c: char| c.is_ascii_digit())
    {
        return None;
    }
    if !text[end..].trim_start().starts_with('(') {
        return None;
    }
    let before = text[..start].trim_end();
    if before.ends_with("->") || before.ends_with("::") || before.ends_with('$') {
        return None;
    }
    let previous: String = before
        .chars()
        .rev()
        .take_while(|c| is_ident(*c))
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if matches!(
        previous.to_ascii_lowercase().as_str(),
        "function" | "new" | "fn" | "class" | "interface" | "trait" | "enum" | "instanceof"
    ) {
        return None;
    }
    Some(word.trim_start_matches('\\').to_string())
}

/// Built-in documentation of PHP keywords and language constructs:
/// `(description, php.net page)`.
pub(super) fn keyword_doc(word: &str) -> Option<(&'static str, &'static str)> {
    let (description, page): (&'static str, &'static str) = match word.to_ascii_lowercase().as_str() {
        "if" | "else" | "elseif" => ("Executes a block only when its condition is true; `else` and `elseif` give the alternatives.", "https://www.php.net/manual/en/control-structures.if.php"),
        "foreach" => ("Iterates over arrays and Traversable objects: `foreach ($items as $key => $value) { … }`. Prefix the value with `&` to modify elements in place.", "https://www.php.net/manual/en/control-structures.foreach.php"),
        "for" => ("A C-style loop: `for (init; condition; step) { … }`.", "https://www.php.net/manual/en/control-structures.for.php"),
        "while" => ("Repeats a block while its condition is true (checked before each iteration).", "https://www.php.net/manual/en/control-structures.while.php"),
        "do" => ("`do { … } while (condition);` runs the block at least once.", "https://www.php.net/manual/en/control-structures.do.while.php"),
        "switch" | "case" | "default" => ("Compares a value with each `case` using loose comparison (`==`); execution falls through until `break`.", "https://www.php.net/manual/en/control-structures.switch.php"),
        "match" => ("An expression (PHP 8.0) that compares strictly (`===`), returns the value of the matching arm and throws UnhandledMatchError when no arm matches.", "https://www.php.net/manual/en/control-structures.match.php"),
        "break" => ("Ends the current `for`, `foreach`, `while`, `do-while` or `switch`; `break 2` leaves two levels.", "https://www.php.net/manual/en/control-structures.break.php"),
        "continue" => ("Skips the rest of the current loop iteration.", "https://www.php.net/manual/en/control-structures.continue.php"),
        "return" => ("Ends the function and returns the value of its expression.", "https://www.php.net/manual/en/function.return.php"),
        "try" | "catch" | "finally" | "throw" => ("Exceptions: `throw` raises one (an expression since PHP 8.0), `try`/`catch` handles it, `finally` always runs.", "https://www.php.net/manual/en/language.exceptions.php"),
        "function" => ("Declares a function, or a closure when unnamed: `function (int $x) use ($y): int { … }`.", "https://www.php.net/manual/en/functions.user-defined.php"),
        "fn" => ("An arrow function (PHP 7.4): `fn($x) => $x * $factor` captures outer variables by value automatically.", "https://www.php.net/manual/en/functions.arrow.php"),
        "class" | "extends" | "implements" | "abstract" | "final" => ("Declares a class; `extends` names its parent, `implements` its interfaces; `abstract` classes cannot be instantiated and `final` ones cannot be extended.", "https://www.php.net/manual/en/language.oop5.basic.php"),
        "interface" => ("Declares the methods a class must implement.", "https://www.php.net/manual/en/language.oop5.interfaces.php"),
        "trait" | "insteadof" => ("A trait is a set of methods and properties copied into classes with `use`; `insteadof` and `as` resolve conflicts.", "https://www.php.net/manual/en/language.oop5.traits.php"),
        "enum" => ("An enumeration (PHP 8.1): pure cases, or backed by `int`/`string` values with `from()` and `tryFrom()`.", "https://www.php.net/manual/en/language.enumerations.php"),
        "readonly" => ("A property that can be initialized once, from inside the class scope (PHP 8.1; readonly classes in 8.2).", "https://www.php.net/manual/en/language.oop5.properties.php#language.oop5.properties.readonly-properties"),
        "namespace" => ("Declares the namespace of the following declarations (`namespace App\\Http;`).", "https://www.php.net/manual/en/language.namespaces.php"),
        "use" => ("Imports a class, function or constant name into the file (`use App\\Model;`), a trait into a class, or captures variables in a closure.", "https://www.php.net/manual/en/language.namespaces.importing.php"),
        "static" => ("Static members belong to the class instead of an instance; `static::` uses late static binding; a static variable keeps its value between calls.", "https://www.php.net/manual/en/language.oop5.static.php"),
        "yield" => ("Turns a function into a generator: `yield $value` produces the next value, `yield from` delegates to another iterable.", "https://www.php.net/manual/en/language.generators.syntax.php"),
        "echo" | "print" => ("Outputs strings; `echo` accepts several comma-separated arguments, `print` returns 1.", "https://www.php.net/manual/en/function.echo.php"),
        "include" | "include_once" | "require" | "require_once" => ("Evaluates another file; `require` fails fatally when the file is missing, `_once` variants load a file only once.", "https://www.php.net/manual/en/function.include.php"),
        "isset" => ("True when the variable exists and is not null; never warns.", "https://www.php.net/manual/en/function.isset.php"),
        "empty" => ("True when the variable does not exist or is falsy (`\"\"`, `0`, `\"0\"`, `[]`, `null`, `false`).", "https://www.php.net/manual/en/function.empty.php"),
        "unset" => ("Destroys variables, array elements or properties.", "https://www.php.net/manual/en/function.unset.php"),
        "list" => ("Destructures an array into variables: `[$a, $b] = $pair;` or `list('x' => $x) = $point;`.", "https://www.php.net/manual/en/function.list.php"),
        "instanceof" => ("True when an object is an instance of a class or implements an interface.", "https://www.php.net/manual/en/language.operators.type.php"),
        "goto" => ("Jumps to a label in the same function.", "https://www.php.net/manual/en/control-structures.goto.php"),
        "declare" => ("Sets execution directives, such as `declare(strict_types=1);`.", "https://www.php.net/manual/en/control-structures.declare.php"),
        _ => return None,
    };
    Some((description, page))
}

/// Core (internal) functions per PHP executable, computed once in the background.
/// Internal function names per PHP executable (`None` while probing).
type InternalFunctions = HashMap<PathBuf, Option<Arc<HashSet<String>>>>;

static INTERNAL: OnceLock<Mutex<InternalFunctions>> = OnceLock::new();

/// The internal functions of the local PHP at `php`, or `None` while they
/// are still being read (the first call starts the probe).
pub(super) fn internal_functions(php: &Path) -> Option<Arc<HashSet<String>>> {
    let cache = INTERNAL.get_or_init(Default::default);
    let mut map = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = map.get(php) {
        return entry.clone();
    }
    map.insert(php.to_path_buf(), None);
    let php = php.to_path_buf();
    std::thread::spawn(move || {
        let mut command = std::process::Command::new(&php);
        command.args([
            "-r",
            "echo implode(\"\\n\", get_defined_functions()['internal']);",
        ]);
        let set: HashSet<String> =
            rustphp_project::probe::command_output(command, std::time::Duration::from_secs(10))
                .map(|out| {
                    String::from_utf8_lossy(&out)
                        .lines()
                        .map(|l| l.trim().to_ascii_lowercase())
                        .filter(|l| !l.is_empty())
                        .collect()
                })
                .unwrap_or_default();
        log::info!(
            "php: {} internal functions from {}",
            set.len(),
            php.display()
        );
        let cache = INTERNAL.get_or_init(Default::default);
        cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(php, Some(Arc::new(set)));
    });
    None
}

impl IdeApp {
    /// The local PHP executable whose function list decides what is a core
    /// function: the project's CLI interpreter when it is local, else `php`
    /// on `PATH`. Never one inside an untrusted project.
    fn php_for_docs(&mut self) -> Option<PathBuf> {
        if self.project_safe_mode() {
            return None;
        }
        let root = self.project.as_ref().map(|p| p.root.clone());
        let page = &mut self.settings_ui.php;
        page.ensure_loaded(root.as_deref());
        let configured = page
            .project
            .interpreter
            .as_deref()
            .and_then(|name| page.interpreters.find(name))
            .filter(|i| !i.target.is_remote())
            .map(|i| PathBuf::from(&i.php));
        configured.or_else(|| super::project_setup::find_on_path("php"))
    }

    /// php.net (or the configured pattern) for the core function at `offset`
    /// of PHP tab `i`; keywords give their language reference page.
    pub(super) fn php_doc_url(&mut self, i: usize, offset: usize) -> Option<String> {
        if self.tabs.get(i)?.state.language != Language::Php {
            return None;
        }
        let text = self.tabs[i].state.doc.text().to_string();
        if let Some((_, _, word)) = word_at(&text, offset) {
            if let Some((_, page)) = keyword_doc(word) {
                return Some(page.to_string());
            }
        }
        if let Some(url) = self.php_package_doc_url(i, TextSize::new(offset as u32)) {
            return Some(url);
        }
        let function = function_call_at(&text, offset)?;
        // A function declared in this file is not a core function.
        if text.contains(&format!("function {function}(")) {
            return None;
        }
        if let Some(php) = self.php_for_docs() {
            if let Some(internal) = internal_functions(&php) {
                if !internal.is_empty() && !internal.contains(&function.to_ascii_lowercase()) {
                    return None;
                }
            }
        }
        Some(function_doc_url(
            &self.settings.php_external_doc_url,
            &function,
        ))
    }

    /// Quick Documentation on a PHP keyword (the language server has none).
    pub(super) fn php_keyword_documentation(&mut self) -> bool {
        let Some(i) = self.active else { return false };
        if self.tabs[i].state.language != Language::Php {
            return false;
        }
        let offset = self.tabs[i].state.primary().head();
        let text = self.tabs[i].state.doc.text().to_string();
        let Some((_, _, word)) = word_at(&text, usize::from(offset)) else {
            return false;
        };
        let Some((description, _)) = keyword_doc(word) else {
            return false;
        };
        let word = word.to_ascii_lowercase();
        self.show_language_server_documentation(
            i,
            offset,
            &format!("```php\n{word}\n```\n\n{description}"),
            "PHP language reference".into(),
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> (String, usize) {
        let offset = text.find('|').unwrap();
        (text.replacen('|', "", 1), offset)
    }

    #[test]
    fn function_urls() {
        assert_eq!(
            function_doc_url("", "str_replace"),
            "https://www.php.net/manual/en/function.str-replace.php"
        );
        assert_eq!(
            function_doc_url(
                "https://www.php.net/manual/de/function.%s.php",
                "\\Array_Map"
            ),
            "https://www.php.net/manual/de/function.array-map.php"
        );
    }

    #[test]
    fn calls_are_told_from_methods_and_declarations() {
        let cases = [
            ("<?php $n = str|len($s);", Some("strlen")),
            (
                "<?php $n = \\array_m|ap(fn($x) => $x, $a);",
                Some("array_map"),
            ),
            ("<?php $o->coun|t();", None),
            ("<?php A::cou|nt();", None),
            ("<?php function cou|nt() {}", None),
            ("<?php new Fo|o();", None),
            ("<?php $x = cou|nt;", None),
            ("<?php App\\he|lper();", None),
        ];
        for (source, expected) in cases {
            let (text, offset) = at(source);
            assert_eq!(
                function_call_at(&text, offset).as_deref(),
                expected,
                "{source}"
            );
        }
    }

    #[test]
    fn keywords_have_documentation() {
        for word in [
            "foreach",
            "match",
            "fn",
            "enum",
            "readonly",
            "yield",
            "Namespace",
        ] {
            let (description, url) = keyword_doc(word).unwrap_or_else(|| panic!("{word}"));
            assert!(!description.is_empty() && url.starts_with("https://www.php.net/"));
        }
        assert!(keyword_doc("strlen").is_none());
        let (text, offset) = at("<?php fore|ach ($a as $b) {}");
        assert_eq!(word_at(&text, offset).map(|w| w.2), Some("foreach"));
    }

    #[test]
    fn keyword_quick_documentation_and_function_links_in_the_editor() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize_plain().unwrap();
        let source = "<?php\nforeach ($a as $b) {\n    echo strlen($b);\n}\n";
        std::fs::write(root.join("a.php"), source).unwrap();
        let mut app = IdeApp::new(
            Settings {
                reopen_last_project: false,
                ..Default::default()
            },
            None,
        );
        app.open_project(&root);
        app.open_file(&root.join("a.php"));
        let i = app.active.unwrap();
        let at = |needle: &str| TextSize::new(source.find(needle).unwrap() as u32 + 1);
        app.tabs[i]
            .state
            .set_carets(vec![crate::editor::state::Caret::at(at("foreach"))]);
        assert!(app.php_keyword_documentation());
        let doc = app.quick_doc.clone().expect("keyword documentation");
        assert_eq!(doc.signature.trim(), "foreach");
        assert!(doc.docstring.unwrap().contains("Iterates"));
        assert_eq!(
            app.docs.quick_doc_url.as_deref(),
            Some("https://www.php.net/manual/en/control-structures.foreach.php")
        );
        let offset = usize::from(at("strlen"));
        let url = app.php_doc_url(i, offset).expect("core function");
        assert_eq!(url, "https://www.php.net/manual/en/function.strlen.php");
        app.settings.php_external_doc_url = "https://php.example/%s".into();
        assert_eq!(
            app.php_doc_url(i, offset).as_deref(),
            Some("https://php.example/strlen")
        );
        app.tabs[i]
            .state
            .set_carets(vec![crate::editor::state::Caret::at(at("$a"))]);
        assert!(!app.php_keyword_documentation());
    }

    /// Runs the installed `php` (skipped when absent).
    #[test]
    fn internal_functions_come_from_the_interpreter() {
        let Some(php) = super::project_setup::find_on_path("php") else {
            return;
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let set = loop {
            if let Some(set) = internal_functions(&php) {
                break set;
            }
            assert!(std::time::Instant::now() < deadline, "probe timed out");
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        assert!(set.contains("strlen") && set.contains("array_map"));
        assert!(!set.contains("my_own_helper"));
    }
}
