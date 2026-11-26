//! Bundled PHP file and code templates (the reference IDE's set): PHP File / Class /
//! Interface / Trait / Enum / Function File, test classes for PHPUnit, Pest,
//! PHPSpec, Codeception and Behat, Blade and Twig views, and the usual PHP
//! tool configuration files. Includes: "PHP File Header" and the code
//! templates the editor uses when it generates members ("PHP Class Doc
//! Comment", "PHP Getter Method", …).
//!
//! PHP variables are written `\$name` so the renderer never mistakes them for
//! template variables. Template variables a PHP template uses:
//!
//! * `${NAMESPACE}`: the PSR-4 namespace of the target directory (empty in
//!   the global namespace), `${NAME}` / `${CLASS_NAME}` the class name.
//! * `${PARENT}`, `${INTERFACES}` (comma separated), `${BACKED_TYPE}`
//!   (`string`/`int` for a backed enum): set by the New PHP Class dialog.
//! * Code templates: `${TYPE_HINT}`, `${STATIC}`, `${FIELD_NAME}`,
//!   `${GET_OR_IS}`, `${PARAM_NAME}`, `${CLASS_NAME}`, `${METHOD_NAME}`.

use crate::file::FileTemplate;

/// Name of the include every PHP template starts with.
pub const PHP_FILE_HEADER: &str = "PHP File Header";

const HEADER: &str = "<?php\n#parse(\"PHP File Header.php\")\n\n";
const NAMESPACE: &str = "#if (${NAMESPACE})\nnamespace ${NAMESPACE};\n\n#end\n";

/// Templates the New PHP Class dialog offers, by kind.
pub const CLASS_TEMPLATES: [&str; 4] = ["PHP Class", "PHP Interface", "PHP Trait", "PHP Enum"];

fn php(name: &str, file: &str, body: &str, description: &str) -> FileTemplate {
    let mut t = FileTemplate::new(name, "php", file, &format!("{HEADER}{body}"), description);
    t.live_templates = false;
    t
}

/// The bundled PHP file templates, in *New* menu order.
pub fn php_templates() -> Vec<FileTemplate> {
    vec![
        php("PHP File", "index", "", "An empty PHP file"),
        php(
            "PHP Class",
            "Untitled",
            &format!("{NAMESPACE}#if (${{ABSTRACT}})abstract #end#if (${{FINAL}})final #{{end}}\
class ${{NAME}}#if (${{PARENT}}) extends ${{PARENT}}#end#if (${{INTERFACES}}) implements ${{INTERFACES}}#end\n{{\n\n}}\n"),
            "A PHP class in the namespace of its PSR-4 root",
        ),
        php(
            "PHP Interface",
            "Untitled",
            &format!("{NAMESPACE}interface ${{NAME}}#if (${{PARENT}}) extends ${{PARENT}}#end\n{{\n\n}}\n"),
            "A PHP interface",
        ),
        php(
            "PHP Trait",
            "Untitled",
            &format!("{NAMESPACE}trait ${{NAME}}\n{{\n\n}}\n"),
            "A PHP trait",
        ),
        php(
            "PHP Enum",
            "Untitled",
            &format!("{NAMESPACE}enum ${{NAME}}#if (${{BACKED_TYPE}}): ${{BACKED_TYPE}}#end#if (${{INTERFACES}}) implements ${{INTERFACES}}#end\n{{\n\n}}\n"),
            "A pure or backed PHP 8.1 enum",
        ),
        php(
            "PHP Function File",
            "functions",
            &format!("{NAMESPACE}function ${{NAME}}(): void\n{{\n\n}}\n"),
            "A file of PHP functions",
        ),
        php(
            "PHPUnit Test",
            "ExampleTest",
            &format!("{NAMESPACE}use PHPUnit\\Framework\\TestCase;\n\nfinal class ${{NAME}} extends TestCase\n{{\n    public function testExample(): void\n    {{\n        \\$this->assertTrue(true);\n    }}\n}}\n"),
            "A PHPUnit test case",
        ),
        php(
            "Pest Test",
            "ExampleTest",
            "test('example', function () {\n    expect(true)->toBeTrue();\n});\n",
            "A Pest test file",
        ),
        php(
            "PHPSpec Specification",
            "ExampleSpec",
            &format!("{NAMESPACE}use PhpSpec\\ObjectBehavior;\n\nclass ${{NAME}} extends ObjectBehavior\n{{\n    function it_is_initializable()\n    {{\n        \\$this->shouldHaveType(${{NAME}}::class);\n    }}\n}}\n"),
            "A PHPSpec specification",
        ),
        php(
            "Codeception Test",
            "ExampleCest",
            &format!("{NAMESPACE}class ${{NAME}}\n{{\n    public function _before(\\$I): void\n    {{\n    }}\n\n    public function tryToTest(\\$I): void\n    {{\n    }}\n}}\n"),
            "A Codeception Cest",
        ),
        php(
            "Behat Context",
            "FeatureContext",
            &format!("{NAMESPACE}use Behat\\Behat\\Context\\Context;\n\nclass ${{NAME}} implements Context\n{{\n    public function __construct()\n    {{\n    }}\n}}\n"),
            "A Behat context class",
        ),
        FileTemplate::new(
            "Blade View",
            "blade.php",
            "welcome",
            "<div>\n    {{-- ${NAME} --}}\n</div>\n",
            "A Laravel Blade view",
        ),
        FileTemplate::new(
            "Twig Template",
            "html.twig",
            "base",
            "{% extends 'base.html.twig' %}\n\n{% block body %}\n{% endblock %}\n",
            "A Twig template",
        ),
        FileTemplate::new(
            "composer.json",
            "json",
            "composer",
            "{\n    \"name\": \"${USER}/${PROJECT_NAME}\",\n    \"type\": \"project\",\n    \"require\": {\n        \"php\": \">=8.2\"\n    },\n    \"autoload\": {\n        \"psr-4\": {\n            \"App\\\\\": \"src/\"\n        }\n    },\n    \"autoload-dev\": {\n        \"psr-4\": {\n            \"App\\\\Tests\\\\\": \"tests/\"\n        }\n    }\n}\n",
            "Composer package definition",
        ),
        FileTemplate::new(
            "phpunit.xml.dist",
            "",
            "phpunit.xml.dist",
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<phpunit xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"\n         xsi:noNamespaceSchemaLocation=\"vendor/phpunit/phpunit/phpunit.xsd\"\n         bootstrap=\"vendor/autoload.php\"\n         colors=\"true\">\n    <testsuites>\n        <testsuite name=\"default\">\n            <directory>tests</directory>\n        </testsuite>\n    </testsuites>\n    <source>\n        <include>\n            <directory>src</directory>\n        </include>\n    </source>\n</phpunit>\n",
            "PHPUnit configuration",
        ),
        php(
            ".php-cs-fixer.php",
            ".php-cs-fixer.php",
            "\\$finder = (new PhpCsFixer\\Finder())\n    ->in(__DIR__)\n    ->exclude('vendor');\n\nreturn (new PhpCsFixer\\Config())\n    ->setRules([\n        '@PER-CS' => true,\n    ])\n    ->setFinder(\\$finder);\n",
            "PHP CS Fixer configuration",
        ),
        FileTemplate::new(
            "phpstan.neon",
            "neon",
            "phpstan",
            "parameters:\n    level: 6\n    paths:\n        - src\n        - tests\n",
            "PHPStan configuration",
        ),
    ]
}

/// "PHP File Header" and the PHP code templates.
pub fn php_includes() -> Vec<FileTemplate> {
    let code = |name: &str, body: &str, description: &str| {
        FileTemplate::new(name, "php", "", body, description)
    };
    vec![
        code(
            PHP_FILE_HEADER,
            "#if (${COPYRIGHT})\n${COPYRIGHT}\n\n#end\n",
            "Included by #parse(\"PHP File Header.php\") at the top of new PHP files",
        ),
        code(
            "PHP Class Doc Comment",
            "/**\n * Class ${NAME}\n#if (${NAMESPACE}) * @package ${NAMESPACE}\n#end\n */",
            "Doc comment of generated classes",
        ),
        code(
            "PHP Function Doc Comment",
            "/**\n${PARAM_DOC}\n#if (${TYPE_HINT} != \"void\") * @return ${TYPE_HINT}\n#end\n${THROWS_DOC}\n */",
            "Doc comment of generated functions and methods",
        ),
        code(
            "PHP Field Doc Comment",
            "/**\n * @var ${TYPE_HINT}\n */",
            "Doc comment of generated fields",
        ),
        code(
            "PHP Getter Method",
            "public ${STATIC} function ${GET_OR_IS}${NAME}()#if (${RETURN_TYPE}): ${RETURN_TYPE}#end\n{\n#if (${STATIC} == \"static\")\n    return self::\\$${FIELD_NAME};\n#else\n    return \\$this->${FIELD_NAME};\n#end\n}",
            "Body of Generate › Getters",
        ),
        code(
            "PHP Setter Method",
            "public ${STATIC} function set${NAME}(#if (${SCALAR_TYPE_HINT})${SCALAR_TYPE_HINT} #end\\$${PARAM_NAME})#if (${RETURN_TYPE}): ${RETURN_TYPE}#end\n{\n#if (${STATIC} == \"static\")\n    self::\\$${FIELD_NAME} = \\$${PARAM_NAME};\n#else\n    \\$this->${FIELD_NAME} = \\$${PARAM_NAME};\n#end\n}",
            "Body of Generate › Setters",
        ),
        code(
            "PHP Constructor",
            "public function __construct(${PARAM_LIST})\n{\n${BODY}\n}",
            "Body of Generate › Constructor",
        ),
        code(
            "PHP Implemented Method Body",
            "// TODO: Implement ${NAME}() method.",
            "Body of methods created by Implement Methods",
        ),
        code(
            "PHP Overridden Method Body",
            "${RETURN}parent::${NAME}(${PARAM_LIST});",
            "Body of methods created by Override Methods",
        ),
    ]
}

#[cfg(test)]
mod tests {
    use crate::file::{variables, NewFile, TemplateSet, TemplateStore};
    use std::path::PathBuf;

    fn render(name: &str, file: &str, extra: &[(&str, &str)]) -> String {
        let set = TemplateSet::merged(&TemplateStore::default(), None);
        let mut vars = variables(
            &NewFile {
                file_name: file.into(),
                dir: PathBuf::from("src"),
                project_name: "shop".into(),
                user: "jane".into(),
                copyright: None,
            },
            chrono::NaiveDate::from_ymd_opt(2026, 10, 22)
                .unwrap()
                .and_hms_opt(9, 0, 0)
                .unwrap(),
        );
        for (k, v) in extra {
            vars.insert(k.to_string(), v.to_string());
        }
        set.render(set.template(name).unwrap(), &vars)
    }

    #[test]
    fn php_class_with_namespace_parent_and_interfaces() {
        assert_eq!(
            render(
                "PHP Class",
                "OrderService.php",
                &[
                    ("NAMESPACE", "App\\Service"),
                    ("PARENT", "BaseService"),
                    ("INTERFACES", "Countable, \\JsonSerializable"),
                    ("FINAL", "true"),
                ]
            ),
            "<?php\n\nnamespace App\\Service;\n\nfinal class OrderService extends BaseService implements Countable, \\JsonSerializable\n{\n\n}\n"
        );
        assert_eq!(
            render("PHP Class", "Plain.php", &[]),
            "<?php\n\nclass Plain\n{\n\n}\n"
        );
    }

    #[test]
    fn php_enum_interface_trait_and_tests() {
        assert_eq!(
            render(
                "PHP Enum",
                "Suit.php",
                &[("NAMESPACE", "App"), ("BACKED_TYPE", "string")]
            ),
            "<?php\n\nnamespace App;\n\nenum Suit: string\n{\n\n}\n"
        );
        assert!(
            render("PHP Interface", "Repo.php", &[("PARENT", "Countable")])
                .contains("interface Repo extends Countable\n")
        );
        assert!(render("PHP Trait", "Greets.php", &[]).contains("trait Greets\n{"));
        let test = render(
            "PHPUnit Test",
            "CartTest.php",
            &[("NAMESPACE", "App\\Tests")],
        );
        assert!(test.contains("namespace App\\Tests;"), "{test}");
        assert!(test.contains("$this->assertTrue(true);"), "{test}");
        let fixer = render(".php-cs-fixer.php", ".php-cs-fixer.php", &[]);
        assert!(fixer.starts_with("<?php\n\n$finder = "), "{fixer}");
        let composer = render("composer.json", "composer.json", &[]);
        let json: serde_json::Value = serde_json::from_str(&composer).unwrap();
        assert_eq!(json["name"], "jane/shop");
        assert_eq!(json["autoload"]["psr-4"]["App\\"], "src/");
    }

    #[test]
    fn code_templates_render() {
        let set = TemplateSet::merged(&TemplateStore::default(), None);
        let getter = set.include("PHP Getter Method").unwrap();
        let vars = [
            ("STATIC", ""),
            ("GET_OR_IS", "get"),
            ("NAME", "Total"),
            ("RETURN_TYPE", "int"),
            ("FIELD_NAME", "total"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let text = set.render(getter, &vars);
        assert!(text.contains("function getTotal(): int"), "{text}");
        assert!(text.contains("return $this->total;"), "{text}");
    }
}
