//! The reference IDE's bundled PHP live templates (`fore`, `forek`, `pubf`, `__con`,
//! …). PHP variables are written `$$$NAME$`: `$$` is the literal `$`, then
//! the template variable.

use crate::live::{LiveTemplate, TemplateContext, TemplateVariable};

const GROUP: &str = "PHP";

fn var(name: &str, expression: &str, default: &str) -> TemplateVariable {
    TemplateVariable::new(name, expression, default)
}

fn statement(abbrev: &str, description: &str, template: &str) -> LiveTemplate {
    LiveTemplate::new(
        abbrev,
        description,
        template,
        &[TemplateContext::PhpStatement],
        GROUP,
    )
}

fn expression(abbrev: &str, description: &str, template: &str) -> LiveTemplate {
    LiveTemplate::new(
        abbrev,
        description,
        template,
        &[
            TemplateContext::PhpExpression,
            TemplateContext::PhpStatement,
        ],
        GROUP,
    )
}

fn member(abbrev: &str, description: &str, template: &str) -> LiveTemplate {
    LiveTemplate::new(
        abbrev,
        description,
        template,
        &[TemplateContext::PhpClassMember],
        GROUP,
    )
}

fn doc(abbrev: &str, description: &str, template: &str) -> LiveTemplate {
    LiveTemplate::new(
        abbrev,
        description,
        template,
        &[TemplateContext::PhpDoc],
        GROUP,
    )
}

fn method(abbrev: &str, visibility: &str, is_static: bool) -> LiveTemplate {
    let modifier = if is_static { " static" } else { "" };
    member(
        abbrev,
        &format!("{visibility}{modifier} function"),
        &format!("{visibility}{modifier} function $NAME$($PARAMETERS$)$RETURN$\n{{\n    $END$\n}}"),
    )
    .with_variables(vec![
        var("NAME", "", "name"),
        var("PARAMETERS", "", ""),
        var("RETURN", "", ": void"),
    ])
}

fn include(abbrev: &str, keyword: &str) -> LiveTemplate {
    statement(
        abbrev,
        &format!("{keyword} 'file'"),
        &format!("{keyword} '$FILE$';$END$"),
    )
    .with_variables(vec![var("FILE", "", "file.php")])
}

fn magic(abbrev: &str, description: &str, template: &str) -> LiveTemplate {
    member(abbrev, description, template)
}

/// The bundled PHP live templates.
pub fn php_live_templates() -> Vec<LiveTemplate> {
    let collection = || var("ARRAY", "phpCollectionVar()", "array");
    vec![
        statement("fore", "foreach (iterable_expr as $value) {...}", "foreach ($$$ARRAY$ as $$$VALUE$) {\n    $END$\n}")
            .with_variables(vec![collection(), var("VALUE", "phpSuggestVariableName(ARRAY)", "value")]),
        statement("forek", "foreach (iterable_expr as $key => $value) {...}", "foreach ($$$ARRAY$ as $$$KEY$ => $$$VALUE$) {\n    $END$\n}")
            .with_variables(vec![collection(), var("KEY", "", "key"), var("VALUE", "phpSuggestVariableName(ARRAY)", "value")]),
        statement("fori", "for ($i = 0; $i < limit; $i++) {...}", "for ($$$INDEX$ = 0; $$$INDEX$ < $LIMIT$; $$$INDEX$++) {\n    $END$\n}")
            .with_variables(vec![var("INDEX", "", "i"), var("LIMIT", "", "10")]),
        statement("itar", "Iterate over an array with a counter", "for ($$i = 0, $$count = count($$$ARRAY$); $$i < $$count; $$i++) {\n    $$$VALUE$ = $$$ARRAY$[$$i];\n    $END$\n}")
            .with_variables(vec![collection(), var("VALUE", "phpSuggestVariableName(ARRAY)", "value")]),
        statement("if", "if (condition) {...}", "if ($CONDITION$) {\n    $END$\n}")
            .with_variables(vec![var("CONDITION", "", "true")]),
        statement("else", "else {...}", "else {\n    $END$\n}"),
        statement("ifel", "if (condition) {...} else {...}", "if ($CONDITION$) {\n    $END$\n} else {\n\n}")
            .with_variables(vec![var("CONDITION", "", "true")]),
        statement("sw", "switch (expr) {...}", "switch ($$$VAR$) {\n    case $VALUE$:\n        $END$\n        break;\n    default:\n        break;\n}")
            .with_variables(vec![var("VAR", "phpVar()", "value"), var("VALUE", "", "1")]),
        statement("swc", "case value: ... break;", "case $VALUE$:\n    $END$\n    break;")
            .with_variables(vec![var("VALUE", "", "1")]),
        statement("tc", "try {...} catch (Exception $e) {...}", "try {\n    $END$\n} catch ($EXCEPTION$ $$e) {\n}")
            .with_variables(vec![var("EXCEPTION", "", "\\Exception")]),
        statement("try", "try {...} catch (Exception $e) {...}", "try {\n    $END$\n} catch ($EXCEPTION$ $$e) {\n}")
            .with_variables(vec![var("EXCEPTION", "", "\\Exception")]),
        statement("thr", "throw new ...", "throw new $EXCEPTION$($END$);")
            .with_variables(vec![var("EXCEPTION", "", "\\RuntimeException")]),
        statement("ret", "return ...;", "return $END$;"),
        statement("rett", "return true;", "return true;$END$"),
        statement("eco", "echo \"...\";", "echo \"$END$\";"),
        include("inc", "include"),
        include("inco", "include_once"),
        include("rqr", "require"),
        include("rqro", "require_once"),
        expression("fn", "Arrow function fn() => ...", "fn($PARAMETERS$) => $END$")
            .with_variables(vec![var("PARAMETERS", "", "")]),
        expression("fnc", "Closure function () {...}", "function ($PARAMETERS$) {\n    $END$\n}")
            .with_variables(vec![var("PARAMETERS", "", "")]),
        expression("vdump", "var_dump(...)", "var_dump($END$);"),
        expression("dd", "dd(...) (Laravel)", "dd($END$);"),
        method("pubf", "public", false),
        method("prof", "protected", false),
        method("prif", "private", false),
        method("pubsf", "public", true),
        method("prosf", "protected", true),
        method("prisf", "private", true),
        member("const", "const NAME = value;", "const $NAME$ = $VALUE$;$END$")
            .with_variables(vec![var("NAME", "", "NAME"), var("VALUE", "", "0")]),
        magic("__con", "__construct()", "public function __construct($PARAMETERS$)\n{\n    $END$\n}")
            .with_variables(vec![var("PARAMETERS", "", "")]),
        magic("__get", "__get()", "public function __get(string $$name): mixed\n{\n    $END$\n}"),
        magic("__set", "__set()", "public function __set(string $$name, mixed $$value): void\n{\n    $END$\n}"),
        magic("__isset", "__isset()", "public function __isset(string $$name): bool\n{\n    $END$\n}"),
        magic("__unset", "__unset()", "public function __unset(string $$name): void\n{\n    $END$\n}"),
        magic("__call", "__call()", "public function __call(string $$name, array $$arguments): mixed\n{\n    $END$\n}"),
        magic("__toString", "__toString()", "public function __toString(): string\n{\n    return $END$;\n}"),
        magic("__inv", "__invoke()", "public function __invoke($PARAMETERS$): mixed\n{\n    $END$\n}")
            .with_variables(vec![var("PARAMETERS", "", "")]),
        member("phpunit", "PHPUnit test method", "public function test$NAME$(): void\n{\n    $END$\n}")
            .with_variables(vec![var("NAME", "", "Something")]),
        statement("it", "Pest it('...')", "it('$DESCRIPTION$', function () {\n    $END$\n});")
            .with_variables(vec![var("DESCRIPTION", "", "works")]),
        statement("test", "Pest test('...')", "test('$DESCRIPTION$', function () {\n    $END$\n});")
            .with_variables(vec![var("DESCRIPTION", "", "example")]),
        doc("@param", "@param type $name", "@param $TYPE$ $$$NAME$$END$")
            .with_variables(vec![var("TYPE", "phpElementType()", "mixed"), var("NAME", "", "name")]),
        doc("@var", "@var type", "@var $TYPE$$END$")
            .with_variables(vec![var("TYPE", "phpElementType()", "mixed")]),
    ]
}

/// PHP surround templates (Code › Surround With, Ctrl+Alt+T): statements in
/// `if`, loops, `try`, functions, closures and region comments; inline HTML
/// in `<?php ?>`.
pub fn php_surround_templates() -> Vec<LiveTemplate> {
    let s = |abbrev: &str, description: &str, template: &str| {
        LiveTemplate::new(
            abbrev,
            description,
            template,
            &[TemplateContext::PhpStatement],
            "PHP Surround",
        )
    };
    vec![
        s("if", "if", "if ($CONDITION$) {\n    $SELECTION$\n}$END$").with_variables(vec![var(
            "CONDITION",
            "",
            "true",
        )]),
        s(
            "ifelse",
            "if / else",
            "if ($CONDITION$) {\n    $SELECTION$\n} else {\n    $END$\n}",
        )
        .with_variables(vec![var("CONDITION", "", "true")]),
        s(
            "while",
            "while",
            "while ($CONDITION$) {\n    $SELECTION$\n}$END$",
        )
        .with_variables(vec![var("CONDITION", "", "true")]),
        s(
            "dowhile",
            "do / while",
            "do {\n    $SELECTION$\n} while ($CONDITION$);$END$",
        )
        .with_variables(vec![var("CONDITION", "", "true")]),
        s(
            "for",
            "for",
            "for ($$$INDEX$ = 0; $$$INDEX$ < $LIMIT$; $$$INDEX$++) {\n    $SELECTION$\n}$END$",
        )
        .with_variables(vec![var("INDEX", "", "i"), var("LIMIT", "", "10")]),
        s(
            "foreach",
            "foreach",
            "foreach ($$$ARRAY$ as $$$VALUE$) {\n    $SELECTION$\n}$END$",
        )
        .with_variables(vec![
            var("ARRAY", "phpCollectionVar()", "array"),
            var("VALUE", "phpSuggestVariableName(ARRAY)", "value"),
        ]),
        s(
            "trycatch",
            "try / catch",
            "try {\n    $SELECTION$\n} catch ($EXCEPTION$ $$e) {\n    $END$\n}",
        )
        .with_variables(vec![var("EXCEPTION", "", "\\Exception")]),
        s(
            "tryfinally",
            "try / finally",
            "try {\n    $SELECTION$\n} finally {\n    $END$\n}",
        ),
        s(
            "function",
            "function",
            "function $NAME$()\n{\n    $SELECTION$\n}$END$",
        )
        .with_variables(vec![var("NAME", "", "name")]),
        s(
            "closure",
            "closure",
            "$$$VAR$ = function () {\n    $SELECTION$\n};$END$",
        )
        .with_variables(vec![var("VAR", "", "closure")]),
        s(
            "region",
            "// region … // endregion",
            "// region $DESCRIPTION$\n$SELECTION$\n// endregion$END$",
        )
        .with_variables(vec![var("DESCRIPTION", "", "Description")]),
        LiveTemplate::new(
            "php",
            "<?php … ?>",
            "<?php $SELECTION$ ?>$END$",
            &[TemplateContext::Html],
            "PHP Surround",
        ),
    ]
}

/// `items` → `item`, `categories` → `category`, `$list` → `listItem`.
pub fn singular_variable_name(collection: &str) -> String {
    let name = collection.trim().trim_start_matches('$');
    if let Some(stem) = name.strip_suffix("ies").filter(|s| !s.is_empty()) {
        return format!("{stem}y");
    }
    if let Some(stem) = name
        .strip_suffix("ses")
        .or_else(|| name.strip_suffix("xes"))
        .filter(|s| !s.is_empty())
    {
        return format!("{stem}{}", &name[stem.len()..stem.len() + 1]);
    }
    if let Some(stem) = name
        .strip_suffix('s')
        .filter(|s| s.len() > 1 && !s.ends_with('s'))
    {
        return stem.to_string();
    }
    if name.is_empty() || matches!(name, "array" | "arr" | "data") {
        "value".into()
    } else {
        format!("{name}Item")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::{expand, find, matching, ExpandContext};

    fn ctx() -> ExpandContext {
        ExpandContext {
            file_name: "Cart.php".into(),
            class_name: Some("Cart".into()),
            function_name: Some("total".into()),
            namespace: Some("App\\Shop".into()),
            ..Default::default()
        }
    }

    #[test]
    fn bundled_abbreviations_and_contexts() {
        for abbrev in [
            "fore",
            "forek",
            "fori",
            "itar",
            "if",
            "else",
            "ifel",
            "sw",
            "swc",
            "tc",
            "try",
            "thr",
            "ret",
            "eco",
            "inc",
            "inco",
            "rqr",
            "rqro",
            "pubf",
            "prof",
            "prif",
            "pubsf",
            "prosf",
            "prisf",
            "const",
            "fn",
            "fnc",
            "__con",
            "__get",
            "__set",
            "__isset",
            "__unset",
            "__call",
            "__toString",
            "__inv",
            "rett",
            "vdump",
            "dd",
            "phpunit",
            "it",
            "test",
            "@param",
            "@var",
        ] {
            assert!(
                php_live_templates()
                    .iter()
                    .any(|t| t.abbreviation == abbrev),
                "{abbrev}"
            );
        }
        let in_class: Vec<_> = matching("pub", TemplateContext::PhpClassMember)
            .iter()
            .map(|t| t.abbreviation.clone())
            .collect();
        assert_eq!(in_class, ["pubf", "pubsf"]);
        assert!(matching("pubf", TemplateContext::PhpStatement).is_empty());
        assert!(
            matching("fore", TemplateContext::Statement).is_empty(),
            "not in Python"
        );
        assert!(matching("fore", TemplateContext::PhpStatement).len() == 2);
        assert!(matching("@pa", TemplateContext::PhpDoc).len() == 1);
    }

    #[test]
    fn expansion_keeps_php_variables() {
        let fore = php_live_templates()
            .into_iter()
            .find(|t| t.abbreviation == "fore")
            .unwrap();
        let out = expand(&fore, &ctx());
        assert_eq!(out.text, "foreach ($array as $value) {\n    \n}");
        let forek = find("forek").unwrap();
        assert!(expand(forek, &ctx())
            .text
            .starts_with("foreach ($array as $key => $value)"));
        let pubsf = find("pubsf").unwrap();
        assert_eq!(
            expand(pubsf, &ctx()).text,
            "public static function name(): void\n{\n    \n}"
        );
        let get = find("__get").unwrap();
        assert!(expand(get, &ctx()).text.contains("string $name"));
    }

    #[test]
    fn all_bundled_php_templates_expand_with_valid_caret_and_tab_stops() {
        for template in php_live_templates() {
            let result = expand(&template, &ctx());
            assert!(!result.text.is_empty(), "{}", template.abbreviation);
            assert!(
                !result.text.contains("$END$"),
                "{}: {}",
                template.abbreviation,
                result.text
            );
            assert!(
                result.caret() <= result.text.len(),
                "{}",
                template.abbreviation
            );
            assert!(
                result.tab_stops.iter().all(|(start, end, _)| {
                    start <= end
                        && *end <= result.text.len()
                        && result.text.is_char_boundary(*start)
                        && result.text.is_char_boundary(*end)
                }),
                "{}: {:?}",
                template.abbreviation,
                result.tab_stops
            );
        }
        assert_eq!(
            expand(find("@param").unwrap(), &ctx()).text,
            "@param mixed $name"
        );
        assert!(expand(find("phpunit").unwrap(), &ctx())
            .text
            .contains("testSomething()"));
        assert!(expand(find("it").unwrap(), &ctx())
            .text
            .contains("it('works', function"));
        let pest_test = matching("test", TemplateContext::PhpStatement)
            .into_iter()
            .find(|t| t.abbreviation == "test")
            .unwrap();
        assert!(expand(pest_test, &ctx())
            .text
            .contains("test('example', function"));
        assert!(expand(find("__inv").unwrap(), &ctx())
            .text
            .contains("__invoke("));
    }

    #[test]
    fn php_variables_in_scope_fill_php_var_functions() {
        let ctx = ExpandContext {
            php_variables: vec![
                crate::live::PhpVariable {
                    name: "total".into(),
                    ty: "int".into(),
                    element: None,
                },
                crate::live::PhpVariable {
                    name: "orders".into(),
                    ty: "array".into(),
                    element: Some("Order".into()),
                },
            ],
            ..ctx()
        };
        let fore = expand(find("fore").unwrap(), &ctx).text;
        assert_eq!(fore, "foreach ($orders as $order) {\n    \n}");
        let var = expand(find("@var").unwrap(), &ctx).text;
        assert!(var.contains("Order"), "{var}");
    }

    #[test]
    fn source_scope_expansion_keeps_values_and_tab_stops() {
        let source = include_str!("../tests/fixtures/live_template_scope.php");
        let at = source.find("<ul>").unwrap();
        let context = ExpandContext {
            php_variables: crate::php_context::php_variables_at(source, at),
            ..ctx()
        };
        let fore = expand(find("fore").unwrap(), &context);
        assert_eq!(fore.text, "foreach ($orders as $order) {\n    \n}");
        assert_eq!(fore.variables(), ["ARRAY", "VALUE"]);
        assert_eq!(
            &fore.text[fore.tab_stops[0].0..fore.tab_stops[0].1],
            "orders"
        );
        assert_eq!(
            &fore.text[fore.tab_stops[1].0..fore.tab_stops[1].1],
            "order"
        );
        assert_eq!(
            fore.end_offset,
            Some("foreach ($orders as $order) {\n    ".len())
        );
        assert_eq!(
            expand(find("sw").unwrap(), &context).text.lines().next(),
            Some("switch ($total) {")
        );
        assert!(expand(find("@var").unwrap(), &context)
            .text
            .contains("Order"));
        assert_eq!(
            crate::live::eval_expression("phpElementType(\"orders\")", &context, &[]).as_deref(),
            Some("Order")
        );
        assert_eq!(
            crate::live::eval_expression("phpElementType(\"total\")", &context, &[]),
            None
        );
        let generic = ExpandContext {
            php_variables: vec![crate::live::PhpVariable {
                name: "data".into(),
                ty: "array".into(),
                element: Some("Order".into()),
            }],
            ..ctx()
        };
        assert!(expand(find("fore").unwrap(), &generic)
            .text
            .starts_with("foreach ($data as $order)"));
    }

    #[test]
    fn surround_templates_wrap_the_selection() {
        let ctx = ExpandContext {
            selection: Some("$total++;".into()),
            ..ctx()
        };
        let all = crate::live::surround_templates();
        let php: Vec<_> = all
            .iter()
            .filter(|t| t.applies_in(TemplateContext::PhpStatement))
            .map(|t| t.abbreviation.as_str())
            .collect();
        assert_eq!(
            php,
            [
                "if",
                "ifelse",
                "while",
                "dowhile",
                "for",
                "foreach",
                "trycatch",
                "tryfinally",
                "function",
                "closure",
                "region"
            ]
        );
        let foreach = all.iter().find(|t| t.abbreviation == "foreach").unwrap();
        assert_eq!(
            expand(foreach, &ctx).text,
            "foreach ($array as $value) {\n    $total++;\n}"
        );
        let trycatch = all.iter().find(|t| t.abbreviation == "trycatch").unwrap();
        assert!(expand(trycatch, &ctx)
            .text
            .contains("} catch (\\Exception $e) {"));
        let tag = all
            .iter()
            .find(|t| t.applies_in(TemplateContext::Html) && t.abbreviation == "php")
            .unwrap();
        assert_eq!(expand(tag, &ctx).text, "<?php $total++; ?>");
        // Python surround templates stay out of PHP code.
        assert!(!all
            .iter()
            .any(|t| t.group == "Surround" && t.applies_in(TemplateContext::PhpStatement)));
    }

    #[test]
    fn singular_names() {
        assert_eq!(singular_variable_name("$items"), "item");
        assert_eq!(singular_variable_name("categories"), "category");
        assert_eq!(singular_variable_name("boxes"), "box");
        assert_eq!(singular_variable_name("list"), "listItem");
    }
}
