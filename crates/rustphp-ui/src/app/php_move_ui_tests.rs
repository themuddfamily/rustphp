use super::*;
use rustphp_semantic::php::MemorySource;
use std::sync::Arc;

#[test]
fn move_entry_selects_declaration_kind_and_parameter_receiver() {
    let text = r#"<?php namespace App;
class Target {}
class Source {
    public static int $count = 1;
    public const FLAG = 2;
    public static function staticWork() {}
    public function instanceWork(Target $target) {}
}
function helper() {}
const GLOBAL_FLAG = 1;
"#;
    let path = Path::new("/project/src/source.php");
    let memory = MemorySource::new();
    memory.insert(path, text);
    let db = PhpDb::new(Arc::new(memory));
    let files = [path.to_path_buf()];
    let roots = [Psr4Root {
        prefix: "App".into(),
        dir: "/project/src".into(),
    }];
    let ws = PhpWorkspace {
        db: &db,
        files: &files,
        roots: &roots,
    };
    for (needle, expected) in [
        ("Source {", Kind::Class),
        ("staticWork(", Kind::Static),
        ("$count", Kind::Static),
        ("FLAG =", Kind::Static),
        ("instanceWork(", Kind::Instance),
        ("helper(", Kind::Global),
        ("GLOBAL_FLAG =", Kind::Global),
    ] {
        let offset = TextSize::new(text.find(needle).unwrap() as u32);
        let (kind, name, file) = defaults(&ws, path, offset).unwrap();
        assert_eq!(kind, expected, "{needle}");
        if kind == Kind::Instance {
            assert_eq!(name, "$target");
        }
        if kind == Kind::Global {
            assert!(file.ends_with(".php"));
            assert_ne!(Path::new(&file), path);
        }
    }
}

#[test]
fn move_entry_suggests_typed_field_when_method_has_no_target_parameter() {
    let text = "<?php class Target {} class Source { public readonly Target $target; public function work() {} }";
    let path = Path::new("/project/source.php");
    let memory = MemorySource::new();
    memory.insert(path, text);
    let db = PhpDb::new(Arc::new(memory));
    let files = [path.to_path_buf()];
    let ws = PhpWorkspace {
        db: &db,
        files: &files,
        roots: &[],
    };
    let offset = TextSize::new(text.find("work(").unwrap() as u32);
    let (kind, name, _) = defaults(&ws, path, offset).unwrap();
    assert_eq!(kind, Kind::Instance);
    assert_eq!(name, "$this->target");
}
