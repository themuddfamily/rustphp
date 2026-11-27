//! PHP interpreter probing: one `php -r` script reports version, ini files,
//! extensions and debugger/coverage state as JSON. The same script runs
//! locally and through every remote target. `php -v` is the fallback when the
//! script cannot run, and `php -i` backs "Show phpinfo".

use super::model::PhpInterpreter;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Duration;

/// Marks the start of the JSON payload, so startup warnings printed to
/// stdout (`display_startup_errors`) cannot corrupt the result.
pub const PROBE_MARKER: &str = "@@RUSTPHP-PHP-PROBE@@";

/// Runs on PHP 5.6 … 8.x. `json_encode` is core since PHP 8.0 and enabled
/// by default before; its absence is reported as an error.
pub const PROBE_SCRIPT: &str = r#"$i = function ($k) { $v = ini_get($k); return $v === false ? null : $v; };
$x = phpversion('xdebug');
$p = phpversion('pcov');
$zd = extension_loaded('Zend Debugger');
$r = array(
 'version' => PHP_VERSION,
 'version_id' => PHP_VERSION_ID,
 'sapi' => PHP_SAPI,
 'os' => PHP_OS,
 'os_family' => defined('PHP_OS_FAMILY') ? PHP_OS_FAMILY : PHP_OS,
 'binary' => PHP_BINARY,
 'zts' => (bool) PHP_ZTS,
 'int_size' => PHP_INT_SIZE,
 'ini_loaded' => php_ini_loaded_file(),
 'ini_scan_dir' => PHP_CONFIG_FILE_SCAN_DIR,
 'ini_scanned' => php_ini_scanned_files(),
 'config_file_path' => PHP_CONFIG_FILE_PATH,
 'extension_dir' => $i('extension_dir'),
 'include_path' => get_include_path(),
 'extensions' => get_loaded_extensions(),
 'zend_extensions' => get_loaded_extensions(true),
 'xdebug' => $x === false ? null : array('version' => $x, 'mode' => $i('xdebug.mode'), 'client_host' => $i('xdebug.client_host'), 'client_port' => $i('xdebug.client_port'), 'start_with_request' => $i('xdebug.start_with_request'), 'remote_enable' => $i('xdebug.remote_enable'), 'remote_port' => $i('xdebug.remote_port'), 'idekey' => $i('xdebug.idekey')),
 'zend_debugger' => $zd ? array('version' => (string) phpversion('Zend Debugger'), 'allow_hosts' => $i('zend_debugger.allow_hosts')) : null,
 'pcov' => $p === false ? null : array('version' => $p, 'enabled' => $i('pcov.enabled'), 'directory' => $i('pcov.directory')),
);
if (!function_exists('json_encode')) { fwrite(STDERR, "The json extension is not loaded\n"); exit(3); }
echo "@@RUSTPHP-PHP-PROBE@@", json_encode($r), "\n";"#;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct XdebugInfo {
    pub version: String,
    /// Xdebug 3 `xdebug.mode` (`develop,debug`); `None` on Xdebug 2.
    pub mode: Option<String>,
    pub client_host: Option<String>,
    pub client_port: Option<String>,
    pub start_with_request: Option<String>,
    /// Xdebug 2 `xdebug.remote_enable`.
    pub remote_enable: Option<String>,
    pub remote_port: Option<String>,
    pub idekey: Option<String>,
}

impl XdebugInfo {
    pub fn major(&self) -> u32 {
        self.version
            .split('.')
            .next()
            .and_then(|m| m.parse().ok())
            .unwrap_or(0)
    }
    /// Whether step debugging is enabled by the current settings.
    pub fn debug_enabled(&self) -> bool {
        if self.major() >= 3 {
            self.mode
                .as_deref()
                .is_some_and(|mode| mode.split(',').any(|m| m.trim() == "debug"))
        } else {
            matches!(self.remote_enable.as_deref(), Some("1" | "On" | "on"))
        }
    }
    /// The DBGp port the IDE should listen on.
    pub fn port(&self) -> u16 {
        let configured = if self.major() >= 3 {
            self.client_port.as_deref()
        } else {
            self.remote_port.as_deref()
        };
        configured
            .and_then(|p| p.parse().ok())
            .unwrap_or(if self.major() >= 3 { 9003 } else { 9000 })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZendDebuggerInfo {
    pub version: String,
    pub allow_hosts: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PcovInfo {
    pub version: String,
    pub enabled: Option<String>,
    pub directory: Option<String>,
}

/// The debugger an interpreter has loaded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PhpDebugger {
    None,
    Xdebug { version: String, mode: String },
    ZendDebugger { version: String },
}

/// What a successful probe reports about an interpreter.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhpInfo {
    pub version: String,
    #[serde(default)]
    pub version_id: u32,
    #[serde(default)]
    pub sapi: String,
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub os_family: String,
    #[serde(default)]
    pub binary: String,
    #[serde(default)]
    pub zts: bool,
    #[serde(default)]
    pub int_size: u32,
    /// The loaded `php.ini` (`php --ini` "Loaded Configuration File").
    pub ini_loaded: Option<String>,
    /// The scanned additional ini directory.
    pub ini_scan_dir: Option<String>,
    /// Additional parsed ini files.
    #[serde(default)]
    pub ini_scanned: Vec<String>,
    #[serde(default)]
    pub config_file_path: String,
    pub extension_dir: Option<String>,
    #[serde(default)]
    pub include_path: String,
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default)]
    pub zend_extensions: Vec<String>,
    pub xdebug: Option<XdebugInfo>,
    pub zend_debugger: Option<ZendDebuggerInfo>,
    pub pcov: Option<PcovInfo>,
}

impl PhpInfo {
    pub fn language_level(&self) -> Option<super::PhpLanguageLevel> {
        super::PhpLanguageLevel::parse(&self.version)
    }
    pub fn debugger(&self) -> PhpDebugger {
        if let Some(x) = &self.xdebug {
            let mode = x
                .mode
                .clone()
                .or_else(|| {
                    x.remote_enable
                        .as_ref()
                        .map(|r| format!("remote_enable={r}"))
                })
                .unwrap_or_default();
            PhpDebugger::Xdebug {
                version: x.version.clone(),
                mode,
            }
        } else if let Some(z) = &self.zend_debugger {
            PhpDebugger::ZendDebugger {
                version: z.version.clone(),
            }
        } else {
            PhpDebugger::None
        }
    }
    /// `Xdebug 3.3.1 (mode: debug)`, `Zend Debugger 2024.1`, `Not installed`.
    pub fn debugger_label(&self) -> String {
        match self.debugger() {
            PhpDebugger::None => "Not installed".into(),
            PhpDebugger::Xdebug { version, mode } if mode.is_empty() => format!("Xdebug {version}"),
            PhpDebugger::Xdebug { version, mode } => format!("Xdebug {version} (mode: {mode})"),
            PhpDebugger::ZendDebugger { version } => format!("Zend Debugger {version}"),
        }
    }
    pub fn has_extension(&self, name: &str) -> bool {
        self.extensions
            .iter()
            .chain(&self.zend_extensions)
            .any(|e| e.eq_ignore_ascii_case(name))
    }
}

/// The result of probing an interpreter, shown in Settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InterpreterState {
    Valid(Box<PhpInfo>),
    /// "Invalid interpreter": the reason the probe failed.
    Invalid(String),
}

fn null_if_empty(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(s) if !s.is_empty() => Some(s.clone()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        serde_json::Value::Bool(b) => {
            Some(if *b { "1" } else { "" }.to_string()).filter(|s| !s.is_empty())
        }
        _ => None,
    }
}

/// Parses the probe script's output (anything before the marker is ignored).
pub fn parse_probe_output(output: &str) -> Result<PhpInfo, String> {
    let start = output
        .rfind(PROBE_MARKER)
        .ok_or("The interpreter did not report its configuration")?;
    let payload = output[start + PROBE_MARKER.len()..].trim();
    let json: serde_json::Value =
        serde_json::from_str(payload).map_err(|e| format!("Invalid probe output: {e}"))?;
    let text = |key: &str| null_if_empty(&json[key]);
    let version = text("version").ok_or("The interpreter did not report a version")?;
    let list = |value: &serde_json::Value| -> Vec<String> {
        value
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    };
    let sub = |key: &str, field: &str| null_if_empty(&json[key][field]);
    let present = |key: &str| json[key].is_object();
    Ok(PhpInfo {
        version,
        version_id: json["version_id"].as_u64().unwrap_or(0) as u32,
        sapi: text("sapi").unwrap_or_default(),
        os: text("os").unwrap_or_default(),
        os_family: text("os_family").unwrap_or_default(),
        binary: text("binary").unwrap_or_default(),
        zts: json["zts"].as_bool().unwrap_or(false),
        int_size: json["int_size"].as_u64().unwrap_or(0) as u32,
        ini_loaded: text("ini_loaded"),
        ini_scan_dir: text("ini_scan_dir"),
        ini_scanned: text("ini_scanned")
            .map(|files| {
                files
                    .split(',')
                    .map(str::trim)
                    .filter(|f| !f.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        config_file_path: text("config_file_path").unwrap_or_default(),
        extension_dir: text("extension_dir"),
        include_path: text("include_path").unwrap_or_default(),
        extensions: list(&json["extensions"]),
        zend_extensions: list(&json["zend_extensions"]),
        xdebug: present("xdebug").then(|| XdebugInfo {
            version: sub("xdebug", "version").unwrap_or_default(),
            mode: sub("xdebug", "mode"),
            client_host: sub("xdebug", "client_host"),
            client_port: sub("xdebug", "client_port"),
            start_with_request: sub("xdebug", "start_with_request"),
            remote_enable: sub("xdebug", "remote_enable"),
            remote_port: sub("xdebug", "remote_port"),
            idekey: sub("xdebug", "idekey"),
        }),
        zend_debugger: present("zend_debugger").then(|| ZendDebuggerInfo {
            version: sub("zend_debugger", "version").unwrap_or_default(),
            allow_hosts: sub("zend_debugger", "allow_hosts"),
        }),
        pcov: present("pcov").then(|| PcovInfo {
            version: sub("pcov", "version").unwrap_or_default(),
            enabled: sub("pcov", "enabled"),
            directory: sub("pcov", "directory"),
        }),
    })
}

/// What `php -v` reports: the version and debugger/zend extension banners.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VersionBanner {
    pub version: String,
    pub zts: bool,
    pub xdebug: Option<String>,
    pub zend_debugger: Option<String>,
}

/// Parses `php -v` (`PHP 8.4.1 (cli) (built: …) (NTS)` and the `with Xdebug
/// v3.3.1` lines).
pub fn parse_version_banner(text: &str) -> Option<VersionBanner> {
    let mut lines = text.lines().map(str::trim);
    let first = lines.find(|l| l.starts_with("PHP "))?;
    let version: String = first[4..]
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    if version.is_empty() {
        return None;
    }
    let mut banner = VersionBanner {
        version,
        zts: first.contains("(ZTS"),
        ..Default::default()
    };
    for line in text.lines().map(str::trim) {
        let version_after = |name: &str| {
            let rest = line.split(name).nth(1)?.trim_start();
            let rest = rest.strip_prefix('v').unwrap_or(rest);
            let v: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-')
                .collect();
            (!v.is_empty()).then_some(v.trim_end_matches(',').to_string())
        };
        if line.starts_with("with Xdebug") {
            banner.xdebug = version_after("Xdebug");
        } else if line.starts_with("with Zend Debugger") {
            banner.zend_debugger = version_after("Zend Debugger");
        }
    }
    Some(banner)
}

/// Local probes; remote transports add connection or container start-up.
pub const LOCAL_TIMEOUT: Duration = Duration::from_secs(10);
pub const REMOTE_TIMEOUT: Duration = Duration::from_secs(120);

fn run(interpreter: &PhpInterpreter, project_root: &Path, args: &[&str]) -> Result<String, String> {
    run_with(interpreter, project_root, args, None)
}

/// `php <args>` through the interpreter's target, exactly as the probe runs
/// it. `askpass_helper` replaces the IDE executable as the SSH password
/// helper (embedders and protocol fixtures); `None` is the production path.
pub fn output_with_askpass_helper(
    interpreter: &PhpInterpreter,
    project_root: &Path,
    args: &[&str],
    askpass_helper: Option<&Path>,
) -> Result<String, String> {
    run_with(interpreter, project_root, args, askpass_helper)
}

fn run_with(
    interpreter: &PhpInterpreter,
    project_root: &Path,
    args: &[&str],
    askpass_helper: Option<&Path>,
) -> Result<String, String> {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    let line = interpreter.command_line(project_root, &args, None)?;
    let timeout = if interpreter.target.is_remote() {
        REMOTE_TIMEOUT
    } else {
        LOCAL_TIMEOUT
    };
    let mut command = line.to_command();
    let credentials = match askpass_helper {
        Some(helper) => line.prepare_credentials_with_helper(&mut command, helper)?,
        None => line.prepare_credentials(&mut command)?,
    };
    command.stdin(std::process::Stdio::null());
    let output = crate::probe::command_output(command, timeout).map_err(|e| match e {
        crate::probe::ProbeError::Spawn(reason) => {
            format!("Cannot start {}: {reason}", line.program.display())
        }
        crate::probe::ProbeError::Failed => credentials
            .as_ref()
            .and_then(|bridge| bridge.failure_reason())
            .unwrap_or_else(|| "The interpreter exited with an error".into()),
        crate::probe::ProbeError::TimedOut => "The interpreter did not answer in time".into(),
        crate::probe::ProbeError::OutputLimit => "The interpreter printed too much output".into(),
        crate::probe::ProbeError::InvalidOutput => "The interpreter printed invalid output".into(),
    })?;
    Ok(String::from_utf8_lossy(&output).into_owned())
}

/// Probes an interpreter through its target. Runs the interpreter: callers
/// must only probe trusted configurations.
pub fn probe(interpreter: &PhpInterpreter, project_root: &Path) -> Result<PhpInfo, String> {
    probe_with_askpass_helper(interpreter, project_root, None)
}

/// [`probe`] with an explicit SSH password helper (see
/// [`output_with_askpass_helper`]).
pub fn probe_with_askpass_helper(
    interpreter: &PhpInterpreter,
    project_root: &Path,
    askpass_helper: Option<&Path>,
) -> Result<PhpInfo, String> {
    let script = run_with(
        interpreter,
        project_root,
        &["-r", PROBE_SCRIPT],
        askpass_helper,
    );
    match script.and_then(|text| parse_probe_output(&text)) {
        Ok(info) => Ok(info),
        Err(reason) => {
            // Without the script (no json extension, disabled `-r`), `php -v`
            // still tells the version.
            let banner = run_with(interpreter, project_root, &["-v"], askpass_helper)
                .ok()
                .and_then(|text| parse_version_banner(&text))
                .ok_or(reason)?;
            Ok(PhpInfo {
                version: banner.version,
                zts: banner.zts,
                xdebug: banner.xdebug.map(|version| XdebugInfo {
                    version,
                    ..Default::default()
                }),
                zend_debugger: banner.zend_debugger.map(|version| ZendDebuggerInfo {
                    version,
                    allow_hosts: None,
                }),
                ..Default::default()
            })
        }
    }
}

/// [`probe`] as the Settings state.
pub fn probe_state(interpreter: &PhpInterpreter, project_root: &Path) -> InterpreterState {
    match probe(interpreter, project_root) {
        Ok(info) => InterpreterState::Valid(Box::new(info)),
        Err(reason) => InterpreterState::Invalid(reason),
    }
}

/// Probes on a background thread; the receiver yields one state. Dropping
/// the receiver discards a late result.
pub fn probe_in_background(
    interpreter: PhpInterpreter,
    project_root: std::path::PathBuf,
) -> crossbeam_channel::Receiver<InterpreterState> {
    let (tx, rx) = crossbeam_channel::bounded(1);
    let spawned = std::thread::Builder::new()
        .name("php-interpreter-probe".into())
        .spawn(move || {
            let _ = tx.send(probe_state(&interpreter, &project_root));
        });
    if let Err(error) = spawned {
        let (tx, failed) = crossbeam_channel::bounded(1);
        let _ = tx.send(InterpreterState::Invalid(error.to_string()));
        return failed;
    }
    rx
}

/// `php -i` output for "Show phpinfo".
pub fn phpinfo_text(interpreter: &PhpInterpreter, project_root: &Path) -> Result<String, String> {
    run(interpreter, project_root, &["-i"])
}

/// One section of rendered `php -i` output.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PhpInfoSection {
    pub title: String,
    /// `directive => local value => master value` rows, split on ` => `.
    pub rows: Vec<Vec<String>>,
}

/// Splits `php -i` text into titled sections of table rows.
pub fn parse_phpinfo(text: &str) -> Vec<PhpInfoSection> {
    let mut sections: Vec<PhpInfoSection> = vec![PhpInfoSection {
        title: "General".into(),
        rows: Vec::new(),
    }];
    let mut previous_blank = true;
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            previous_blank = true;
            continue;
        }
        if line == "phpinfo()" {
            previous_blank = false;
            continue;
        }
        if line.contains(" => ") {
            let row: Vec<String> = line.split(" => ").map(|c| c.trim().to_string()).collect();
            sections.last_mut().expect("non-empty").rows.push(row);
        } else if previous_blank && !line.starts_with(' ') && line.len() < 80 {
            sections.push(PhpInfoSection {
                title: line.trim().to_string(),
                rows: Vec::new(),
            });
        } else {
            sections
                .last_mut()
                .expect("non-empty")
                .rows
                .push(vec![line.trim().to_string()]);
        }
        previous_blank = false;
    }
    sections.retain(|s| !s.rows.is_empty() || s.title != "General");
    sections
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUTPUT: &str = r#"PHP Warning:  Module "xdebug" is already loaded in Unknown on line 0
@@RUSTPHP-PHP-PROBE@@{"version":"8.3.4","version_id":80304,"sapi":"cli","os":"Linux","os_family":"Linux","binary":"\/usr\/local\/bin\/php","zts":false,"int_size":8,"ini_loaded":"\/usr\/local\/etc\/php\/php.ini","ini_scan_dir":"\/usr\/local\/etc\/php\/conf.d","ini_scanned":"\/usr\/local\/etc\/php\/conf.d\/docker-php-ext-sodium.ini,\n\/usr\/local\/etc\/php\/conf.d\/xdebug.ini","config_file_path":"\/usr\/local\/etc\/php","extension_dir":"\/usr\/local\/lib\/php\/extensions\/no-debug-non-zts-20230831","include_path":".:\/usr\/local\/lib\/php","extensions":["Core","date","json","pcov"],"zend_extensions":["Xdebug"],"xdebug":{"version":"3.3.1","mode":"debug,develop","client_host":"host.docker.internal","client_port":"9003","start_with_request":"trigger","remote_enable":null,"remote_port":null,"idekey":""},"zend_debugger":null,"pcov":{"version":"1.0.11","enabled":"1","directory":"auto"}}
"#;

    #[test]
    fn probe_output_is_parsed_after_the_marker() {
        let info = parse_probe_output(OUTPUT).unwrap();
        assert_eq!(info.version, "8.3.4");
        assert_eq!(info.version_id, 80304);
        assert_eq!(
            info.ini_loaded.as_deref(),
            Some("/usr/local/etc/php/php.ini")
        );
        assert_eq!(
            info.ini_scan_dir.as_deref(),
            Some("/usr/local/etc/php/conf.d")
        );
        assert_eq!(
            info.ini_scanned,
            [
                "/usr/local/etc/php/conf.d/docker-php-ext-sodium.ini",
                "/usr/local/etc/php/conf.d/xdebug.ini"
            ]
        );
        assert!(info.has_extension("xdebug") && info.has_extension("JSON"));
        let xdebug = info.xdebug.as_ref().unwrap();
        assert!(xdebug.debug_enabled());
        assert_eq!(xdebug.port(), 9003);
        assert_eq!(xdebug.idekey, None);
        assert_eq!(info.debugger_label(), "Xdebug 3.3.1 (mode: debug,develop)");
        assert_eq!(info.pcov.as_ref().unwrap().enabled.as_deref(), Some("1"));
        assert_eq!(info.zend_debugger, None);
        assert_eq!(
            info.language_level(),
            Some(super::super::PhpLanguageLevel::Php83)
        );
    }

    #[test]
    fn failed_or_foreign_output_is_an_error() {
        assert!(parse_probe_output("Could not open input file").is_err());
        assert!(parse_probe_output("@@RUSTPHP-PHP-PROBE@@{broken").is_err());
        assert!(parse_probe_output("@@RUSTPHP-PHP-PROBE@@{\"version\":\"\"}").is_err());
    }

    #[test]
    fn xdebug2_and_zend_debugger() {
        let x2 = XdebugInfo {
            version: "2.9.8".into(),
            remote_enable: Some("1".into()),
            ..Default::default()
        };
        assert!(x2.debug_enabled());
        assert_eq!(x2.port(), 9000);
        let info = PhpInfo {
            version: "7.4.0".into(),
            zend_debugger: Some(ZendDebuggerInfo {
                version: "2024.1.0".into(),
                allow_hosts: None,
            }),
            ..Default::default()
        };
        assert_eq!(info.debugger_label(), "Zend Debugger 2024.1.0");
    }

    #[test]
    fn version_banner() {
        let text = "PHP 8.2.10 (cli) (built: Aug 31 2023 18:52:41) (ZTS Visual C++ 2019 x64)\nCopyright (c) The PHP Group\nZend Engine v4.2.10, Copyright (c) Zend Technologies\n    with Xdebug v3.2.2, Copyright (c) 2002-2023, by Derick Rethans\n";
        let banner = parse_version_banner(text).unwrap();
        assert_eq!(banner.version, "8.2.10");
        assert!(banner.zts);
        assert_eq!(banner.xdebug.as_deref(), Some("3.2.2"));
        assert_eq!(parse_version_banner("bash: php: not found"), None);
    }

    #[test]
    fn phpinfo_sections() {
        let text = "phpinfo()\nPHP Version => 8.4.1\n\nSystem => Linux\n\nCore\n\nPHP Version => 8.4.1\n\nDirective => Local Value => Master Value\nallow_url_fopen => On => On\n\ndate\n\ndate/time support => enabled\n";
        let sections = parse_phpinfo(text);
        let titles: Vec<_> = sections.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, ["General", "Core", "date"]);
        assert_eq!(sections[1].rows[2], ["allow_url_fopen", "On", "On"]);
    }

    fn system_php() -> Option<PhpInterpreter> {
        Path::new("/usr/bin/php")
            .is_file()
            .then(|| PhpInterpreter::local("system", "/usr/bin/php"))
    }

    /// Runs the installed `/usr/bin/php` (skipped when absent).
    #[test]
    fn real_local_probe() {
        let Some(mut php) = system_php() else { return };
        php.options = vec![super::super::IniDirective::new("memory_limit", "77M")];
        let info = probe(&php, Path::new("/")).unwrap();
        assert!(
            info.version.starts_with(|c: char| c.is_ascii_digit()),
            "{info:?}"
        );
        assert_eq!(info.sapi, "cli");
        assert!(info.has_extension("Core"));
        assert!(info.version_id >= 50600);
        // The `-d` option reaches the probed process.
        let echo = run(
            &php,
            Path::new("/"),
            &["-r", "echo ini_get('memory_limit');"],
        )
        .unwrap();
        assert_eq!(echo, "77M");
        let phpinfo = phpinfo_text(&php, Path::new("/")).unwrap();
        assert!(parse_phpinfo(&phpinfo).iter().any(|s| s.title == "Core"));
        assert!(matches!(
            probe_state(
                &PhpInterpreter::local("x", "/nonexistent/php"),
                Path::new("/")
            ),
            InterpreterState::Invalid(_)
        ));
    }

    /// `RUSTPHP_DOCKER_TESTS=1`: probes `php:8.3-cli` through `docker run`.
    #[test]
    fn docker_image_probe() {
        if std::env::var_os("RUSTPHP_DOCKER_TESTS").is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("hello.php"),
            "<?php echo getcwd(), '|', __FILE__;",
        )
        .unwrap();
        let php = PhpInterpreter::remote(
            "Docker php:8.3-cli",
            super::super::PhpTarget::Docker(super::super::DockerTarget {
                image: "php:8.3-cli".into(),
                ..Default::default()
            }),
            "php",
        );
        let info = probe(&php, dir.path()).unwrap();
        assert!(info.version.starts_with("8.3."), "{info:?}");
        assert_eq!(
            info.ini_scan_dir.as_deref(),
            Some("/usr/local/etc/php/conf.d")
        );
        let args = [dir.path().join("hello.php").to_string_lossy().into_owned()];
        let line = php
            .command_line(dir.path(), &args, Some(dir.path()))
            .unwrap();
        let mut command = line.to_command();
        command.stdin(std::process::Stdio::null());
        let output = crate::probe::command_output(command, REMOTE_TIMEOUT).unwrap();
        assert_eq!(
            String::from_utf8_lossy(&output),
            "/opt/project|/opt/project/hello.php"
        );
    }

    /// Started only by the acceptance askpass helper script.
    #[test]
    fn askpass_process() {
        super::super::ssh_acceptance::askpass_process_main();
    }

    /// `RUSTPHP_SSH_ACCEPTANCE=1`: probes a real sshd with key authentication
    /// (`ssh -i`, `BatchMode=yes`, pinned host key) and runs mapped scripts.
    #[test]
    fn real_ssh_key_probe() {
        use super::super::ssh_acceptance::SshAcceptance;
        let dir = tempfile::tempdir().unwrap();
        let Some(ssh) = SshAcceptance::from_env(&dir.path().join("ssh")) else {
            return;
        };
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let remote_root = format!("/tmp/rustphp-key-probe-{}", std::process::id());
        let mut php = ssh.key_interpreter("SSH key PHP");
        php.options = vec![super::super::IniDirective::new("memory_limit", "77M")];
        SshAcceptance::map(&mut php, &root, &remote_root);
        let info = probe(&php, &root).unwrap();
        assert!(info.version.starts_with("8.3."), "{info:?}");
        assert_eq!(info.sapi, "cli");
        assert!(info.has_extension("json"));
        assert_eq!(
            info.ini_scan_dir.as_deref(),
            Some("/usr/local/etc/php/conf.d")
        );
        assert!(parse_phpinfo(&phpinfo_text(&php, &root).unwrap())
            .iter()
            .any(|s| s.title == "Core"));
        // Arguments and the working directory are mapped onto the host; the
        // `-d` option reaches the remote process.
        std::fs::write(root.join("hello.php"), "").unwrap();
        let code = "mkdir($argv[1]); file_put_contents($argv[1] . '/hello.php', '<?php echo getcwd(), \"|\", __FILE__, \"|\", ini_get(\"memory_limit\");');";
        output_with_askpass_helper(&php, &root, &["-r", code, "--", &remote_root], None).unwrap();
        let line = php
            .command_line(
                &root,
                &[root.join("hello.php").to_string_lossy().into_owned()],
                Some(&root),
            )
            .unwrap();
        assert_eq!(line.program, Path::new("ssh"));
        assert!(line.args.iter().any(|arg| arg == "BatchMode=yes"));
        assert!(line
            .args
            .iter()
            .any(|arg| arg == "StrictHostKeyChecking=yes"));
        let output = crate::probe::command_output(line.to_command(), REMOTE_TIMEOUT).unwrap();
        assert_eq!(
            String::from_utf8_lossy(&output),
            format!("{remote_root}|{remote_root}/hello.php|77M")
        );
        output_with_askpass_helper(
            &php,
            &root,
            &[
                "-r",
                "unlink($argv[1] . '/hello.php'); rmdir($argv[1]);",
                "--",
                &remote_root,
            ],
            None,
        )
        .unwrap();
        // A wrong key is refused in batch mode instead of prompting.
        let missing = dir.path().join("missing-key");
        let mut wrong = ssh.key_interpreter("SSH wrong key");
        wrong.target = super::super::PhpTarget::Ssh(
            ssh.target(super::super::SshAuth::KeyPair { key_file: missing }),
        );
        assert!(matches!(
            probe_state(&wrong, &root),
            InterpreterState::Invalid(_)
        ));
    }

    /// `RUSTPHP_VAGRANT_ACCEPTANCE=1`: a real Vagrant machine (docker provider, or a
    /// libvirt/KVM VM with `RUSTPHP_VAGRANT_PROVIDER=libvirt`; see `vagrant_acceptance`)
    /// is probed through `vagrant ssh -c`
    /// (version, ini files, Xdebug, `-d` options), and scripts in the project
    /// run at their `/vagrant` paths, including from a mapped subdirectory.
    #[test]
    fn real_vagrant_docker_probe_and_mapped_run() {
        use super::super::vagrant_acceptance::VagrantAcceptance;
        if !VagrantAcceptance::enabled() {
            return;
        }
        let base = std::env::var_os("RUSTPHP_DOCKER_SCRATCH")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
                    .join(".local/share/rustphp-tools/docker-scratch")
            });
        std::fs::create_dir_all(&base).unwrap();
        let dir = tempfile::Builder::new()
            .prefix("vagrant-probe-")
            .tempdir_in(&base)
            .unwrap();
        let root = dir.path().canonicalize().unwrap();
        // The guest's `vagrant` user writes into the synced folder.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o777)).unwrap();
        }
        let machine = VagrantAcceptance::up(&root).unwrap();
        let mut php = machine.interpreter("Vagrant PHP");
        php.options = vec![super::super::IniDirective::new("memory_limit", "77M")];
        let info = probe(&php, &root).unwrap();
        assert!(info.version.starts_with("8.3."), "{info:?}");
        assert_eq!(info.sapi, "cli");
        assert!(info.has_extension("json"));
        assert_eq!(info.ini_scan_dir.as_deref(), Some(machine.ini_scan_dir()));
        assert!(
            info.ini_scanned
                .iter()
                .any(|file| file.ends_with(machine.xdebug_ini())),
            "{info:?}"
        );
        let xdebug = info.xdebug.as_ref().expect("Xdebug in the box");
        assert!(xdebug.version.starts_with('3'), "{xdebug:?}");
        assert!(matches!(
            probe_state(&php, &root),
            InterpreterState::Valid(_)
        ));
        assert!(parse_phpinfo(&phpinfo_text(&php, &root).unwrap())
            .iter()
            .any(|s| s.title == "xdebug"));

        // The Vagrantfile directory is synced to /vagrant: arguments and the
        // working directory map onto it and `-d` options reach PHP.
        std::fs::create_dir(root.join("sub")).unwrap();
        let script = "<?php echo getcwd(), '|', __FILE__, '|', ini_get('memory_limit'), '|', implode(',', array_slice($argv, 1));";
        std::fs::write(root.join("sub/hello.php"), script).unwrap();
        let run = |cwd: &Path| {
            let line = php
                .command_line(
                    &root,
                    &[
                        root.join("sub/hello.php").to_string_lossy().into_owned(),
                        "it's".into(),
                        "$HOME".into(),
                    ],
                    Some(cwd),
                )
                .unwrap();
            assert_eq!(line.program, Path::new("vagrant"));
            assert_eq!(line.cwd.as_deref(), Some(root.as_path()));
            let output = crate::probe::command_output(line.to_command(), REMOTE_TIMEOUT).unwrap();
            String::from_utf8_lossy(&output).into_owned()
        };
        assert_eq!(run(&root), "/vagrant|/vagrant/sub/hello.php|77M|it's,$HOME");
        assert_eq!(
            run(&root.join("sub")),
            "/vagrant/sub|/vagrant/sub/hello.php|77M|it's,$HOME"
        );
        // A file the guest writes into /vagrant appears in the project.
        let written = output_with_askpass_helper(
            &php,
            &root,
            &[
                "-r",
                "var_export(file_put_contents('/vagrant/from-guest.txt', 'guest'));",
            ],
            None,
        )
        .unwrap();
        assert_eq!(written, "5");
        assert_eq!(
            std::fs::read_to_string(root.join("from-guest.txt")).unwrap(),
            "guest"
        );
        drop(machine);
        // Destroyed: the interpreter is reported invalid instead of hanging.
        assert!(matches!(
            probe_state(&php, &root),
            InterpreterState::Invalid(_)
        ));
    }

    /// Windows, `RUSTPHP_WSL_ACCEPTANCE=1` (see `wsl_acceptance`): PHP in a real WSL
    /// distribution is probed through `wsl.exe` (version, SAPI, Xdebug loaded with
    /// `-d` options) and scripts run at their mapped paths — a Windows-side project
    /// through `/mnt/<drive>` (also when the root is canonicalized to `\\?\C:\…`) and
    /// a project inside the distribution opened as `\\wsl.localhost\<distribution>\…`.
    #[cfg(windows)]
    #[test]
    fn real_wsl_probe_and_mapped_runs() {
        use super::super::remote::wsl_path;
        use super::super::wsl_acceptance::{read, WslAcceptance};
        let Some(wsl) = WslAcceptance::from_env() else {
            return;
        };
        let root = wsl.windows_project("probe");
        let mut php = wsl.interpreter("WSL PHP");
        php.options
            .push(super::super::IniDirective::new("memory_limit", "77M"));
        let info = probe(&php, &root).unwrap();
        assert!(info.version.starts_with("8."), "{info:?}");
        assert_eq!(info.sapi, "cli");
        assert!(info.xdebug.is_some(), "Xdebug loaded through -d: {info:?}");
        assert!(matches!(
            probe_state(&php, &root),
            InterpreterState::Valid(_)
        ));

        let script = "<?php echo getcwd(), '|', __FILE__, '|', ini_get('memory_limit'), '|', implode(',', array_slice($argv, 1));";
        let run = |php: &PhpInterpreter, root: &Path, cwd: &Path| {
            let line = php
                .command_line(
                    root,
                    &[
                        root.join("sub")
                            .join("hello.php")
                            .to_string_lossy()
                            .into_owned(),
                        "it's".into(),
                        "$HOME".into(),
                    ],
                    Some(cwd),
                )
                .unwrap();
            assert_eq!(line.program, Path::new("wsl.exe"));
            let output = crate::probe::command_output(line.to_command(), REMOTE_TIMEOUT).unwrap();
            String::from_utf8_lossy(&output).into_owned()
        };
        // Windows-side project: /mnt/<drive>/… paths.
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::write(root.join("sub").join("hello.php"), script).unwrap();
        let remote = wsl_path(&root.to_string_lossy()).unwrap();
        assert_eq!(
            run(&php, &root, &root),
            format!("{remote}|{remote}/sub/hello.php|77M|it's,$HOME")
        );
        assert_eq!(
            run(&php, &root, &root.join("sub")),
            format!("{remote}/sub|{remote}/sub/hello.php|77M|it's,$HOME")
        );
        // The same project through its canonical (verbatim) path.
        let canonical = root.canonicalize().unwrap();
        assert!(canonical.to_string_lossy().starts_with(r"\\?\"));
        assert_eq!(
            run(&php, &canonical, &canonical),
            format!("{remote}|{remote}/sub/hello.php|77M|it's,$HOME")
        );
        // A file the guest writes appears in the Windows project.
        let guest_file = format!("{remote}/from-guest.txt");
        let write = format!("var_export(file_put_contents('{guest_file}', 'guest'));");
        let written =
            output_with_askpass_helper(&php, &root, &["-r", write.as_str()], None).unwrap();
        assert_eq!(written, "5");
        assert_eq!(read(&root.join("from-guest.txt")), "guest");

        // Project inside the distribution, opened as \\wsl.localhost\<distribution>\….
        let linux = wsl.linux_project("unc");
        std::fs::create_dir(linux.join("sub")).unwrap();
        std::fs::write(linux.join("sub").join("hello.php"), script).unwrap();
        let (_, linux_remote) =
            super::super::remote::wsl_unc_path(&linux.to_string_lossy()).unwrap();
        assert!(linux_remote.starts_with("/tmp/rustphp-wsl-acceptance/"));
        assert_eq!(
            run(&php, &linux, &linux.join("sub")),
            format!("{linux_remote}/sub|{linux_remote}/sub/hello.php|77M|it's,$HOME")
        );
        wsl.remove_linux_projects();

        // A distribution that does not exist: invalid, not hanging.
        let mut missing = php.clone();
        missing.target = super::super::PhpTarget::Wsl(super::super::WslTarget {
            distribution: "RustPhpNoSuchDistro".into(),
            user: None,
        });
        assert!(matches!(
            probe_state(&missing, &root),
            InterpreterState::Invalid(_)
        ));
    }

    /// `RUSTPHP_SSH_ACCEPTANCE=1`: password authentication against a real
    /// sshd without a TTY. The password is typed through the askpass bridge
    /// from the password safe; a wrong saved password fails after one attempt.
    #[cfg(unix)]
    #[test]
    fn real_ssh_password_probe_without_tty() {
        use super::super::ssh_acceptance::SshAcceptance;
        let dir = tempfile::tempdir().unwrap();
        let Some(ssh) = SshAcceptance::from_env(&dir.path().join("ssh")) else {
            return;
        };
        let helper =
            SshAcceptance::askpass_helper(dir.path(), "php::probe::tests::askpass_process");
        let php = ssh.password_interpreter("SSH password PHP");
        let line = php.command_line(dir.path(), &["-v".into()], None).unwrap();
        assert!(line.password_key.is_some());
        assert!(line.args.iter().any(|arg| arg == "BatchMode=no"));
        assert!(line
            .args
            .iter()
            .any(|arg| arg == "NumberOfPasswordPrompts=1"));
        assert!(!line.display().contains(ssh.password.as_deref().unwrap()));
        let info = probe_with_askpass_helper(&php, dir.path(), Some(&helper)).unwrap();
        assert!(info.version.starts_with("8.3."), "{info:?}");
        assert_eq!(
            output_with_askpass_helper(&php, dir.path(), &["-r", "echo 'pw ok';"], Some(&helper)),
            Ok("pw ok".into())
        );
        // The production path uses the IDE executable as the helper; this
        // test binary is not one, so the prompt is refused rather than answered.
        let refused = probe(&php, dir.path()).unwrap_err();
        assert!(
            !refused.contains(ssh.password.as_deref().unwrap()),
            "{refused}"
        );
        // A wrong saved password: one attempt, then a sanitized failure.
        let key = match &php.target {
            super::super::PhpTarget::Ssh(target) => target.credential_key(),
            _ => unreachable!(),
        };
        rustphp_secrets::keep_for_session(&key, "not-the-password");
        let failed =
            output_with_askpass_helper(&php, dir.path(), &["-v"], Some(&helper)).unwrap_err();
        assert!(!failed.contains("not-the-password"), "{failed}");
        rustphp_secrets::keep_for_session(&key, ssh.password.as_deref().unwrap());
    }
}
