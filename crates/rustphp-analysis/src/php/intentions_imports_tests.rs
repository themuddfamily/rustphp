//! Import intentions: ambiguous candidates, comment-preserving group
//! split / merge and optimize imports.
use super::*;
use rustphp_semantic::php::MemorySource;
use std::sync::Arc;

fn proposals(source: &str, level: (u8, u8)) -> (String, Vec<PhpIntention>) {
    let at = source.find("<|>").unwrap();
    let text = source.replace("<|>", "");
    let files = Arc::new(MemorySource::new());
    let path = Path::new("/project/imports.php");
    files.insert(path, &text);
    files.insert(
        "/project/lib.php",
        "<?php\nnamespace Carbon { class Carbon {} }\nnamespace Illuminate\\Support { class Carbon {} }\nnamespace App\\Models { class User {} class Post {} }\n",
    );
    let db = PhpDb::new(files);
    let options = Options {
        level: Some(level),
        ..Default::default()
    };
    let candidates = |short: &str| -> Vec<String> {
        match short {
            "Carbon" => vec![
                "Carbon\\Carbon".into(),
                "Illuminate\\Support\\Carbon".into(),
            ],
            _ => Vec::new(),
        }
    };
    let actions = intentions_at(&db, path, TextSize::from(at as u32), &options, &candidates);
    (text, actions)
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

#[test]
fn ambiguous_class_offers_one_import_per_candidate_for_the_chooser() {
    let (_, actions) = proposals("<?php\nnamespace App;\n\n$d = new Car<|>bon();\n", (8, 2));
    let imports: Vec<&str> = actions
        .iter()
        .map(|a| a.title.as_str())
        .filter(|t| t.starts_with("Import class '") && !t.contains(" as '"))
        .collect();
    assert_eq!(
        imports,
        [
            "Import class 'Carbon\\Carbon'",
            "Import class 'Illuminate\\Support\\Carbon'"
        ]
    );
    assert_eq!(
        apply(
            "<?php\nnamespace App;\n\n$d = new Car<|>bon();\n",
            (8, 2),
            "Import class 'Illuminate\\Support\\Carbon'"
        ),
        "<?php\nnamespace App;\n\nuse Illuminate\\Support\\Carbon;\n\n$d = new Carbon();\n"
    );
}

#[test]
fn split_group_use_keeps_clause_comments() {
    let source = "<?php\nnamespace App;\n\nuse App\\Models\\{\n    // the account\n    User, // trailing\n    Post as P,\n    function helper\n};\n\nnew User(); new P(); helper();\n";
    assert_eq!(
        apply(&source.replace("Models\\{", "Models\\<|>{"), (8, 2), "Split into separate 'use' statements"),
        "<?php\nnamespace App;\n\n// the account\nuse App\\Models\\User; // trailing\nuse App\\Models\\Post as P;\nuse function App\\Models\\helper;\n\nnew User(); new P(); helper();\n"
    );
}

#[test]
fn group_use_with_comments_is_written_one_clause_per_line() {
    let source = "<?php\nnamespace App;\n\nuse App\\Models\\U<|>ser; // account\nuse Other\\Thing;\n// posts\nuse App\\Models\\Post as P;\n\nnew User(); new P(); new Thing();\n";
    assert_eq!(
        apply(source, (8, 2), "Group 'use' statements of 'App\\Models'"),
        "<?php\nnamespace App;\n\nuse App\\Models\\{\n    User, // account\n    // posts\n    Post as P,\n};\nuse Other\\Thing;\n\nnew User(); new P(); new Thing();\n"
    );
    // Before PHP 7.2 a group use has no trailing comma.
    assert!(
        apply(source, (7, 1), "Group 'use' statements of 'App\\Models'")
            .contains("    Post as P\n};")
    );
    // Without comments the group stays on one line.
    assert_eq!(
        apply(
            "<?php\nnamespace App;\n\nuse App\\Models\\U<|>ser;\nuse App\\Models\\Post as P;\n\nnew User(); new P();\n",
            (8, 2),
            "Group 'use' statements of 'App\\Models'"
        ),
        "<?php\nnamespace App;\n\nuse App\\Models\\{User, Post as P};\n\nnew User(); new P();\n"
    );
}

#[test]
fn optimize_imports_sorts_statements_with_their_comments() {
    let source = "<?php\nnamespace App;\n\nuse Zed\\Last; // z\n// first\nuse Alpha\\First;\nuse Mid\\Unused;\n\nnew Last(); new First();\n";
    assert_eq!(
        apply(&source.replace("Zed\\Last", "Zed\\<|>Last"), (8, 2), "Optimize imports"),
        "<?php\nnamespace App;\n\n// first\nuse Alpha\\First;\nuse Zed\\Last; // z\n\nnew Last(); new First();\n"
    );
}
