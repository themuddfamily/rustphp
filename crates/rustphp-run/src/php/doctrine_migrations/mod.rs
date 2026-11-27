//! Explicit Doctrine Migrations workflows on the common PHP Run path. Discovery
//! is static: no configuration include, console probe, connection or DB query.
mod config;
#[cfg(test)]
mod tests;
use rustphp_core::{CancellationToken, TextRange};
use rustphp_project::RunConfig;
use rustphp_syntax::php::{tokenize, PhpTokenKind as T};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flavor {
    Symfony,
    Standalone,
}
#[derive(Clone, Debug)]
pub struct Migration {
    pub class: String,
    pub path: PathBuf,
    pub range: TextRange,
}
#[derive(Clone, Debug)]
pub struct Inventory {
    pub root: PathBuf,
    pub script: PathBuf,
    pub flavor: Flavor,
    pub config: Option<PathBuf>,
    pub paths: BTreeMap<String, PathBuf>,
    pub migrations: Vec<Migration>,
    pub warnings: Vec<String>,
    pub unsaved: bool,
    stamps: BTreeMap<PathBuf, Option<(u64, std::time::SystemTime)>>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Generate,
    Diff,
    Status,
    Migrate {
        version: String,
        dry_run: bool,
    },
    Execute {
        class: String,
        down: bool,
        dry_run: bool,
    },
}
pub type Overlays = BTreeMap<PathBuf, String>;
fn check(cancel: &CancellationToken) -> Result<(), String> {
    cancel.check().map_err(|e| e.to_string())
}
/// The canonical path in the ordinary spelling (`C:\x`, not the Windows verbatim `\\?\C:\x`):
/// it is shown to the user and passed to PHP.
fn canonical(path: &Path) -> Result<PathBuf, String> {
    path.canonicalize()
        .map(rustphp_core::vfs::without_verbatim_prefix)
        .map_err(|e| e.to_string())
}
fn read(path: &Path, overlays: &Overlays) -> Result<String, String> {
    if let Some(text) = overlays.get(path) {
        if text.len() > 512 * 1024 {
            return Err("Migration source exceeds 512 KiB".into());
        }
        return Ok(text.clone());
    }
    let size = std::fs::metadata(path)
        .map_err(|e| format!("{}: {e}", path.display()))?
        .len();
    if size > 512 * 1024 {
        return Err(format!("{} exceeds 512 KiB", path.display()));
    }
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}
/// A bounded project-contained source snapshot. External/symlink roots are not
/// traversed and produce explicit warnings, never an apparently complete list.
pub fn discover(
    root: &Path,
    console: Option<&Path>,
    overlays: &Overlays,
    cancel: &CancellationToken,
) -> Result<Inventory, String> {
    check(cancel)?;
    let root = canonical(root)?;
    // Editor overlays are keyed by the paths the editor uses; compare them in the
    // canonical spelling of the scanned files (symlinked or, on Windows, 8.3 short roots).
    let overlays: &Overlays = &overlays
        .iter()
        .map(|(path, text)| (rustphp_core::vfs::normalize_path(path), text.clone()))
        .collect();
    let mut stamps = BTreeMap::new();
    for relative in [
        "composer.json",
        "migrations.php",
        "migrations.yaml",
        "migrations.yml",
        "migrations.xml",
        "migrations.json",
        "config/packages/doctrine_migrations.yaml",
        "config/packages/doctrine_migrations.yml",
        "config/packages/doctrine_migrations.xml",
        "config/packages/doctrine_migrations.php",
    ] {
        let p = root.join(relative);
        stamps.insert(p.clone(), stamp(&p));
    }
    let config::Loaded {
        paths,
        configuration: config,
        symfony,
        mut warnings,
        classes: explicit,
        bin_dir,
        configured_namespaces,
    } = config::load(&root, overlays)?;
    let unsaved = overlays.keys().any(|p| {
        Some(p) == config.as_ref()
            || p == &root.join("composer.json")
            || paths.values().any(|dir| p.starts_with(dir))
    });
    if unsaved {
        warnings.push(
            "Save migration/configuration changes and refresh before running the console".into(),
        );
    }
    let flavor = if symfony {
        Flavor::Symfony
    } else {
        Flavor::Standalone
    };
    let script = if symfony {
        console
            .map(|p| {
                if p.is_absolute() {
                    p.to_path_buf()
                } else {
                    root.join(p)
                }
            })
            .unwrap_or_else(|| root.join("bin/console"))
    } else {
        bin_dir.join("doctrine-migrations")
    };
    stamps.insert(script.clone(), stamp(&script));
    if !script.is_file() {
        warnings.push(format!("Console script not found: {}", script.display()));
    }
    let mut files = BTreeSet::new();
    let mut visited = BTreeSet::new();
    let mut stack: Vec<_> = paths.values().cloned().collect();
    let mut entries = 0usize;
    while let Some(path) = stack.pop() {
        check(cancel)?;
        entries += 1;
        if entries > 20000 {
            return Err("Migration inventory exceeds 20,000 entries".into());
        }
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) => {
                warnings.push(format!("{}: {e}", path.display()));
                continue;
            }
        };
        if metadata.file_type().is_symlink() {
            warnings.push(format!("Migration symlink not scanned: {}", path.display()));
            continue;
        }
        let canonical = canonical(&path)?;
        if !canonical.starts_with(&root) {
            warnings.push(format!(
                "Migration path outside project not scanned: {}",
                path.display()
            ));
            continue;
        }
        stamps.insert(path.clone(), stamp(&path));
        if metadata.is_dir() {
            if !visited.insert(canonical) {
                continue;
            }
            for entry in std::fs::read_dir(&path).map_err(|e| e.to_string())? {
                stack.push(entry.map_err(|e| e.to_string())?.path());
            }
        } else if metadata.is_file() && path.extension().is_some_and(|e| e == "php") {
            files.insert(path);
            if files.len() > 4096 {
                return Err("Migration inventory exceeds 4,096 PHP files".into());
            }
        }
    }
    for path in overlays.keys() {
        if path.extension().is_some_and(|e| e == "php")
            && path.starts_with(&root)
            && paths.values().any(|dir| path.starts_with(dir))
        {
            files.insert(path.clone());
            if files.len() > 4096 {
                return Err("Migration inventory exceeds 4,096 PHP files".into());
            }
        }
    }
    let mut classes = Vec::new();
    let mut bytes = 0;
    for path in files {
        check(cancel)?;
        let before = stamp(&path);
        let text = read(&path, overlays)?;
        if stamp(&path) != before {
            return Err("Migration source changed during discovery; refresh".into());
        }
        stamps.insert(path.clone(), before);
        bytes += text.len();
        if bytes > 16 * 1024 * 1024 {
            return Err("Migration sources exceed 16 MiB".into());
        }
        if !rustphp_syntax::php::parse(&text).errors().is_empty() {
            return Err(format!(
                "Migration source has syntax errors: {}",
                path.display()
            ));
        }
        classes.extend(classes_in(&path, &text));
    }
    let mut known = BTreeSet::from(["doctrine\\migrations\\abstractmigration".to_string()]);
    for _ in 0..64 {
        check(cancel)?;
        let before = known.len();
        for (migration, parent, _) in &classes {
            if known.contains(&parent.to_ascii_lowercase()) {
                known.insert(migration.class.to_ascii_lowercase());
            }
        }
        if known.len() == before {
            break;
        }
    }
    for (migration, parent, _) in &classes {
        if !known.contains(&migration.class.to_ascii_lowercase()) {
            warnings.push(format!(
                "Cannot prove migration inheritance for {} (parent {parent})",
                migration.class
            ));
        }
    }
    let mut migrations: Vec<_> = classes
        .into_iter()
        .filter(|(m, _, abstract_)| {
            !*abstract_
                && known.contains(&m.class.to_ascii_lowercase())
                && (explicit.iter().any(|c| c == &m.class)
                    || configured_namespaces
                        .iter()
                        .any(|ns| m.class.starts_with(&format!("{}\\", ns.trim_matches('\\')))))
        })
        .map(|(m, _, _)| m)
        .collect();
    migrations.sort_by(|a, b| {
        a.class
            .to_ascii_lowercase()
            .cmp(&b.class.to_ascii_lowercase())
    });
    if migrations
        .windows(2)
        .any(|p| p[0].class.eq_ignore_ascii_case(&p[1].class))
    {
        return Err(
            "Duplicate migration class declarations; resolve them before executing a version"
                .into(),
        );
    }
    if stamps.iter().any(|(p, expected)| stamp(p) != *expected) {
        return Err("Migration configuration changed during discovery; refresh".into());
    }
    Ok(Inventory {
        stamps,
        root,
        script,
        flavor,
        config,
        paths,
        migrations,
        warnings,
        unsaved,
    })
}
fn classes_in(path: &Path, source: &str) -> Vec<(Migration, String, bool)> {
    let (tokens, _) = tokenize(source);
    let tokens: Vec<_> = tokens
        .into_iter()
        .filter(|t| !t.kind.is_trivia() && !t.kind.is_comment())
        .collect();
    let text = |i: usize| tokens.get(i).map_or("", |t| &source[t.range]);
    let mut namespace = String::new();
    let mut imports = BTreeMap::new();
    let mut out = Vec::new();
    for i in 0..tokens.len() {
        match tokens[i].kind {
            T::Namespace => {
                namespace = if text(i + 1) == "{" { "" } else { text(i + 1) }
                    .trim_matches('\\')
                    .into();
                imports.clear();
            }
            T::Use => {
                let raw = text(i + 1);
                if raw.contains('\\')
                    && tokens
                        .get(i + 2)
                        .is_some_and(|t| matches!(t.kind, T::Semicolon | T::As))
                {
                    let alias = if tokens.get(i + 2).is_some_and(|t| t.kind == T::As) {
                        text(i + 3)
                    } else {
                        raw.rsplit('\\').next().unwrap_or(raw)
                    };
                    imports.insert(
                        alias.to_ascii_lowercase(),
                        raw.trim_start_matches('\\').to_string(),
                    );
                }
            }
            T::Class => {
                if !tokens.get(i + 1).is_some_and(|t| t.kind.is_name()) {
                    continue;
                }
                let name = text(i + 1);
                let Some(j) = (i + 2..tokens.len())
                    .take_while(|j| tokens[*j].kind != T::LBrace)
                    .find(|j| tokens[*j].kind == T::Extends)
                else {
                    continue;
                };
                let raw = text(j + 1);
                let (first, tail) = raw.split_once('\\').unwrap_or((raw, ""));
                let parent = if raw.starts_with('\\') {
                    raw.trim_start_matches('\\').to_string()
                } else if let Some(import) = imports.get(&first.to_ascii_lowercase()) {
                    if tail.is_empty() {
                        import.clone()
                    } else {
                        format!("{import}\\{tail}")
                    }
                } else if namespace.is_empty() {
                    raw.into()
                } else {
                    format!("{namespace}\\{raw}")
                };
                let class = if namespace.is_empty() {
                    name.into()
                } else {
                    format!("{namespace}\\{name}")
                };
                let abstract_ = i > 0 && tokens[i - 1].kind == T::Abstract;
                out.push((
                    Migration {
                        class,
                        path: path.into(),
                        range: tokens[i + 1].range,
                    },
                    parent,
                    abstract_,
                ));
            }
            _ => {}
        }
    }
    out
}
/// Build a normal typed PHP script configuration; common launch binding owns
/// selected interpreter, remote paths, trust and physical process retirement.
fn stamp(path: &Path) -> Option<(u64, std::time::SystemTime)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.len(), m.modified().ok()?))
}
pub fn plan(inventory: &Inventory, action: Action) -> Result<RunConfig, String> {
    if inventory
        .stamps
        .iter()
        .any(|(p, expected)| stamp(p) != *expected)
    {
        return Err("Migration inventory is stale; refresh before running".into());
    }
    if inventory.unsaved {
        return Err("Save migration/configuration changes and refresh before running".into());
    }
    if !inventory.script.is_file() {
        return Err("Doctrine migrations console script is missing".into());
    }
    let args = arguments(inventory, action)?;
    let command = args.first().cloned().unwrap_or_default();
    let mut cfg = super::script_config(&inventory.script);
    cfg.name = format!("Doctrine {command}");
    cfg.working_dir = Some(inventory.root.clone());
    if let Some(spec) = cfg.type_options.as_mut() {
        spec.arguments = args;
    }
    if let Some(Ok(lowered)) = cfg.type_options.as_ref().map(|spec| spec.materialize(&cfg)) {
        cfg.kind = lowered.kind;
    }
    Ok(cfg)
}

/// Exact argv for a preview; validation against captured filesystem stamps is
/// performed by plan immediately before common Run launch.
pub fn arguments(inventory: &Inventory, action: Action) -> Result<Vec<String>, String> {
    let (command, mut args) = match action {
        Action::Generate => ("generate", Vec::new()),
        Action::Diff => ("diff", Vec::new()),
        Action::Status => ("status", vec!["--show-versions".into()]),
        Action::Migrate { version, dry_run } => {
            let version = version.trim();
            if !matches!(version, "latest" | "first" | "prev" | "next" | "current")
                && !inventory.migrations.iter().any(|m| m.class == version)
            {
                return Err(
                    "Choose a known migration class or latest/first/prev/next/current".into(),
                );
            }
            let mut a = vec![version.into(), "--no-interaction".into()];
            if dry_run {
                a.push("--dry-run".into());
            }
            ("migrate", a)
        }
        Action::Execute {
            class,
            down,
            dry_run,
        } => {
            if !inventory.migrations.iter().any(|m| m.class == class) {
                return Err("Choose a discovered migration class".into());
            }
            let mut a = vec![
                class,
                if down { "--down".into() } else { "--up".into() },
                "--no-interaction".into(),
            ];
            if dry_run {
                a.push("--dry-run".into());
            }
            ("execute", a)
        }
    };
    let command = if inventory.flavor == Flavor::Symfony {
        format!("doctrine:migrations:{command}")
    } else {
        command.into()
    };
    args.insert(0, command.clone());
    if inventory.flavor == Flavor::Standalone {
        if let Some(config) = &inventory.config {
            let relative = config
                .strip_prefix(&inventory.root)
                .map_err(|_| "Migration configuration is outside project")?;
            args.push(format!("--configuration={}", relative.to_string_lossy()));
        }
    }
    Ok(args)
}
