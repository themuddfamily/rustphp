//! Trusted, cancellable framework metadata. Never called from the render thread.
//! The existing exact-child supervisor owns deadlines, output bounds and reaping.
use rustpy_core::CancellationToken;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Command,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Catalog {
    pub django_complete: bool,
    pub tags: Vec<String>,
    pub libraries: Vec<(String, Vec<String>, Vec<String>)>,
    pub filters: Vec<String>,
    pub urls: Vec<String>,
    pub settings: Vec<String>,
    pub migrations: Vec<String>,
    pub model_issues: Vec<(String, String, String)>,
    pub fixtures: Vec<String>,
    pub fixtures_complete: bool,
}
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
struct Key {
    root: PathBuf,
    interpreter: PathBuf,
    revision: u64,
    file: PathBuf,
}
type Cache = HashMap<Key, (Instant, Catalog)>;
static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
/// A cache miss can execute selected interpreter/project imports, so callers
/// MUST admit project trust first. This API independently refuses untrusted use.
pub fn capture(
    root: &Path,
    interpreter: &Path,
    revision: u64,
    file: &Path,
    trusted: bool,
    cancel: &CancellationToken,
) -> Catalog {
    if !trusted || cancel.is_cancelled() {
        return Catalog::default();
    }
    let key = Key {
        root: root.into(),
        interpreter: interpreter.into(),
        revision,
        file: file.into(),
    };
    let cache = CACHE.get_or_init(Default::default);
    if let Ok(values) = cache.lock() {
        if let Some((at, catalog)) = values.get(&key) {
            if at.elapsed() < Duration::from_secs(30) {
                return catalog.clone();
            }
        }
    }
    static RUNNING: Mutex<()> = Mutex::new(());
    let Ok(_permit) = RUNNING.try_lock() else {
        return Catalog::default();
    };
    let django = root.join("manage.py").is_file();
    let pytest = root.join("pytest.ini").is_file()
        || root.join("conftest.py").is_file()
        || std::fs::File::open(root.join("pyproject.toml"))
            .ok()
            .and_then(|file| {
                use std::io::Read;
                let mut source = String::new();
                file.take(262145).read_to_string(&mut source).ok()?;
                (source.len() <= 262144).then_some(source)
            })
            .is_some_and(|source| source.contains("[tool.pytest"));
    let mut catalog = Catalog::default();
    if django {
        let mut command = Command::new(interpreter);
        command
            .arg("-c")
            .arg(DJANGO)
            .arg(root)
            .current_dir(root)
            .env("PYTHONDONTWRITEBYTECODE", "1");
        if let Ok((out, _)) = crate::native_skeleton::supervise_tool(
            &mut command,
            cancel,
            Duration::from_secs(5),
            2 * 1024 * 1024,
        ) {
            if let Some(line) = String::from_utf8_lossy(&out)
                .lines()
                .rev()
                .find_map(|line| line.strip_prefix("RUSTPY_FRAMEWORK:"))
            {
                if let Ok(value) = serde_json::from_str(line) {
                    catalog = value;
                }
            }
        }
    }
    if pytest && !cancel.is_cancelled() {
        let mut command = Command::new(interpreter);
        command
            .arg("-m")
            .arg("pytest")
            .args(["--fixtures", "-q", "--color=no"])
            .arg(file)
            .current_dir(root)
            .env("PYTHONDONTWRITEBYTECODE", "1");
        if let Ok((out, _)) = crate::native_skeleton::supervise_tool(
            &mut command,
            cancel,
            Duration::from_secs(5),
            2 * 1024 * 1024,
        ) {
            for line in String::from_utf8_lossy(&out).lines().take(20000) {
                if let Some((head, _)) = line.split_once(" -- ") {
                    let name = head.split_whitespace().next().unwrap_or("");
                    if !name.is_empty()
                        && name.chars().all(|c| c == '_' || c.is_ascii_alphanumeric())
                    {
                        catalog.fixtures.push(name.to_string());
                    }
                }
            }
            catalog.fixtures.sort();
            catalog.fixtures.dedup();
            catalog.fixtures_complete = true;
        }
    }
    if cancel.is_cancelled() {
        return Catalog::default();
    }
    if let Ok(mut values) = cache.lock() {
        values.retain(|_, (at, _)| at.elapsed() < Duration::from_secs(30));
        if values.len() >= 8 {
            values.clear();
        }
        values.insert(key, (Instant::now(), catalog.clone()));
    }
    catalog
}
const DJANGO: &str = r#"
import sys,os,json,ast,pathlib,inspect
root=pathlib.Path(sys.argv[1]);sys.path.insert(0,str(root))
result=dict(django_complete=False,tags=[],libraries=[],filters=[],urls=[],settings=[],migrations=[],model_issues=[],fixtures=[],fixtures_complete=False)
try:
 tree=ast.parse((root/'manage.py').read_text(encoding='utf-8'))
 for node in ast.walk(tree):
  if isinstance(node,ast.Call) and isinstance(node.func,ast.Attribute) and node.func.attr=='setdefault' and len(node.args)>=2:
   if isinstance(node.args[0],ast.Constant) and node.args[0].value=='DJANGO_SETTINGS_MODULE' and isinstance(node.args[1],ast.Constant) and isinstance(node.args[1].value,str):os.environ.setdefault('DJANGO_SETTINGS_MODULE',node.args[1].value)
 import django;django.setup()
 from django.conf import settings
 result['settings']=[n for n in dir(settings) if n.isupper()][:4096]
 from django.template import engines
 for engine in engines.all():
  inner=getattr(engine,'engine',None)
  if inner:
   libraries=list(getattr(inner,'template_builtins',[]))
   for name,library in list(getattr(inner,'template_libraries',{}).items())[:256]:result['libraries'].append((name,list(getattr(library,'tags',{}))[:512],list(getattr(library,'filters',{}))[:512]))
   for library in libraries[:256]:
    result['tags'].extend(list(getattr(library,'tags',{}))[:512]);result['filters'].extend(list(getattr(library,'filters',{}))[:512])
 from django.urls import get_resolver
 def urls(resolver,prefix='',depth=0):
  if depth>16:return
  for item in resolver.url_patterns[:2048]:
   if getattr(item,'name',None):result['urls'].append(prefix+str(item.name))
   if hasattr(item,'url_patterns'):urls(item,prefix+(str(item.namespace)+':' if getattr(item,'namespace',None) else ''),depth+1)
 urls(get_resolver())
 from django.core.checks import run_checks
 for issue in run_checks(databases=[]):
  obj=getattr(issue,'obj',None);model=getattr(obj,'model',obj)
  try:filename=inspect.getsourcefile(model) or ''
  except (TypeError,OSError):filename=''
  if issue.level>=30:result['model_issues'].append((filename,str(issue.id),str(issue.msg)))
 try:
  from django.db.migrations.loader import MigrationLoader
  from django.db.migrations.state import ProjectState
  from django.db.migrations.autodetector import MigrationAutodetector
  from django.apps import apps
  loader=MigrationLoader(None,ignore_no_migrations=True)
  changes=MigrationAutodetector(loader.project_state(),ProjectState.from_apps(apps)).changes(graph=loader.graph)
  result['migrations']=list(changes)[:1024]
 except Exception:pass
 result['django_complete']=True
except Exception:pass
for key in ['tags','filters','urls','settings']:result[key]=sorted(set(result[key]))[:4096]
print('RUSTPY_FRAMEWORK:'+json.dumps(result))
"#;

/// Render-thread-safe view of the most recently captured matching project.
pub fn cached(root: &Path, interpreter: &Path, revision: u64) -> Catalog {
    let Some(cache) = CACHE.get() else {
        return Catalog::default();
    };
    let Ok(values) = cache.try_lock() else {
        return Catalog::default();
    };
    values
        .iter()
        .filter(|(key, (at, _))| {
            key.root == root
                && key.interpreter == interpreter
                && key.revision == revision
                && at.elapsed() < Duration::from_secs(30)
        })
        .max_by_key(|(_, (at, _))| *at)
        .map(|(_, (_, catalog))| catalog.clone())
        .unwrap_or_default()
}
