//! Go to Test / Go to Subject for PHP classes and their PHPUnit/Pest tests
//! (PSR-4 mirroring from `composer.json`), and the Create Test generator.
use std::path::{Path, PathBuf};

/// A PSR-4 root: namespace prefix (`App\`) and directory (absolute).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Psr4Root {
    pub prefix: String,
    pub dir: PathBuf,
    pub dev: bool,
}

/// `autoload.psr-4` and `autoload-dev.psr-4` roots of `composer.json`.
pub fn psr4_roots(root: &Path) -> Vec<Psr4Root> {
    let text = std::fs::read_to_string(root.join("composer.json")).unwrap_or_default();
    let manifest: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    let mut roots = Vec::new();
    for (section, dev) in [("autoload", false), ("autoload-dev", true)] {
        let Some(map) = manifest[section]["psr-4"].as_object() else {
            continue;
        };
        for (prefix, dirs) in map {
            let dirs: Vec<&str> = match dirs {
                serde_json::Value::String(dir) => vec![dir.as_str()],
                serde_json::Value::Array(list) => list.iter().filter_map(|d| d.as_str()).collect(),
                _ => Vec::new(),
            };
            for dir in dirs {
                roots.push(Psr4Root {
                    prefix: prefix.trim_end_matches('\\').to_string(),
                    dir: root.join(dir.trim_end_matches('/')),
                    dev,
                });
            }
        }
    }
    roots
}

/// The test directories: `autoload-dev` roots, else `tests/` / `test/`.
pub fn test_roots(root: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = psr4_roots(root)
        .into_iter()
        .filter(|r| r.dev && r.dir.is_dir())
        .map(|r| r.dir)
        .collect();
    for name in ["tests", "test", "spec"] {
        let dir = root.join(name);
        if dir.is_dir() && !dirs.iter().any(|d| d == &dir) {
            dirs.push(dir);
        }
    }
    dirs
}

/// Is `path` a PHP test (`*Test.php` or under a test root)?
pub fn is_php_test(root: &Path, path: &Path) -> bool {
    super::is_php_test_file(path) || test_roots(root).iter().any(|dir| path.starts_with(dir))
}

fn php_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let walker = ignore::WalkBuilder::new(dir)
        .hidden(true)
        .filter_entry(|e| !matches!(e.file_name().to_str(), Some("vendor" | "node_modules")))
        .build();
    for entry in walker.flatten() {
        if entry.path().extension().is_some_and(|e| e == "php") {
            out.push(entry.path().to_path_buf());
        }
    }
    out
}

/// The subject's sub-namespace path (`Foo/` for `src/Foo/Bar.php` under `src/`).
fn sub_path(root: &Path, path: &Path) -> PathBuf {
    for r in psr4_roots(root).into_iter().filter(|r| !r.dev) {
        if let Ok(rel) = path.strip_prefix(&r.dir) {
            return rel.parent().map(Path::to_path_buf).unwrap_or_default();
        }
    }
    path.strip_prefix(root)
        .ok()
        .and_then(|rel| {
            let mut components = rel.components();
            components.next(); // `src`, `app`, `lib`
            components.as_path().parent().map(Path::to_path_buf)
        })
        .unwrap_or_default()
}

/// Test files of a class file, best (PSR-4 mirrored, e.g. `tests/Unit/Foo/BarTest.php`) first.
pub fn test_candidates(root: &Path, path: &Path) -> Vec<PathBuf> {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    if stem.is_empty() {
        return Vec::new();
    }
    let names = [
        format!("{stem}Test.php"),
        format!("{stem}Tests.php"),
        format!("{stem}Cest.php"),
        format!("{stem}Spec.php"),
    ];
    let sub = sub_path(root, path);
    let mut found: Vec<(usize, PathBuf)> = Vec::new();
    for dir in test_roots(root) {
        for file in php_files(&dir) {
            let Some(name) = file.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if names.iter().any(|n| n == name) {
                let mirrored = file.parent().is_some_and(|parent| parent.ends_with(&sub));
                found.push((usize::from(!mirrored), file));
            }
        }
    }
    found.sort();
    found.dedup_by(|a, b| a.1 == b.1);
    found.into_iter().map(|(_, file)| file).collect()
}

/// Class files a test file tests (`BarTest.php` → `Bar.php`), mirrored first.
pub fn subject_candidates(root: &Path, path: &Path) -> Vec<PathBuf> {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let Some(subject) = stem
        .strip_suffix("Tests")
        .or_else(|| stem.strip_suffix("Test"))
        .or_else(|| stem.strip_suffix("Cest"))
        .or_else(|| stem.strip_suffix("Spec"))
        .filter(|s| !s.is_empty())
    else {
        return Vec::new();
    };
    let name = format!("{subject}.php");
    // tests/Unit/Foo/BarTest.php → Foo/ (below the first directory of the test root).
    let test_sub: PathBuf = test_roots(root)
        .iter()
        .find_map(|dir| path.strip_prefix(dir).ok())
        .and_then(|rel| rel.parent())
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let mut dirs: Vec<PathBuf> = psr4_roots(root)
        .into_iter()
        .filter(|r| !r.dev)
        .map(|r| r.dir)
        .collect();
    if dirs.is_empty() {
        dirs = ["src", "app", "lib"]
            .iter()
            .map(|d| root.join(d))
            .filter(|d| d.is_dir())
            .collect();
    }
    let mut found: Vec<(usize, PathBuf)> = Vec::new();
    for dir in dirs {
        for file in php_files(&dir) {
            if file.file_name().and_then(|n| n.to_str()) == Some(name.as_str()) {
                let rel = file
                    .strip_prefix(&dir)
                    .ok()
                    .and_then(Path::parent)
                    .map(Path::to_path_buf)
                    .unwrap_or_default();
                let mirrored = test_sub.ends_with(&rel);
                found.push((usize::from(!mirrored), file));
            }
        }
    }
    found.sort();
    found.into_iter().map(|(_, file)| file).collect()
}

/// Flavour of a generated test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestFlavour {
    PhpUnit,
    Pest,
    /// Codeception Cest (`FooCest` with `UnitTester $I` methods).
    Cest,
    /// PHPSpec (`spec\App\FooSpec extends ObjectBehavior`, `it_*` examples).
    Spec,
}

/// What the Create Test dialog generates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewTest {
    pub flavour: TestFlavour,
    /// Test class name (`BarTest`).
    pub class: String,
    pub namespace: String,
    /// Directory of the new file.
    pub directory: PathBuf,
    /// Superclass (`PHPUnit\Framework\TestCase`).
    pub superclass: String,
    /// Fully-qualified subject class (`App\Foo\Bar`), if any.
    pub subject: String,
    /// Subject methods to generate tests for.
    pub methods: Vec<String>,
    pub set_up: bool,
    pub tear_down: bool,
}

impl TestFlavour {
    /// The flavour a project's installed frameworks suggest: PHPUnit or Pest
    /// when present, else a Cest for Codeception-only and a spec for
    /// PHPSpec-only projects.
    pub fn default_for(root: &Path) -> Self {
        let installed = super::detect_php_frameworks(root);
        if installed.contains(&crate::Framework::Pest) {
            TestFlavour::Pest
        } else if installed.contains(&crate::Framework::PhpUnit) {
            TestFlavour::PhpUnit
        } else if installed.contains(&crate::Framework::Codeception) {
            TestFlavour::Cest
        } else if installed.contains(&crate::Framework::PhpSpec) {
            TestFlavour::Spec
        } else {
            TestFlavour::PhpUnit
        }
    }
}

impl NewTest {
    /// Defaults for a subject file: PSR-4 mirrored directory and namespace.
    pub fn for_subject(root: &Path, subject: &Path, source: &str, flavour: TestFlavour) -> Self {
        let stem = subject
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Subject")
            .to_string();
        let namespace = source
            .lines()
            .find_map(|line| line.trim().strip_prefix("namespace "))
            .map(|ns| ns.trim().trim_end_matches(';').trim().to_string())
            .unwrap_or_default();
        let sub = sub_path(root, subject);
        let roots = psr4_roots(root);
        let dev = roots.iter().find(|r| r.dev);
        let (test_dir, test_prefix) = match dev {
            Some(r) => (r.dir.clone(), r.prefix.clone()),
            None => (root.join("tests"), "Tests".to_string()),
        };
        // `Tests\Unit` when a `tests/Unit` suite exists.
        let (test_dir, test_prefix) = if test_dir.join("Unit").is_dir() {
            (test_dir.join("Unit"), format!("{test_prefix}\\Unit"))
        } else {
            (test_dir, test_prefix)
        };
        let sub_ns = sub
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("\\");
        let test_namespace = if sub_ns.is_empty() {
            test_prefix
        } else {
            format!("{test_prefix}\\{sub_ns}")
        };
        let methods = public_methods(source);
        // PHPSpec mirrors the subject's namespace under `spec/` (`spec\App\FooSpec`).
        let directory = if flavour == TestFlavour::Spec {
            root.join("spec").join(namespace.replace('\\', "/"))
        } else {
            test_dir.join(sub)
        };
        Self {
            flavour,
            class: format!("{stem}Test"),
            namespace: test_namespace,
            directory,
            superclass: "PHPUnit\\Framework\\TestCase".into(),
            subject: if namespace.is_empty() {
                stem
            } else {
                format!("{namespace}\\{stem}")
            },
            methods,
            set_up: false,
            tear_down: false,
        }
    }

    pub fn file(&self) -> PathBuf {
        let name = match self.flavour {
            TestFlavour::Cest => self.class.trim_end_matches("Test").to_string() + "Cest",
            TestFlavour::Spec => {
                self.subject
                    .rsplit('\\')
                    .next()
                    .unwrap_or(&self.subject)
                    .to_string()
                    + "Spec"
            }
            _ => self.class.clone(),
        };
        self.directory.join(format!("{name}.php"))
    }

    /// The generated source.
    pub fn source(&self) -> String {
        let ucfirst = |name: &str| {
            let mut chars = name.chars();
            chars
                .next()
                .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
                .unwrap_or_default()
        };
        match self.flavour {
            TestFlavour::PhpUnit => {
                let mut out = String::from("<?php\n\ndeclare(strict_types=1);\n\n");
                if !self.namespace.is_empty() {
                    out.push_str(&format!("namespace {};\n\n", self.namespace));
                }
                let base = self.superclass.trim_start_matches('\\');
                let base_short = base.rsplit('\\').next().unwrap_or(base);
                if !self.subject.is_empty() && self.subject.contains('\\') {
                    out.push_str(&format!("use {};\n", self.subject));
                }
                if base.contains('\\') {
                    out.push_str(&format!("use {base};\n"));
                }
                out.push('\n');
                out.push_str(&format!(
                    "final class {} extends {base_short}\n{{\n",
                    self.class
                ));
                let mut members: Vec<String> = Vec::new();
                if self.set_up {
                    members.push("    protected function setUp(): void\n    {\n        parent::setUp();\n    }\n".into());
                }
                if self.tear_down {
                    members.push("    protected function tearDown(): void\n    {\n        parent::tearDown();\n    }\n".into());
                }
                for method in &self.methods {
                    members.push(format!(
                        "    public function test{}(): void\n    {{\n        $this->markTestIncomplete('Not implemented yet.');\n    }}\n",
                        ucfirst(method)
                    ));
                }
                out.push_str(&members.join("\n"));
                out.push_str("}\n");
                out
            }
            TestFlavour::Cest => {
                let class = self.class.trim_end_matches("Test").to_string() + "Cest";
                let mut out = String::from("<?php\n\ndeclare(strict_types=1);\n\n");
                if !self.namespace.is_empty() {
                    out.push_str(&format!("namespace {};\n\n", self.namespace));
                }
                if self.subject.contains('\\') {
                    out.push_str(&format!("use {};\n", self.subject));
                }
                out.push_str("use Tests\\Support\\UnitTester;\n\n");
                out.push_str(&format!("final class {class}\n{{\n"));
                let mut members: Vec<String> = Vec::new();
                if self.set_up {
                    members.push(
                        "    public function _before(UnitTester $I): void\n    {\n    }\n".into(),
                    );
                }
                for method in &self.methods {
                    members.push(format!(
                        "    public function {method}Works(UnitTester $I): void\n    {{\n        $I->markTestIncomplete('Not implemented yet.');\n    }}\n"
                    ));
                }
                if members.is_empty() {
                    members.push(
                        "    public function works(UnitTester $I): void\n    {\n    }\n".into(),
                    );
                }
                out.push_str(&members.join("\n"));
                out.push_str("}\n");
                out
            }
            TestFlavour::Spec => {
                let short = self
                    .subject
                    .rsplit('\\')
                    .next()
                    .unwrap_or(&self.subject)
                    .to_string();
                let namespace = format!(
                    "spec\\{}",
                    self.subject
                        .rsplit_once('\\')
                        .map(|(ns, _)| ns)
                        .unwrap_or("")
                );
                let mut out = format!(
                    "<?php\n\nnamespace {};\n\nuse {};\nuse PhpSpec\\ObjectBehavior;\n\nclass {short}Spec extends ObjectBehavior\n{{\n    function it_is_initializable()\n    {{\n        $this->shouldHaveType({short}::class);\n    }}\n",
                    namespace.trim_end_matches('\\'),
                    self.subject
                );
                for method in &self.methods {
                    let snake: String = method
                        .chars()
                        .flat_map(|c| {
                            if c.is_uppercase() {
                                vec!['_', c.to_ascii_lowercase()]
                            } else {
                                vec![c]
                            }
                        })
                        .collect();
                    out.push_str(&format!("\n    function it_{snake}()\n    {{\n    }}\n"));
                }
                out.push_str("}\n");
                out
            }
            TestFlavour::Pest => {
                let mut out = String::from("<?php\n\n");
                if !self.subject.is_empty() && self.subject.contains('\\') {
                    out.push_str(&format!("use {};\n\n", self.subject));
                }
                if self.set_up {
                    out.push_str("beforeEach(function () {\n    //\n});\n\n");
                }
                if self.tear_down {
                    out.push_str("afterEach(function () {\n    //\n});\n\n");
                }
                if self.methods.is_empty() {
                    out.push_str(
                        "it('works', function () {\n    expect(true)->toBeTrue();\n})->todo();\n",
                    );
                }
                for method in &self.methods {
                    out.push_str(&format!(
                        "it('{method}', function () {{\n    //\n}})->todo();\n\n"
                    ));
                }
                out.trim_end().to_string() + "\n"
            }
        }
    }
}

/// Public, non-magic methods of the first class in `source`.
pub fn public_methods(source: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in source.lines() {
        let line = line.trim();
        let Some(rest) = line
            .strip_prefix("public function ")
            .or_else(|| line.strip_prefix("public static function "))
            .or_else(|| line.strip_prefix("final public function "))
        else {
            continue;
        };
        let name: String = rest
            .trim_start_matches('&')
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        if !name.is_empty() && !name.starts_with("__") && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}
