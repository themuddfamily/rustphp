//! Types & declarations: property nullability / visibility, constant
//! visibility, non-static, enum match arms, PHPDoc → native with level
//! guards and tag removal.
use super::*;
use rustphp_semantic::php::MemorySource;
use std::sync::Arc;

fn proposals(source: &str, level: (u8, u8)) -> (String, Vec<PhpIntention>) {
    let at = source.find("<|>").unwrap();
    let text = source.replace("<|>", "");
    let files = Arc::new(MemorySource::new());
    let path = Path::new("/project/decl.php");
    files.insert(path, &text);
    let db = PhpDb::new(files);
    let options = Options {
        level: Some(level),
        ..Default::default()
    };
    let actions = intentions_at(&db, path, TextSize::from(at as u32), &options, &|_| {
        Vec::new()
    });
    (text, actions)
}
fn titles(source: &str, level: (u8, u8)) -> Vec<String> {
    proposals(source, level)
        .1
        .into_iter()
        .map(|a| a.title)
        .collect()
}
fn apply(source: &str, level: (u8, u8), title: &str) -> String {
    let (text, actions) = proposals(source, level);
    let action = actions
        .iter()
        .find(|a| a.title == title)
        .unwrap_or_else(|| {
            panic!(
                "missing {title}: {:?}",
                actions.iter().map(|a| &a.title).collect::<Vec<_>>()
            )
        });
    let result = rustphp_syntax::printer::apply_text_edits(&text, &action.edits).unwrap();
    assert!(
        rustphp_syntax::php::parse(&result).errors().is_empty(),
        "{result}"
    );
    result
}
fn absent(source: &str, level: (u8, u8), title: &str) {
    let found = titles(source, level);
    assert!(
        !found.iter().any(|t| t == title),
        "{title} offered: {found:?}"
    );
}

#[test]
fn property_nullable_and_visibility() {
    let src = "<?php\nclass A {\n    private int $co<|>unt = 0;\n}\n";
    assert_eq!(
        apply(src, (8, 2), "Make '$count' nullable"),
        "<?php\nclass A {\n    private ?int $count = 0;\n}\n"
    );
    assert_eq!(
        apply(src, (8, 2), "Make '$count' public"),
        "<?php\nclass A {\n    public int $count = 0;\n}\n"
    );
    absent(src, (8, 2), "Make '$count' private");
    absent(src, (7, 3), "Make '$count' nullable");
    // Union property: `|null` needs 8.0.
    let union = "<?php\nclass A {\n    public int|string $v<|>;\n}\n";
    assert!(apply(union, (8, 0), "Make '$v' nullable").contains("int|string|null $v"));
    absent(
        "<?php\nclass A {\n    public ?int $v<|>;\n}\n",
        (8, 2),
        "Make '$v' nullable",
    );
    assert_eq!(
        apply(
            "<?php\nclass A {\n    var $le<|>gacy;\n}\n",
            (8, 2),
            "Make '$legacy' protected"
        ),
        "<?php\nclass A {\n    protected $legacy;\n}\n"
    );
}

#[test]
fn constant_visibility_needs_php71_and_no_interface() {
    let src = "<?php\nclass A {\n    const LI<|>MIT = 3;\n}\n";
    assert_eq!(
        apply(src, (8, 2), "Make 'LIMIT' private"),
        "<?php\nclass A {\n    private const LIMIT = 3;\n}\n"
    );
    absent(src, (8, 2), "Make 'LIMIT' public");
    absent(src, (7, 0), "Make 'LIMIT' private");
    absent(
        "<?php\ninterface I {\n    const LI<|>MIT = 3;\n}\n",
        (8, 2),
        "Make 'LIMIT' private",
    );
    assert_eq!(
        apply(
            "<?php\nclass A {\n    protected const LI<|>MIT = 3;\n}\n",
            (8, 2),
            "Make 'LIMIT' public"
        ),
        "<?php\nclass A {\n    public const LIMIT = 3;\n}\n"
    );
}

#[test]
fn make_non_static_only_without_static_call_sites() {
    assert_eq!(
        apply(
            "<?php\nclass A {\n    public static function ru<|>n() { return 1; }\n}\n",
            (8, 2),
            "Make 'run' non-static"
        ),
        "<?php\nclass A {\n    public function run() { return 1; }\n}\n"
    );
    absent(
        "<?php\nclass A {\n    public static function ru<|>n() { return 1; }\n}\nA::run();\n",
        (8, 2),
        "Make 'run' non-static",
    );
    absent(
        "<?php\nclass A {\n    public static function ru<|>n() { return static::make(); }\n}\n",
        (8, 2),
        "Make 'run' non-static",
    );
}

#[test]
fn enum_match_arms_are_added_for_uncovered_cases_only() {
    let src = "<?php\nenum Suit { case Hearts; case Spades; case Clubs; }\nfunction f(Suit $s) {\n    return ma<|>tch ($s) {\n        Suit::Hearts => 1,\n    };\n}\n";
    assert_eq!(
        apply(src, (8, 2), "Add missing enum match arms"),
        "<?php\nenum Suit { case Hearts; case Spades; case Clubs; }\nfunction f(Suit $s) {\n    return match ($s) {\n        Suit::Hearts => 1,\n        Suit::Spades => null,\n        Suit::Clubs => null,\n    };\n}\n"
    );
    // Without a trailing comma, one is added first; multiple labels per arm count.
    assert_eq!(
        apply(
            "<?php\nenum Suit { case Hearts; case Spades; case Clubs; }\nfunction f(Suit $s) {\n    return ma<|>tch ($s) {\n        Suit::Hearts, Suit::Clubs => 1\n    };\n}\n",
            (8, 2),
            "Add missing enum match arms"
        ),
        "<?php\nenum Suit { case Hearts; case Spades; case Clubs; }\nfunction f(Suit $s) {\n    return match ($s) {\n        Suit::Hearts, Suit::Clubs => 1,\n        Suit::Spades => null,\n    };\n}\n"
    );
    absent(
        "<?php\nenum Suit { case Hearts; case Spades; }\nfunction f(Suit $s) {\n    return ma<|>tch ($s) {\n        Suit::Hearts => 1,\n        default => 2,\n    };\n}\n",
        (8, 2),
        "Add missing enum match arms",
    );
    absent(
        "<?php\nenum Suit { case Hearts; case Spades; }\nfunction f(Suit $s) {\n    return ma<|>tch ($s) {\n        Suit::Hearts, Suit::Spades => 1,\n    };\n}\n",
        (8, 2),
        "Add missing enum match arms",
    );
    absent(
        "<?php\nfunction f(int $s) {\n    return ma<|>tch ($s) {\n        1 => 1,\n    };\n}\n",
        (8, 2),
        "Add missing enum match arms",
    );
}

#[test]
fn phpdoc_native_types_respect_the_language_level() {
    let union = "<?php\nclass A {\n    /** @var int|string */\n    public $v<|>;\n}\n";
    assert!(
        titles(union, (8, 0)).contains(&"Add declared type 'int|string' from PHPDoc".to_string())
    );
    absent(union, (7, 4), "Add declared type 'int|string' from PHPDoc");
    let nullable = "<?php\nclass A {\n    /** @var int|null */\n    public $v<|>;\n}\n";
    assert!(titles(nullable, (7, 4)).contains(&"Add declared type '?int' from PHPDoc".to_string()));
    let mixed = "<?php\n/** @return mixed */\nfunction f<|>() { return 1; }\n";
    absent(
        mixed,
        (7, 4),
        "Add declared return type 'mixed' from PHPDoc",
    );
    assert!(
        titles(mixed, (8, 0)).contains(&"Add declared return type 'mixed' from PHPDoc".to_string())
    );
    absent(
        "<?php\n/** @param void $x */\nfunction f($x<|>) {}\n",
        (8, 2),
        "Add declared type 'void' from PHPDoc",
    );
    let never = "<?php\n/** @return never */\nfunction f<|>() { throw new \\Exception(); }\n";
    absent(
        never,
        (8, 0),
        "Add declared return type 'never' from PHPDoc",
    );
    assert!(
        titles(never, (8, 1)).contains(&"Add declared return type 'never' from PHPDoc".to_string())
    );
}

#[test]
fn phpdoc_tag_is_removed_with_the_native_type_when_it_adds_nothing() {
    assert_eq!(
        apply(
            "<?php\nclass A {\n    /** @var int */\n    public $v<|>;\n}\n",
            (8, 2),
            "Add declared type 'int' from PHPDoc and remove the tag"
        ),
        "<?php\nclass A {\n    public int $v;\n}\n"
    );
    assert_eq!(
        apply(
            "<?php\nclass A {\n    /**\n     * The value.\n     *\n     * @var int\n     */\n    public $v<|>;\n}\n",
            (8, 2),
            "Add declared type 'int' from PHPDoc and remove the tag"
        ),
        "<?php\nclass A {\n    /**\n     * The value.\n     *\n     */\n    public int $v;\n}\n"
    );
    // A description keeps the tag.
    absent(
        "<?php\nclass A {\n    /** @var int the count */\n    public $v<|>;\n}\n",
        (8, 2),
        "Add declared type 'int' from PHPDoc and remove the tag",
    );
    assert_eq!(
        apply(
            "<?php\n/**\n * @param string $name\n * @return int\n */\nfunction f<|>($name) { return 1; }\n",
            (8, 2),
            "Add declared return type 'int' from PHPDoc and remove the tag"
        ),
        "<?php\n/**\n * @param string $name\n */\nfunction f($name): int { return 1; }\n"
    );
}

#[test]
fn inferred_property_type_is_offered_beside_a_non_native_var_tag() {
    let src = "<?php\nclass A {\n    /** @var int[] */\n    private $it<|>ems = [];\n}\n";
    assert_eq!(
        apply(src, (8, 2), "Add declared property type 'array' (inferred)"),
        "<?php\nclass A {\n    /** @var int[] */\n    private array $items = [];\n}\n"
    );
}

#[test]
fn override_attribute_needs_php83() {
    let src = "<?php\nclass P { public function run() {} }\nclass C extends P { public function ru<|>n() {} }\n";
    absent(src, (8, 2), "Add #[\\Override]");
    assert!(titles(src, (8, 3)).contains(&"Add #[\\Override]".to_string()));
}

#[test]
fn debug_enum_match() {
    let text = "<?php\nenum Suit { case Hearts; case Spades; }\nfunction f(Suit $s) {\n    return match ($s) {\n        Suit::Hearts => 1,\n    };\n}\n";
    let files = Arc::new(MemorySource::new());
    let path = Path::new("/project/decl.php");
    files.insert(path, text);
    let db = PhpDb::new(files);
    let class = db.class("Suit");
    eprintln!("class: {:?}", class.as_ref().map(|c| (c.kind, c.constants.iter().map(|k| (k.name.clone(), k.is_case)).collect::<Vec<_>>())));
    let parse = db.parse(path).unwrap();
    let root = parse.syntax_node();
    for m in root.descendants().filter_map(ast::MatchExpr::cast) {
        eprintln!("subject: {:?}", m.subject().map(|s| kind(s.syntax())));
        for arm in m.arms() {
            eprintln!("arm default={} exprs={:?}", arm.is_default(), arm.exprs().iter().map(|e| kind(e.syntax())).collect::<Vec<_>>());
            for e in arm.exprs() {
                if let Expr::ClassConstFetch(f) = e {
                    eprintln!("  class={:?} name={:?}", f.class().map(|c| (kind(&c), c.text().to_string())), f.name().map(|n| n.name()));
                }
            }
        }
    }
    let options = Options { level: Some((8, 2)), ..Default::default() };
    let at = text.find("match").unwrap();
    let actions = intentions_at(&db, path, TextSize::from(at as u32), &options, &|_| Vec::new());
    eprintln!("titles {:?}", actions.iter().map(|a| &a.title).collect::<Vec<_>>());
    panic!("debug");
}
