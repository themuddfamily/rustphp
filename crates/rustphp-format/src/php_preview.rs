//! The preview of Settings › Editor › Code Style › PHP: sample code printed
//! the way the options ask for it. The PHP formatter proper works on the
//! syntax tree; this builds its sample from scratch so every option the
//! page shows has a visible effect before that engine exists.

use rustphp_settings::php_style::{MemberKind, PhpStyle, Tab};

struct Printer<'a> {
    style: &'a PhpStyle,
    out: String,
    depth: usize,
}

impl Printer<'_> {
    fn indent(&self, depth: usize) -> String {
        if self.style.flag("USE_TAB_CHARACTER") {
            "\t".repeat(depth)
        } else {
            " ".repeat(depth * self.style.number("INDENT_SIZE"))
        }
    }

    fn line(&mut self, text: &str) {
        if text.is_empty() {
            self.out.push('\n');
        } else {
            let indent = self.indent(self.depth);
            self.out.push_str(&indent);
            self.out.push_str(text);
            self.out.push('\n');
        }
    }

    fn blank(&mut self, count: usize) {
        for _ in 0..count {
            self.out.push('\n');
        }
    }

    /// Opens a block after `header` with the brace style option `key`.
    fn open(&mut self, header: &str, key: &str, space_key: &str) {
        let space = if self.style.flag(space_key) { " " } else { "" };
        match self.style.choice(key).as_str() {
            "end_of_line" | "next_line_if_wrapped" => self.line(&format!("{header}{space}{{")),
            "next_line_shifted" => {
                self.line(header);
                self.depth += 1;
                self.line("{");
                return;
            }
            "next_line_shifted2" => {
                self.line(header);
                self.depth += 1;
                self.line("{");
                self.depth += 1;
                return;
            }
            _ => {
                self.line(header);
                self.line("{");
            }
        }
        self.depth += 1;
    }

    fn close(&mut self, key: &str, tail: &str) {
        match self.style.choice(key).as_str() {
            "next_line_shifted" => {
                self.line(&format!("}}{tail}"));
                self.depth -= 1;
            }
            "next_line_shifted2" => {
                self.depth -= 1;
                self.line(&format!("}}{tail}"));
                self.depth -= 1;
            }
            _ => {
                self.depth -= 1;
                self.line(&format!("}}{tail}"));
            }
        }
    }

    fn op(&self, key: &str, op: &str) -> String {
        if self.style.flag(key) {
            format!(" {op} ")
        } else {
            op.to_string()
        }
    }

    fn paren(&self, inner: &str) -> String {
        if self.style.flag("SPACE_WITHIN_PARENTHESES") && !inner.is_empty() {
            format!("( {inner} )")
        } else {
            format!("({inner})")
        }
    }

    fn comma(&self) -> String {
        format!(
            "{},{}",
            if self.style.flag("SPACE_BEFORE_COMMA") {
                " "
            } else {
                ""
            },
            if self.style.flag("SPACE_AFTER_COMMA") {
                " "
            } else {
                ""
            }
        )
    }

    fn word(&self, word: &str) -> String {
        let lower = word.to_ascii_lowercase();
        let boolean = matches!(lower.as_str(), "true" | "false");
        if (boolean && self.style.flag("UPPER_CASE_BOOLEAN_CONST"))
            || (lower == "null" && self.style.flag("UPPER_CASE_NULL_CONST"))
        {
            lower.to_ascii_uppercase()
        } else {
            lower
        }
    }

    fn array(&self, items: &[String]) -> String {
        let inner = items.join(&self.comma());
        if self.style.flag("FORCE_SHORT_DECLARATION_ARRAY_STYLE") {
            if self.style.flag("SPACE_WITHIN_ARRAY_INITIALIZER_BRACES") {
                format!("[ {inner} ]")
            } else {
                format!("[{inner}]")
            }
        } else {
            format!("array{}", self.paren(&inner))
        }
    }

    fn control(&self, keyword: &str, condition: &str, space_key: &str) -> String {
        let space = if self.style.flag(space_key) { " " } else { "" };
        format!("{keyword}{space}{}", self.paren(condition))
    }

    fn return_type(&self, ty: &str) -> String {
        format!(
            "{}:{}{ty}",
            if self.style.flag("SPACE_BEFORE_COLON_IN_RETURN_TYPE") {
                " "
            } else {
                ""
            },
            if self.style.flag("SPACE_AFTER_COLON_IN_RETURN_TYPE") {
                " "
            } else {
                ""
            },
        )
    }

    fn doc(&mut self, summary: &str, tags: &[(&str, &str, &str, &str)]) {
        let s = self.style;
        let gap = |key: &str| " ".repeat(s.number(key).max(1));
        let params = || tags.iter().filter(|t| t.0 == "@param");
        let width_type = params().map(|t| t.1.len()).max().unwrap_or(0);
        let width_name = params().map(|t| t.2.len()).max().unwrap_or(0);
        self.line("/**");
        self.line(&format!(" * {summary}"));
        if s.flag("PHPDOC_BLANK_LINE_BEFORE_TAGS") {
            self.line(" *");
        }
        let mut previous = "";
        for (tag, ty, name, description) in tags {
            if s.flag("PHPDOC_BLANK_LINES_AROUND_PARAMETERS")
                && previous == "@param"
                && *tag != "@param"
            {
                self.line(" *");
            }
            let (ty, name) = if s.flag("ALIGN_PHPDOC_PARAM_NAMES") && *tag == "@param" {
                (format!("{ty:width_type$}"), format!("{name:width_name$}"))
            } else {
                (ty.to_string(), name.to_string())
            };
            let mut text = format!(
                " * {tag}{}{ty}",
                gap("PHPDOC_PARAM_SPACES_BETWEEN_TAG_AND_TYPE")
            );
            if !name.trim().is_empty() {
                text.push_str(&gap("PHPDOC_PARAM_SPACES_BETWEEN_TYPE_AND_NAME"));
                text.push_str(&name);
            }
            if !description.is_empty() {
                text.push_str(&gap("PHPDOC_PARAM_SPACES_BETWEEN_NAME_AND_DESCRIPTION"));
                text.push_str(description);
            }
            self.line(text.trim_end());
            previous = tag;
        }
        self.line(" */");
    }
}

/// One class member of the arrangement sample.
struct Member {
    kind: MemberKind,
    visibility: &'static str,
    is_static: bool,
    name: &'static str,
    code: &'static str,
}

const MEMBERS: &[Member] = &[
    Member {
        kind: MemberKind::Method,
        visibility: "private",
        is_static: false,
        name: "audit",
        code: "private function audit(): void {}",
    },
    Member {
        kind: MemberKind::Property,
        visibility: "private",
        is_static: false,
        name: "lines",
        code: "private array $lines = [];",
    },
    Member {
        kind: MemberKind::Method,
        visibility: "public",
        is_static: true,
        name: "create",
        code: "public static function create(): static {}",
    },
    Member {
        kind: MemberKind::Constant,
        visibility: "public",
        is_static: false,
        name: "STATUS",
        code: "public const STATUS = 'open';",
    },
    Member {
        kind: MemberKind::Constructor,
        visibility: "public",
        is_static: false,
        name: "__construct",
        code: "public function __construct() {}",
    },
    Member {
        kind: MemberKind::Property,
        visibility: "public",
        is_static: true,
        name: "count",
        code: "public static int $count = 0;",
    },
    Member {
        kind: MemberKind::TraitUse,
        visibility: "public",
        is_static: false,
        name: "Loggable",
        code: "use Loggable;",
    },
    Member {
        kind: MemberKind::Method,
        visibility: "public",
        is_static: false,
        name: "total",
        code: "public function total(): float {}",
    },
];

/// The preview text of `tab` in `style`.
pub fn php_style_preview(style: &PhpStyle, tab: Tab) -> String {
    let mut p = Printer {
        style,
        out: String::new(),
        depth: 0,
    };
    // The code starts on the line after `<?php` either way (the sample is
    // a file, not an inline tag); the option only adds the blank lines.
    p.out.push_str("<?php\n");
    p.blank(style.number("BLANK_LINES_AFTER_OPENING_TAG"));
    p.line("namespace App\\Billing;");
    p.blank(
        style
            .number("BLANK_LINES_AFTER_PACKAGE")
            .max(style.number("BLANK_LINES_BEFORE_IMPORTS")),
    );
    if tab == Tab::Other {
        // The Imports options: unsorted, with a leading `\\`, an unused
        // import and a function import.
        p.line("use App\\Models\\Order;");
        p.line("use \\App\\Contracts\\Payable;");
        p.line("use function App\\Support\\money;");
        p.line("use App\\Models\\Document;");
    } else {
        p.line("use App\\Models\\Order;");
        p.line("use App\\Contracts\\Payable;");
    }
    p.blank(
        style
            .number("BLANK_LINES_AFTER_IMPORTS")
            .max(style.number("BLANK_LINES_AROUND_CLASS")),
    );
    if tab == Tab::Arrangement {
        p.open(
            "final class Invoice",
            "CLASS_BRACE_STYLE",
            "SPACE_BEFORE_CLASS_LBRACE",
        );
        let arrangement = &style.arrangement;
        let mut members: Vec<&Member> = MEMBERS.iter().collect();
        members.sort_by_key(|m| arrangement.rank(m.kind, m.visibility, m.is_static, m.name));
        for (i, member) in members.iter().enumerate() {
            if i > 0 && members[i - 1].kind != member.kind {
                p.blank(1);
            }
            p.line(member.code);
        }
        p.close("CLASS_BRACE_STYLE", "");
        return p.out;
    }
    p.open(
        "final class Invoice extends Document implements Payable",
        "CLASS_BRACE_STYLE",
        "SPACE_BEFORE_CLASS_LBRACE",
    );
    let assign = p.op("SPACE_AROUND_ASSIGNMENT_OPERATORS", "=");
    let consts = ["public const STATUS", "public const LIMIT"];
    if style.flag("ALIGN_CLASS_CONSTANTS") {
        let width = consts.iter().map(|c| c.len()).max().unwrap_or(0);
        p.line(&format!("{:width$}{assign}'open';", consts[0]));
        p.line(&format!("{:width$}{assign}100;", consts[1]));
    } else {
        p.line(&format!("{}{assign}'open';", consts[0]));
        p.line(&format!("{}{assign}100;", consts[1]));
    }
    p.blank(
        style
            .number("BLANK_LINES_AROUND_CONSTANTS")
            .max(style.number("BLANK_LINES_AROUND_FIELD")),
    );
    p.line(&format!("private static int $count{assign}0;"));
    p.blank(style.number("BLANK_LINES_AROUND_FIELD"));
    let empty = p.array(&[]);
    p.line(&format!("private array $lines{assign}{empty};"));
    p.blank(style.number("BLANK_LINES_AROUND_METHOD").max(1));
    if matches!(tab, Tab::PhpDoc) {
        p.doc(
            "Sums the invoice lines.",
            &[
                ("@param", "int", "$tax", "Tax rate in percent"),
                ("@param", "bool", "$round", "Round to cents"),
                ("@return", "float", "", ""),
                ("@throws", "\\RuntimeException", "", ""),
            ],
        );
    }
    let space_decl = if style.flag("SPACE_BEFORE_METHOD_PARENTHESES") {
        " "
    } else {
        ""
    };
    let comma = p.comma();
    let default_true = p.word("TRUE");
    let params = format!("int $tax{comma}bool $round{assign}{default_true}");
    let header = format!(
        "public function total{space_decl}{}{}",
        p.paren(&params),
        p.return_type("float")
    );
    p.open(&header, "METHOD_BRACE_STYLE", "SPACE_BEFORE_METHOD_LBRACE");
    p.blank(style.number("BLANK_LINES_BEFORE_METHOD_BODY"));
    p.line(&format!("$sum{assign}0;"));
    let foreach = p.control(
        "foreach",
        "$this->lines as $line",
        "SPACE_BEFORE_FOR_PARENTHESES",
    );
    p.open(&foreach, "BRACE_STYLE", "SPACE_BEFORE_FOR_LBRACE");
    let plus_assign = p.op("SPACE_AROUND_ASSIGNMENT_OPERATORS", "+=");
    let times = p.op("SPACE_AROUND_MULTIPLICATIVE_OPERATORS", "*");
    let arrow = if style.flag("SPACE_AROUND_ARROW") {
        " -> "
    } else {
        "->"
    };
    p.line(&format!(
        "$sum{plus_assign}$line{arrow}price{times}$line{arrow}qty;"
    ));
    p.close("BRACE_STYLE", "");
    let gt = p.op("SPACE_AROUND_RELATIONAL_OPERATORS", ">");
    let and = p.op("SPACE_AROUND_LOGICAL_OPERATORS", "&&");
    let not = if style.flag("SPACE_AFTER_UNARY_NOT") {
        "! "
    } else {
        "!"
    };
    let condition = format!("$sum{gt}100{and}{not}$round");
    let header = p.control("if", &condition, "SPACE_BEFORE_IF_PARENTHESES");
    p.open(&header, "BRACE_STYLE", "SPACE_BEFORE_IF_LBRACE");
    p.line("return $sum;");
    let else_new_line = style.flag("ELSE_ON_NEW_LINE");
    let else_if = match style.choice("ELSE_IF_STYLE").as_str() {
        "separate" => "else if",
        _ => "elseif",
    };
    let identical = p.op("SPACE_AROUND_EQUALITY_OPERATORS", "===");
    let else_if_header = p.control(
        else_if,
        &format!("$sum{identical}0"),
        "SPACE_BEFORE_IF_PARENTHESES",
    );
    let space_brace = if style.flag("SPACE_BEFORE_ELSE_LBRACE") {
        " "
    } else {
        ""
    };
    if else_new_line {
        p.close("BRACE_STYLE", "");
        p.open(&else_if_header, "BRACE_STYLE", "SPACE_BEFORE_IF_LBRACE");
    } else {
        p.depth -= 1;
        p.line(&format!("}} {else_if_header}{space_brace}{{"));
        p.depth += 1;
    }
    let null = p.word("NULL");
    p.line(&format!("return {null};"));
    if else_new_line {
        p.close("BRACE_STYLE", "");
        p.open("else", "BRACE_STYLE", "SPACE_BEFORE_ELSE_LBRACE");
    } else {
        p.depth -= 1;
        p.line(&format!("}} else{space_brace}{{"));
        p.depth += 1;
    }
    let dot = p.op("CONCAT_SPACES", ".");
    p.line(&format!("$label{assign}'Total: '{dot}$sum;"));
    p.close("BRACE_STYLE", "");
    let coalesce = p.op("SPACE_AROUND_NULL_COALESCE_OPERATOR", "??");
    let fn_space = if style.flag("SPACE_BEFORE_SHORT_CLOSURE_LEFT_PARENTHESIS") {
        " "
    } else {
        ""
    };
    p.line(&format!(
        "$fallback{assign}fn{fn_space}($x) => $x{coalesce}{null};"
    ));
    // A multiline array: key alignment and the trailing comma.
    let items = [("'net'", "$sum"), ("'currency'", "'EUR'")];
    let open = if style.flag("FORCE_SHORT_DECLARATION_ARRAY_STYLE") {
        "["
    } else {
        "array("
    };
    let close = if style.flag("FORCE_SHORT_DECLARATION_ARRAY_STYLE") {
        "]"
    } else {
        ")"
    };
    p.line(&format!("$data{assign}{open}"));
    p.depth += 1;
    let width = items.iter().map(|(k, _)| k.len()).max().unwrap_or(0);
    for (i, (key, value)) in items.iter().enumerate() {
        let key = if style.flag("ALIGN_KEY_VALUE_PAIRS") {
            format!("{key:width$}")
        } else {
            key.to_string()
        };
        let last = i + 1 == items.len();
        let comma = if !last || style.flag("COMMA_AFTER_LAST_ARRAY_ELEMENT") {
            ","
        } else {
            ""
        };
        p.line(&format!("{key} => {value}{comma}"));
    }
    p.depth -= 1;
    p.line(&format!("{close};"));
    let space_call = if style.flag("SPACE_BEFORE_METHOD_CALL_PARENTHESES") {
        " "
    } else {
        ""
    };
    p.line(&format!(
        "$this{arrow}log{space_call}{};",
        p.paren(&format!("$label{comma}$data"))
    ));
    if style.flag("BLANK_LINE_BEFORE_RETURN_STATEMENT") {
        p.blank(1);
    }
    let cast = if style.flag("SPACE_AFTER_TYPE_CAST") {
        " "
    } else {
        ""
    };
    let plus = p.op("SPACE_AROUND_ADDITIVE_OPERATORS", "+");
    let divide = p.op("SPACE_AROUND_MULTIPLICATIVE_OPERATORS", "/");
    p.line(&format!(
        "return (float){cast}$sum{times}{}1{plus}$tax{divide}100{};",
        "(", ")"
    ));
    p.close("METHOD_BRACE_STYLE", "");
    p.close("CLASS_BRACE_STYLE", "");
    p.out
}

/// [`php_style_preview`] passed through the PHP formatter engine (and, on
/// the Other tab, Optimize Imports) so the pane shows what Reformat Code
/// produces for the options; the printed sample when the engine refuses it.
pub fn php_style_preview_formatted(style: &PhpStyle, tab: Tab) -> String {
    let sample = php_style_preview(style, tab);
    let mut text = crate::php::format_php(&sample, style).unwrap_or_else(|_| sample.clone());
    if tab == Tab::Other {
        text = crate::php::imports::optimize_php_imports(&text, style).unwrap_or(text);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style(pairs: &[(&str, &str)]) -> PhpStyle {
        let mut s = PhpStyle::default();
        for (k, v) in pairs {
            assert!(s.set(k, v), "{k}");
        }
        s
    }

    #[test]
    fn preview_follows_the_options() {
        let default = php_style_preview(&PhpStyle::default(), Tab::Spaces);
        assert!(
            default.contains("final class Invoice extends Document implements Payable\n{"),
            "{default}"
        );
        assert!(
            default
                .contains("    public function total(int $tax, bool $round = true): float\n    {"),
            "{default}"
        );
        assert!(default.contains("foreach ($this->lines as $line) {"));
        assert!(default.contains("} elseif ($sum === 0) {"));
        assert!(default.contains("'Total: ' . $sum"));
        assert!(default.contains("return (float) $sum * (1 + $tax / 100);"));
        let wp = php_style_preview(&PhpStyle::preset("WordPress").unwrap(), Tab::Spaces);
        assert!(
            wp.contains("final class Invoice extends Document implements Payable {"),
            "{wp}"
        );
        assert!(
            wp.contains("\tpublic function total( int $tax, bool $round = true ): float {"),
            "{wp}"
        );
        assert!(wp.contains("if ( $sum > 100 && ! $round ) {"), "{wp}");
        assert!(wp.contains("array()"), "long arrays: {wp}");
        let drupal = php_style_preview(&PhpStyle::preset("Drupal").unwrap(), Tab::Spaces);
        assert!(
            drupal.contains("\n  public function"),
            "2-space indent: {drupal}"
        );
        assert!(drupal.contains("return NULL;") && drupal.contains("= TRUE"));
        assert!(
            drupal.contains("}\n    else {"),
            "else on new line: {drupal}"
        );
        let tight = php_style_preview(
            &style(&[
                ("CONCAT_SPACES", "false"),
                ("SPACE_AFTER_TYPE_CAST", "false"),
                ("ELSE_IF_STYLE", "separate"),
            ]),
            Tab::Spaces,
        );
        assert!(
            tight.contains("'Total: '.$sum")
                && tight.contains("(float)$sum")
                && tight.contains("else if (")
        );
        let aligned = php_style_preview(
            &style(&[
                ("ALIGN_KEY_VALUE_PAIRS", "true"),
                ("COMMA_AFTER_LAST_ARRAY_ELEMENT", "true"),
            ]),
            Tab::WrappingAndBraces,
        );
        assert!(
            aligned.contains("'net'      => $sum,") && aligned.contains("'currency' => 'EUR',"),
            "{aligned}"
        );
    }

    #[test]
    fn formatted_preview_follows_presets_and_tabs() {
        // The engine accepts every sample (no fallback) and is idempotent.
        for name in rustphp_settings::php_style::PRESETS {
            let style = PhpStyle::preset(name).unwrap();
            for tab in Tab::ALL {
                let sample = php_style_preview(&style, *tab);
                let formatted = crate::php::format_php(&sample, &style)
                    .unwrap_or_else(|e| panic!("{name} {tab:?}: {e}\n{sample}"));
                assert_eq!(
                    crate::php::format_php(&formatted, &style).unwrap(),
                    formatted,
                    "{name} {tab:?}"
                );
            }
        }
        let psr12 = php_style_preview_formatted(&PhpStyle::preset("PSR-12").unwrap(), Tab::Spaces);
        let laravel =
            php_style_preview_formatted(&PhpStyle::preset("Laravel").unwrap(), Tab::Spaces);
        assert_ne!(psr12, laravel);
        assert!(
            laravel.contains("! $round") && laravel.contains("'Total: '.$sum"),
            "{laravel}"
        );
        assert!(
            psr12.contains("!$round") && psr12.contains("'Total: ' . $sum"),
            "{psr12}"
        );
        let wp = php_style_preview_formatted(
            &PhpStyle::preset("WordPress").unwrap(),
            Tab::TabsAndIndents,
        );
        assert!(wp.contains("\n\tpublic function"), "{wp}");
        // Changing one option changes the preview.
        let mut style = PhpStyle::preset("PSR-12").unwrap();
        let before = php_style_preview_formatted(&style, Tab::WrappingAndBraces);
        style.set("CLASS_BRACE_STYLE", "end_of_line");
        let after = php_style_preview_formatted(&style, Tab::WrappingAndBraces);
        assert_ne!(before, after);
        assert!(after.contains("implements Payable {"), "{after}");
        // The Other tab shows Optimize Imports: sorted, unused removed, slash stripped.
        let other = php_style_preview_formatted(&PhpStyle::preset("PSR-12").unwrap(), Tab::Other);
        assert!(!other.contains("Models\\Order"), "{other}");
        assert!(!other.contains("money"), "unused function import: {other}");
        assert!(
            other.contains(
                "use App\\Contracts\\Payable;\nuse App\\Models\\Document;\n\nfinal class"
            ),
            "{other}"
        );
        assert!(other.starts_with("<?php\n\nnamespace"), "{other}");
    }

    #[test]
    fn phpdoc_and_arrangement_previews() {
        let doc = php_style_preview(
            &style(&[
                ("PHPDOC_BLANK_LINE_BEFORE_TAGS", "true"),
                ("ALIGN_PHPDOC_PARAM_NAMES", "true"),
            ]),
            Tab::PhpDoc,
        );
        assert!(
            doc.contains(" * Sums the invoice lines.\n     *\n"),
            "{doc}"
        );
        assert!(
            doc.contains("@param int  $tax   Tax rate in percent"),
            "{doc}"
        );
        let arranged = php_style_preview(&PhpStyle::default(), Tab::Arrangement);
        let order: Vec<usize> = [
            "use Loggable",
            "const STATUS",
            "static int $count",
            "array $lines",
            "__construct",
            "static function create",
            "function total",
            "function audit",
        ]
        .iter()
        .map(|needle| {
            arranged
                .find(needle)
                .unwrap_or_else(|| panic!("{needle} in {arranged}"))
        })
        .collect();
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{arranged}");
    }
}
