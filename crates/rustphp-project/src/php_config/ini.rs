//! php.ini support: the known directives (generated from the local PHP by
//! `scripts/gen-php-ini-directives.sh`: built-in defaults, changeability,
//! owning extension and the documentation comment of `php.ini-development`,
//! plus Xdebug 3's directives), a php.ini line model, directive and value
//! completion with documentation, value validation and Xdebug section
//! templates.

use std::ops::Range;
use std::path::Path;
use std::sync::OnceLock;

use serde::Deserialize;

#[path = "ini_versions.rs"]
mod ini_versions;

/// What values a directive takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueKind {
    /// `On`/`Off`, `1`/`0`, `yes`/`no`, `true`/`false`.
    Bool,
    Integer,
    /// Bytes with an optional `K`/`M`/`G` suffix (`128M`, `-1`).
    Size,
    /// An `E_*` constant expression (`E_ALL & ~E_DEPRECATED`).
    ErrorLevel,
    /// One of a fixed set (case-insensitive); comma-separated lists for
    /// `xdebug.mode`.
    Enum(&'static [&'static str]),
    Text,
}

/// A known php.ini directive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Directive {
    pub name: String,
    /// The built-in default (`""` when unset).
    pub default: String,
    /// Where it may be set: `all` (`ini_set` too), `perdir` (php.ini,
    /// `.user.ini`, `.htaccess`), `system` (php.ini only), `user`.
    pub access: String,
    /// `Core`, `opcache`, `session`, `xdebug`, …
    pub extension: String,
    /// From `php.ini-development` (or the Xdebug manual summary).
    pub doc: String,
    pub url: String,
    pub kind: ValueKind,
}

impl Directive {
    /// Markdown documentation for hovers and completion details.
    pub fn documentation(&self) -> String {
        self.documentation_for(DirectiveContext::default())
    }

    pub fn default_for(&self, context: DirectiveContext<'_>) -> &str {
        ini_versions::default_value(&self.name, context.version_id).unwrap_or(&self.default)
    }

    pub fn access_for(&self, context: DirectiveContext<'_>) -> &str {
        ini_versions::access(&self.name, context.version_id).unwrap_or(&self.access)
    }

    /// Context-aware defaults and lifecycle notes, without mutating the shared catalog.
    pub fn documentation_for(&self, context: DirectiveContext<'_>) -> String {
        let default = self.default_for(context);
        let mut out = format!("**{}** ({})", self.name, self.extension);
        if !self.doc.is_empty() {
            out.push_str("\n\n");
            out.push_str(&self.doc);
        }
        out.push_str(&format!(
            "\n\nDefault: `{}` · Changeable: {}",
            if default.is_empty() { "\"\"" } else { default },
            match self.access_for(context) {
                "system" => "php.ini only",
                "perdir" => "php.ini, .user.ini, .htaccess",
                "user" => ".user.ini, ini_set()",
                _ => "anywhere",
            }
        ));
        if let Some(note) = ini_versions::deprecation(&self.name, context.version_id) {
            out.push_str("\n\n");
            out.push_str(note);
        }
        if let Some(note) = ini_versions::lifecycle_note(&self.name, context.version_id) {
            out.push_str("\n\n");
            out.push_str(note);
        }
        if !self.url.is_empty() {
            out.push_str(&format!("\n\n{}", self.url));
        }
        out
    }

    /// The first line of the documentation.
    pub fn summary(&self) -> &str {
        self.doc.lines().next().unwrap_or("")
    }
}

/// Directive availability for a probed PHP interpreter. Unknown probe data
/// leaves the bundled catalog available rather than hiding valid directives.
#[derive(Clone, Copy, Debug, Default)]
pub struct DirectiveContext<'a> {
    pub version_id: Option<u32>,
    pub loaded_extensions: Option<&'a [String]>,
    pub zend_extensions: Option<&'a [String]>,
    pub xdebug_major: Option<u32>,
    pub user_ini: bool,
    /// Known probe SAPI; unavailable metadata leaves SAPI-specific guidance conditional.
    pub sapi: Option<&'a str>,
}

impl<'a> DirectiveContext<'a> {
    pub fn for_probe(info: &'a crate::php::probe::PhpInfo, path: &Path) -> Self {
        let version_id = (info.version_id != 0)
            .then_some(info.version_id)
            .or_else(|| {
                info.language_level().map(|level| {
                    let (major, minor) = level.version();
                    major * 10_000 + minor * 100
                })
            });
        let loaded_extensions = (!info.extensions.is_empty() || !info.zend_extensions.is_empty())
            .then_some(info.extensions.as_slice());
        Self {
            version_id,
            loaded_extensions,
            zend_extensions: loaded_extensions.map(|_| info.zend_extensions.as_slice()),
            xdebug_major: info.xdebug.as_ref().map(|debugger| debugger.major()),
            user_ini: is_user_ini(path),
            sapi: (!info.sapi.is_empty()).then_some(info.sapi.as_str()),
        }
    }

    pub fn for_path(path: &Path) -> Self {
        Self {
            user_ini: is_user_ini(path),
            ..Default::default()
        }
    }

    fn unavailable(&self, directive: &Directive) -> Option<String> {
        if self.user_ini && !matches!(directive.access_for(*self), "all" | "perdir" | "user") {
            return Some("cannot be set in .user.ini".into());
        }
        if let Some(current) = self.version_id {
            if let Some(minimum) = ini_versions::minimum_for(directive.name.as_str(), current) {
                if current < minimum {
                    return Some(format!(
                        "requires PHP {}",
                        if minimum % 100 == 0 {
                            format!("{}.{}", minimum / 10000, (minimum / 100) % 100)
                        } else {
                            format!(
                                "{}.{}.{}",
                                minimum / 10000,
                                (minimum / 100) % 100,
                                minimum % 100
                            )
                        }
                    ));
                }
            }
        }
        if directive.name == "fastcgi.script_path_encoded"
            && self.sapi.is_some_and(|sapi| sapi != "fpm-fcgi")
        {
            return Some("requires the PHP-FPM SAPI".into());
        }
        if let (Some(current), Some(removed)) = (
            self.version_id,
            ini_versions::first_unsupported(directive.name.as_str()),
        ) {
            if current >= removed {
                return Some(format!(
                    "removed in PHP {}.{}",
                    removed / 10_000,
                    (removed / 100) % 100
                ));
            }
        }
        if directive.extension.eq_ignore_ascii_case("Core") {
            return None;
        }
        if let Some(major) = self
            .xdebug_major
            .filter(|_| directive.extension.eq_ignore_ascii_case("xdebug"))
        {
            let legacy = XDEBUG_2_ONLY
                .iter()
                .any(|(name, _, _)| *name == directive.name.as_str());
            if legacy && major >= 3 {
                return Some("requires Xdebug 2".into());
            }
            if !legacy && major < 3 && !XDEBUG_SHARED.contains(&directive.name.as_str()) {
                return Some("requires Xdebug 3".into());
            }
        }
        if let Some(loaded) = self.loaded_extensions {
            if !loaded
                .iter()
                .chain(self.zend_extensions.into_iter().flatten())
                .any(|extension| {
                    extension.eq_ignore_ascii_case(&directive.extension)
                        || (directive.extension.eq_ignore_ascii_case("opcache")
                            && extension.eq_ignore_ascii_case("Zend OPcache"))
                })
            {
                return Some(format!("extension {} is not loaded", directive.extension));
            }
        }
        None
    }
}

fn is_user_ini(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case(".user.ini"))
}

#[derive(Deserialize)]
struct Generated {
    directives: Vec<GeneratedDirective>,
}

#[derive(Deserialize)]
struct GeneratedDirective {
    name: String,
    default: String,
    access: String,
    extension: String,
    doc: String,
    url: String,
}

const GENERATED: &str = include_str!("../../data/php_ini_directives.json");

/// `xdebug.mode` values.
pub const XDEBUG_MODES: &[&str] = &[
    "off", "develop", "coverage", "debug", "gcstats", "profile", "trace",
];

/// Xdebug 3 directives (the extension is usually not installed where the
/// list is generated); summaries after the Xdebug manual.
const XDEBUG: &[(&str, &str, &str)] = &[
    ("xdebug.mode", "develop", "Which features are enabled: off, develop, coverage, debug, gcstats, profile, trace (comma-separated)."),
    ("xdebug.start_with_request", "default", "Whether a debug session/profile/trace starts with every request: yes, no, trigger or default."),
    ("xdebug.client_host", "localhost", "The host the debugger client (the IDE) listens on."),
    ("xdebug.client_port", "9003", "The port the debugger client listens on."),
    ("xdebug.discover_client_host", "0", "Connect back to the address that made the HTTP request instead of xdebug.client_host."),
    ("xdebug.client_discovery_header", "HTTP_X_FORWARDED_FOR,REMOTE_ADDR", "Headers used to discover the client host."),
    ("xdebug.idekey", "", "The IDE key passed to the debugger client (and DBGp proxies)."),
    ("xdebug.trigger_value", "", "Restricts the XDEBUG_TRIGGER / XDEBUG_SESSION value that starts a session."),
    ("xdebug.log", "", "File Xdebug writes its diagnostic log to."),
    ("xdebug.log_level", "7", "How much the log contains: 0 (criticals) to 10 (debug)."),
    ("xdebug.output_dir", "/tmp", "Directory for profiler, trace and gc stats files."),
    ("xdebug.profiler_output_name", "cachegrind.out.%p", "File name pattern of profiler output."),
    ("xdebug.profiler_append", "0", "Append to an existing profiler file instead of overwriting it."),
    ("xdebug.trace_output_name", "trace.%c", "File name pattern of function traces."),
    ("xdebug.trace_format", "0", "Trace file format: 0 (human readable), 1 (machine readable), 2 (HTML)."),
    ("xdebug.trace_options", "0", "1 appends to existing trace files."),
    ("xdebug.collect_return", "0", "Write return values to function traces."),
    ("xdebug.collect_assignments", "0", "Write variable assignments to function traces."),
    ("xdebug.max_nesting_level", "512", "Maximum nesting level of functions before the script is aborted."),
    ("xdebug.max_stack_frames", "-1", "How many stack frames are shown in stack traces."),
    ("xdebug.var_display_max_children", "128", "Array children and object properties shown by var_dump and the debugger."),
    ("xdebug.var_display_max_data", "512", "Maximum string length shown by var_dump and the debugger."),
    ("xdebug.var_display_max_depth", "3", "Nesting depth shown by var_dump and the debugger."),
    ("xdebug.show_error_trace", "0", "Show a stack trace for errors caught by try/catch."),
    ("xdebug.show_exception_trace", "0", "Show a stack trace for every thrown exception."),
    ("xdebug.show_local_vars", "0", "Show local variables in stack traces."),
    ("xdebug.cli_color", "0", "Colorize var_dump and stack traces on the command line: 0, 1 or 2."),
    ("xdebug.dump_globals", "1", "Show superglobals configured with xdebug.dump.* in stack traces."),
    ("xdebug.dump_once", "1", "Dump superglobals only at the first error."),
    ("xdebug.dump_undefined", "0", "Also dump undefined superglobal entries."),
    ("xdebug.file_link_format", "", "Link format of file names in stack traces (e.g. an IDE URL)."),
    ("xdebug.filename_format", "...%s%n", "How file names are shown in stack traces."),
    ("xdebug.force_display_errors", "0", "Force display_errors on."),
    ("xdebug.force_error_reporting", "0", "Bitmask of error levels always reported."),
    ("xdebug.halt_level", "0", "Error levels converted to fatal errors."),
    ("xdebug.connect_timeout_ms", "200", "Timeout of the connection to the debugger client, in milliseconds."),
    ("xdebug.gc_stats_output_name", "gcstats.%p", "File name pattern of gc stats output."),
    ("xdebug.use_compression", "1", "Write compressed (gzip) profile and trace files."),
    ("xdebug.cloud_id", "", "Xdebug Cloud identifier."),
    ("xdebug.control_socket", "time:25", "Control socket for xdebug.ctrl (Linux): no, default or time:<ms>."),
    ("xdebug.scream", "0", "Disable the @ (shut-up) operator."),
];

const XDEBUG_2_ONLY: &[(&str, &str, &str)] = &[
    (
        "xdebug.remote_enable",
        "0",
        "Enable DBGp remote debugging (Xdebug 2).",
    ),
    (
        "xdebug.remote_autostart",
        "0",
        "Start debugging at the beginning of every request (Xdebug 2).",
    ),
    (
        "xdebug.remote_host",
        "localhost",
        "Debugger client host (Xdebug 2).",
    ),
    (
        "xdebug.remote_port",
        "9000",
        "Debugger client port (Xdebug 2).",
    ),
    (
        "xdebug.remote_connect_back",
        "0",
        "Connect to the HTTP requester's address (Xdebug 2).",
    ),
    (
        "xdebug.remote_log",
        "",
        "DBGp connection log file (Xdebug 2).",
    ),
    (
        "xdebug.profiler_enable",
        "0",
        "Profile every request (Xdebug 2).",
    ),
    (
        "xdebug.profiler_output_dir",
        "/tmp",
        "Directory for profiler output files (Xdebug 2).",
    ),
    (
        "xdebug.collect_params",
        "4",
        "Parameter detail in traces (Xdebug 2).",
    ),
];

/// Names supported by both Xdebug generations; other bundled settings are Xdebug 3 only.
const XDEBUG_SHARED: &[&str] = &[
    "xdebug.cli_color",
    "xdebug.collect_assignments",
    "xdebug.collect_return",
    "xdebug.dump_globals",
    "xdebug.dump_once",
    "xdebug.dump_undefined",
    "xdebug.file_link_format",
    "xdebug.force_display_errors",
    "xdebug.force_error_reporting",
    "xdebug.halt_level",
    "xdebug.idekey",
    "xdebug.max_nesting_level",
    "xdebug.max_stack_frames",
    "xdebug.profiler_output_name",
    "xdebug.scream",
    "xdebug.show_error_trace",
    "xdebug.show_exception_trace",
    "xdebug.show_local_vars",
    "xdebug.trace_format",
    "xdebug.trace_options",
    "xdebug.trace_output_name",
    "xdebug.var_display_max_children",
    "xdebug.var_display_max_data",
    "xdebug.var_display_max_depth",
];

const SIZE: &[&str] = &[
    "memory_limit",
    "post_max_size",
    "upload_max_filesize",
    "realpath_cache_size",
    "output_buffering",
    "fiber.stack_size",
    "zend.max_allowed_stack_size",
    "zend.reserved_stack_size",
    "opcache.jit_buffer_size",
];

const ENUMS: &[(&str, &[&str])] = &[
    (
        "display_errors",
        &["On", "Off", "stderr", "stdout", "1", "0"],
    ),
    ("zend.assertions", &["1", "0", "-1"]),
    (
        "session.save_handler",
        &["files", "redis", "memcached", "user", "sqlite"],
    ),
    ("session.cookie_samesite", &["", "Lax", "Strict", "None"]),
    (
        "session.serialize_handler",
        &["php", "php_binary", "php_serialize", "igbinary"],
    ),
    (
        "xdebug.start_with_request",
        &["yes", "no", "trigger", "default"],
    ),
    ("xdebug.mode", XDEBUG_MODES),
    (
        "opcache.jit",
        &[
            "disable", "off", "on", "tracing", "function", "1205", "1255", "1254", "1235",
        ],
    ),
    ("error_log_mode", &["0644", "0600", "0640", "0664", "0666"]),
    ("variables_order", &["EGPCS", "GPCS", "GPC", "EGPC"]),
    ("request_order", &["GP", "PG", "GPC"]),
];

/// Names whose `0`/`1` default is a number, not a switch.
fn looks_numeric(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    [
        "max",
        "size",
        "limit",
        "time",
        "ttl",
        "port",
        "level",
        "depth",
        "precision",
        "len",
        "count",
        "freq",
        "probability",
        "divisor",
        "lifetime",
        "num",
        "timeout",
        "interval",
        "bits",
        "flags",
        "consumption",
        "strings",
        "files",
        "revalidate",
        "accelerated",
        "_id",
        "children",
        "data",
        "backtrace",
        "lines",
        "stack",
        "check",
    ]
    .iter()
    .any(|hint| n.contains(hint))
}

fn kind_for(name: &str, default: &str) -> ValueKind {
    match name {
        "fatal_error_backtraces"
        | "opcache.file_cache_read_only"
        | "fastcgi.script_path_encoded" => return ValueKind::Bool,
        "max_memory_limit" => return ValueKind::Size,
        "memory_hard_limit_percent" => return ValueKind::Integer,
        _ => {}
    }
    if name == "session.hash_function" {
        return ValueKind::Text;
    }
    if name == "mbstring.func_overload" {
        return ValueKind::Integer;
    }
    if name == "error_reporting"
        || name.ends_with("halt_level")
        || name.ends_with("force_error_reporting")
    {
        return ValueKind::ErrorLevel;
    }
    if let Some((_, values)) = ENUMS.iter().find(|(n, _)| *n == name) {
        return ValueKind::Enum(values);
    }
    if SIZE.contains(&name) {
        return ValueKind::Size;
    }
    let d = default.trim();
    if matches!(d, "0" | "1" | "")
        && !looks_numeric(name)
        && !name.contains("dir")
        && !name.contains("file")
        && !name.contains("path")
        && !name.contains("name")
        && !name.contains("encoding")
        && !name.contains("charset")
    {
        if d.is_empty() {
            // Unset strings are also empty: only known switch-like names.
            let switches = [
                "display_",
                "log_errors",
                "html_errors",
                "enable",
                "allow_",
                "use_",
                "ignore_",
                "implicit_",
                "short_open_tag",
                "expose_php",
                "file_uploads",
                "report_",
                "assert",
                "strict",
                "auto_",
                "track_",
                "register_",
            ];
            if !switches.iter().any(|s| name.contains(s)) {
                return ValueKind::Text;
            }
        }
        return ValueKind::Bool;
    }
    if !d.is_empty()
        && d.trim_start_matches('-')
            .bytes()
            .all(|b| b.is_ascii_digit())
        && looks_numeric(name)
    {
        return ValueKind::Integer;
    }
    ValueKind::Text
}

/// Every known directive, sorted by name (generated core/extension list,
/// Xdebug's, and `extension` / `zend_extension`).
pub fn directives() -> &'static [Directive] {
    static ALL: OnceLock<Vec<Directive>> = OnceLock::new();
    ALL.get_or_init(|| {
        let generated: Generated = serde_json::from_str(GENERATED).unwrap_or(Generated {
            directives: Vec::new(),
        });
        let mut all: Vec<Directive> = generated
            .directives
            .into_iter()
            .map(|d| Directive {
                kind: kind_for(&d.name, &d.default),
                name: d.name,
                default: d.default,
                access: d.access,
                extension: d.extension,
                doc: d.doc,
                url: d.url,
            })
            .collect();
        for (name, default, doc) in XDEBUG.iter().chain(XDEBUG_2_ONLY) {
            if all.iter().any(|d| d.name == *name) {
                continue;
            }
            all.push(Directive {
                name: name.to_string(),
                default: default.to_string(),
                access: "system".into(),
                extension: "xdebug".into(),
                doc: doc.to_string(),
                url: format!("https://xdebug.org/docs/all_settings#{}", name.trim_start_matches("xdebug.")),
                kind: kind_for(name, default),
            });
        }
        for addition in ini_versions::ADDITIONS {
            if all.iter().any(|directive|directive.name==addition.name){continue;}
            all.push(Directive{name:addition.name.into(),default:addition.default.into(),access:addition.access.into(),extension:addition.extension.into(),doc:addition.doc.into(),url:addition.source.into(),kind:kind_for(addition.name,addition.default)});
        }
        for removed in ini_versions::REMOVALS {
            if all.iter().any(|directive| directive.name == removed.name) {
                continue;
            }
            all.push(Directive {
                name: removed.name.into(),
                default: removed.default.into(),
                access: removed.access.into(),
                extension: removed.extension.into(),
                doc: removed.doc.into(),
                url: removed.source.into(),
                kind: kind_for(removed.name, removed.default),
            });
        }
        for (name, doc) in [
            ("extension", "Loads a PHP extension at startup (`extension=mbstring` or a path to the shared library). May be repeated."),
            ("zend_extension", "Loads a Zend extension such as OPcache or Xdebug (`zend_extension=xdebug`). May be repeated."),
        ] {
            all.push(Directive {
                name: name.into(),
                default: String::new(),
                access: "system".into(),
                extension: "Core".into(),
                doc: doc.into(),
                url: "https://www.php.net/manual/en/ini.core.php#ini.extension".into(),
                kind: ValueKind::Text,
            });
        }
        all.sort_by(|a, b| a.name.cmp(&b.name));
        all
    })
}

/// A directive by name (case-insensitive, as PHP reads them).
pub fn directive(name: &str) -> Option<&'static Directive> {
    let name = name.trim();
    directives()
        .iter()
        .find(|d| d.name.eq_ignore_ascii_case(name))
}

/// Whether `path` is a PHP configuration file: `php.ini`, `php.ini-*`,
/// `php-cli.ini`, `.user.ini`, or an `.ini` in a PHP scan directory
/// (`conf.d`, `php.d`, `mods-available`).
pub fn is_php_ini(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    if lower == "php.ini" || lower.starts_with("php.ini-") || lower == ".user.ini" {
        return true;
    }
    if !lower.ends_with(".ini") {
        return false;
    }
    if lower.starts_with("php") || lower.contains("xdebug") || lower.contains("opcache") {
        return true;
    }
    path.parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .is_some_and(|dir| matches!(dir, "conf.d" | "php.d" | "mods-available"))
}

/// One `name = value` line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IniEntry {
    pub name: String,
    pub name_range: Range<usize>,
    /// The value without quotes and trailing comment.
    pub value: String,
    pub value_range: Range<usize>,
    /// The `[section]` it is in (`PHP`, `xdebug`, `PATH=/www`).
    pub section: Option<String>,
}

/// A syntax problem.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IniProblem {
    pub range: Range<usize>,
    pub message: String,
    /// `false`: a warning.
    pub error: bool,
}

/// Parses php.ini text (as PHP's ini scanner does for the common cases:
/// `;` comments, `[sections]`, `name = value`, quoted values, `${ENV}`).
pub fn parse(text: &str) -> (Vec<IniEntry>, Vec<IniProblem>) {
    let mut entries = Vec::new();
    let mut problems = Vec::new();
    let mut section = None;
    let mut offset = 0;
    for raw in text.split_inclusive('\n') {
        let line_start = offset;
        offset += raw.len();
        let line = raw.trim_end_matches(['\n', '\r']);
        let trimmed = line.trim_start();
        let lead = line.len() - trimmed.len();
        if trimmed.is_empty() || trimmed.starts_with(';') || trimmed.starts_with('#') {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('[') {
            match rest.find(']') {
                Some(end) => section = Some(rest[..end].trim().to_string()),
                None => problems.push(IniProblem {
                    range: line_start + lead..line_start + line.len(),
                    message: "Missing `]`".into(),
                    error: true,
                }),
            }
            continue;
        }
        let Some(eq) = trimmed.find('=') else {
            problems.push(IniProblem {
                range: line_start + lead..line_start + line.len(),
                message: "Expected `name = value`".into(),
                error: true,
            });
            continue;
        };
        let name = trimmed[..eq].trim_end();
        let name_start = line_start + lead;
        if name.is_empty() {
            problems.push(IniProblem {
                range: name_start..name_start + eq + 1,
                message: "Missing directive name".into(),
                error: true,
            });
            continue;
        }
        // The value: up to an unquoted `;`.
        let after = &trimmed[eq + 1..];
        let value_lead = after.len() - after.trim_start().len();
        let value_start = name_start + eq + 1 + value_lead;
        let body = after.trim_start();
        let mut quote: Option<char> = None;
        let mut end = body.len();
        for (i, c) in body.char_indices() {
            match (quote, c) {
                (None, '"' | '\'') => quote = Some(c),
                (Some(q), c) if c == q => quote = None,
                (None, ';') => {
                    end = i;
                    break;
                }
                _ => {}
            }
        }
        if let Some(q) = quote {
            problems.push(IniProblem {
                range: value_start..value_start + body.len(),
                message: format!("Unterminated {q}quoted value"),
                error: true,
            });
        }
        let raw_value = body[..end].trim_end();
        let value = raw_value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .or_else(|| {
                raw_value
                    .strip_prefix('\'')
                    .and_then(|v| v.strip_suffix('\''))
            })
            .unwrap_or(raw_value);
        entries.push(IniEntry {
            name: name.to_string(),
            name_range: name_start..name_start + name.len(),
            value: value.to_string(),
            value_range: value_start..value_start + raw_value.len(),
            section: section.clone(),
        });
    }
    (entries, problems)
}

const ERROR_CONSTANTS: &[&str] = &[
    "E_ALL",
    "E_ERROR",
    "E_RECOVERABLE_ERROR",
    "E_WARNING",
    "E_PARSE",
    "E_NOTICE",
    "E_STRICT",
    "E_DEPRECATED",
    "E_CORE_ERROR",
    "E_CORE_WARNING",
    "E_COMPILE_ERROR",
    "E_COMPILE_WARNING",
    "E_USER_ERROR",
    "E_USER_WARNING",
    "E_USER_NOTICE",
    "E_USER_DEPRECATED",
];

const BOOL_VALUES: &[&str] = &["On", "Off"];

/// Why a value does not fit the directive (`None` when it does). Values
/// using `${ENV}` substitution are not checked.
pub fn check_value(d: &Directive, value: &str) -> Option<String> {
    let v = value.trim();
    if v.contains("${") {
        return None;
    }
    let lower = v.to_ascii_lowercase();
    if d.name == "memory_hard_limit_percent" {
        return (v
            .parse::<i64>()
            .ok()
            .is_none_or(|value| value != -1 && value < 100))
        .then(|| {
            "memory_hard_limit_percent expects at least 100, or -1 for the automatic default".into()
        });
    }
    match d.kind {
        ValueKind::Bool => (!matches!(
            lower.as_str(),
            "" | "0" | "1" | "on" | "off" | "yes" | "no" | "true" | "false" | "none"
        ))
        .then(|| format!("`{}` expects On or Off, not `{v}`", d.name)),
        ValueKind::Integer => (!v
            .trim_start_matches(['-', '+'])
            .bytes()
            .all(|b| b.is_ascii_digit())
            || v.is_empty())
        .then(|| format!("`{}` expects an integer, not `{v}`", d.name)),
        ValueKind::Size => {
            let digits = v.strip_suffix(['k', 'K', 'm', 'M', 'g', 'G']).unwrap_or(v);
            let ok = !digits.is_empty() && digits.trim_start_matches('-').bytes().all(|b| b.is_ascii_digit())
                // output_buffering also takes On/Off.
                || (d.name == "output_buffering" && matches!(lower.as_str(), "on" | "off"));
            (!ok).then(|| format!("`{}` expects a size such as 128M, not `{v}`", d.name))
        }
        ValueKind::ErrorLevel => {
            let mut word = String::new();
            let mut bad = None;
            for c in v.chars().chain(std::iter::once(' ')) {
                if c.is_ascii_alphanumeric() || c == '_' {
                    word.push(c);
                    continue;
                }
                if !word.is_empty() {
                    let ok = word.bytes().all(|b| b.is_ascii_digit())
                        || ERROR_CONSTANTS.contains(&word.as_str());
                    if !ok && bad.is_none() {
                        bad = Some(word.clone());
                    }
                    word.clear();
                }
                if !(c.is_whitespace() || "~&|^!()".contains(c)) && bad.is_none() {
                    bad = Some(c.to_string());
                }
            }
            bad.map(|b| format!("`{b}` is not an error level constant (E_ALL, E_NOTICE, …)"))
        }
        ValueKind::Enum(values) => {
            let parts: Vec<&str> = if d.name == "xdebug.mode" {
                v.split(',').map(str::trim).collect()
            } else {
                vec![v]
            };
            parts
                .iter()
                .find(|p| !values.iter().any(|x| x.eq_ignore_ascii_case(p)))
                .map(|p| {
                    format!(
                        "`{p}` is not a valid value for `{}` ({})",
                        d.name,
                        values
                            .iter()
                            .filter(|x| !x.is_empty())
                            .copied()
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                })
        }
        ValueKind::Text => None,
    }
}

/// Validates php.ini text using the bundled catalog when interpreter metadata
/// is unavailable.
pub fn validate(text: &str) -> Vec<IniProblem> {
    validate_for(text, DirectiveContext::default())
}

/// Validates syntax and values against a probed interpreter and ini file kind.
pub fn validate_for(text: &str, context: DirectiveContext<'_>) -> Vec<IniProblem> {
    let (entries, mut problems) = parse(text);
    let extensions: Vec<&str> = directives().iter().map(|d| d.extension.as_str()).collect();
    for e in &entries {
        let name = e.name.trim_end_matches("[]");
        match directive(name) {
            Some(d) => {
                if let Some(reason) = context.unavailable(d) {
                    problems.push(IniProblem {
                        range: e.name_range.clone(),
                        message: format!("`{name}` {reason}"),
                        error: false,
                    });
                } else {
                    if let Some(message) = check_value(d, &e.value) {
                        problems.push(IniProblem {
                            range: e.value_range.clone(),
                            message,
                            error: false,
                        });
                    }
                    if let Some(note) = ini_versions::deprecation(&d.name, context.version_id) {
                        problems.push(IniProblem {
                            range: e.name_range.clone(),
                            message: note.into(),
                            error: false,
                        });
                    }
                    if let Some(note) = ini_versions::ineffective(&d.name, context.version_id) {
                        problems.push(IniProblem {
                            range: e.name_range.clone(),
                            message: note.into(),
                            error: false,
                        });
                    }
                    if let Some(note) = ini_versions::conditional_deprecation(
                        &d.name,
                        context.version_id,
                        text.get(e.value_range.clone()).unwrap_or(&e.value),
                        context.sapi,
                    ) {
                        problems.push(IniProblem {
                            range: e.value_range.clone(),
                            message: note.into(),
                            error: false,
                        });
                    }
                    if context.version_id.is_some_and(|version| version >= 80500) {
                        let module = e
                            .value
                            .rsplit(['/', '\\'])
                            .next()
                            .unwrap_or("")
                            .to_ascii_lowercase();
                        if name.eq_ignore_ascii_case("zend_extension")
                            && matches!(
                                module.as_str(),
                                "opcache" | "opcache.so" | "php_opcache.dll"
                            )
                        {
                            problems.push(IniProblem{range:e.value_range.clone(),message:"OPcache is built into PHP 8.5; remove its zend_extension loading directive".into(),error:false});
                        }
                    }
                }
            }
            None => {
                // Directives of extensions the list does not cover (apcu.*,
                // redis.*) are not reported.
                let prefix = name.split('.').next().unwrap_or("");
                let known_prefix = name.contains('.')
                    && (extensions.iter().any(|x| x.eq_ignore_ascii_case(prefix))
                        || directives()
                            .iter()
                            .any(|d| d.name.starts_with(&format!("{prefix}."))));
                if !name.contains('.') || known_prefix {
                    problems.push(IniProblem {
                        range: e.name_range.clone(),
                        message: format!("Unknown directive `{name}`"),
                        error: false,
                    });
                }
            }
        }
    }
    problems.sort_by_key(|p| p.range.start);
    problems
}

/// A completion proposal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IniCompletion {
    pub label: String,
    pub insert: String,
    pub detail: String,
    /// Replaces `start..offset`.
    pub start: usize,
}

/// Completion using the bundled catalog when interpreter metadata is unknown.
pub fn complete(text: &str, offset: usize) -> Vec<IniCompletion> {
    complete_for(text, offset, DirectiveContext::default())
}

/// Completion filtered by the interpreter's version and loaded extensions.
pub fn complete_for(
    text: &str,
    offset: usize,
    context: DirectiveContext<'_>,
) -> Vec<IniCompletion> {
    let offset = offset.min(text.len());
    let line_start = text[..offset].rfind('\n').map_or(0, |i| i + 1);
    let before = &text[line_start..offset];
    let trimmed = before.trim_start();
    if trimmed.starts_with(';') || trimmed.starts_with('[') {
        return Vec::new();
    }
    match before.find('=') {
        None => {
            let start = line_start + (before.len() - trimmed.len());
            let prefix = trimmed.to_ascii_lowercase();
            directives()
                .iter()
                .filter(|d| context.unavailable(d).is_none())
                .filter(|d| d.name.to_ascii_lowercase().starts_with(&prefix))
                .map(|d| IniCompletion {
                    label: d.name.clone(),
                    insert: format!("{} = ", d.name),
                    detail: if d.summary().is_empty() {
                        format!("default {}", d.default_for(context))
                    } else {
                        d.summary().to_string()
                    },
                    start,
                })
                .collect()
        }
        Some(eq) => {
            let name = before[..eq].trim();
            let Some(d) = directive(name).filter(|d| context.unavailable(d).is_none()) else {
                return Vec::new();
            };
            let value_text = &before[eq + 1..];
            // Complete the last word (error level expressions, mode lists).
            let word_start = value_text
                .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
                .map_or(0, |i| i + 1);
            let start = line_start + eq + 1 + word_start;
            let prefix = value_text[word_start..].to_ascii_lowercase();
            let values: Vec<String> = match d.kind {
                ValueKind::Bool => BOOL_VALUES.iter().map(|s| s.to_string()).collect(),
                ValueKind::ErrorLevel => ERROR_CONSTANTS.iter().map(|s| s.to_string()).collect(),
                ValueKind::Enum(values) => values
                    .iter()
                    .filter(|v| !v.is_empty())
                    .map(|s| s.to_string())
                    .collect(),
                ValueKind::Integer if d.name == "memory_hard_limit_percent" => {
                    ["-1", "100", "150", "200"]
                        .iter()
                        .map(|value| value.to_string())
                        .collect()
                }
                ValueKind::Size => ["128M", "256M", "512M", "1G", "-1"]
                    .iter()
                    .map(|s| s.to_string())
                    .collect(),
                _ if d.name == "extension" || d.name == "zend_extension" => {
                    let mut names: Vec<String> = directives()
                        .iter()
                        .map(|x| x.extension.to_ascii_lowercase())
                        .filter(|x| x != "core")
                        .collect();
                    names.extend(
                        [
                            "mbstring",
                            "intl",
                            "pdo_mysql",
                            "pdo_pgsql",
                            "sodium",
                            "zip",
                            "gd",
                            "curl",
                            "openssl",
                            "xdebug",
                            "opcache",
                            "redis",
                            "apcu",
                        ]
                        .map(String::from),
                    );
                    names.sort();
                    names.dedup();
                    names
                }
                _ => vec![d.default_for(context).to_string()]
                    .into_iter()
                    .filter(|v| !v.is_empty())
                    .collect(),
            };
            values
                .into_iter()
                .filter(|v| v.to_ascii_lowercase().starts_with(&prefix))
                .map(|v| IniCompletion {
                    detail: if v == d.default_for(context) {
                        "default".into()
                    } else {
                        String::new()
                    },
                    insert: v.clone(),
                    label: v,
                    start,
                })
                .collect()
        }
    }
}

/// The directive whose name is at `offset` (for documentation hovers).
pub fn directive_at(text: &str, offset: usize) -> Option<&'static Directive> {
    let (entries, _) = parse(text);
    let e = entries
        .iter()
        .find(|e| e.name_range.start <= offset && offset <= e.name_range.end)?;
    directive(e.name.trim_end_matches("[]"))
}

/// Directive documentation only when this interpreter accepts the directive.
pub fn directive_at_for(
    text: &str,
    offset: usize,
    context: DirectiveContext<'_>,
) -> Option<&'static Directive> {
    directive_at(text, offset).filter(|directive| context.unavailable(directive).is_none())
}

/// Xdebug 3 section templates: `(title, text)`.
pub fn xdebug_templates() -> Vec<(&'static str, String)> {
    let section = |mode: &str, extra: &str| {
        format!("[xdebug]\nzend_extension=xdebug\nxdebug.mode={mode}\n{extra}")
    };
    vec![
        (
            "Step debugging",
            section(
                "debug",
                "xdebug.start_with_request=trigger\nxdebug.client_host=localhost\nxdebug.client_port=9003\nxdebug.idekey=RUSTPHP\n",
            ),
        ),
        (
            "Step debugging (Docker)",
            section(
                "debug",
                "xdebug.start_with_request=yes\nxdebug.client_host=host.docker.internal\nxdebug.client_port=9003\nxdebug.discover_client_host=0\n",
            ),
        ),
        (
            "Profiling",
            section("profile", "xdebug.start_with_request=trigger\nxdebug.output_dir=/tmp/xdebug\nxdebug.profiler_output_name=cachegrind.out.%p\n"),
        ),
        ("Code coverage", section("coverage", "")),
        (
            "Function tracing",
            section("trace", "xdebug.start_with_request=trigger\nxdebug.output_dir=/tmp/xdebug\nxdebug.trace_format=1\n"),
        ),
        (
            "Development helpers",
            section("develop", "xdebug.max_nesting_level=512\nxdebug.var_display_max_depth=5\nxdebug.show_exception_trace=0\n"),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_directives_load_with_docs_and_kinds() {
        let all = directives();
        assert!(all.len() > 250, "{}", all.len());
        let memory = directive("memory_limit").unwrap();
        assert_eq!(memory.default, "128M");
        assert_eq!(memory.kind, ValueKind::Size);
        assert!(memory.doc.contains("memory"));
        assert_eq!(
            directive("display_errors").unwrap().kind,
            ValueKind::Enum(ENUMS[0].1)
        );
        assert_eq!(
            directive("error_reporting").unwrap().kind,
            ValueKind::ErrorLevel
        );
        assert_eq!(
            directive("max_execution_time").unwrap().kind,
            ValueKind::Integer
        );
        assert_eq!(directive("short_open_tag").unwrap().kind, ValueKind::Bool);
        assert_eq!(directive("opcache.enable").unwrap().extension, "opcache");
        assert_eq!(directive("xdebug.mode").unwrap().extension, "xdebug");
        assert!(directive("extension").is_some());
        assert!(directive("MEMORY_LIMIT").is_some());
        assert!(memory.documentation().contains("Default: `128M`"));
    }

    #[test]
    fn recognizes_php_ini_files() {
        for yes in [
            "/etc/php/8.4/cli/php.ini",
            "php.ini-development",
            "/www/.user.ini",
            "/etc/php/8.4/cli/conf.d/20-xdebug.ini",
            "/etc/php.d/redis.ini",
            "php-cli.ini",
        ] {
            assert!(is_php_ini(Path::new(yes)), "{yes}");
        }
        for no in ["setup.cfg", "tox.ini", "/p/config.ini", "pytest.ini"] {
            assert!(!is_php_ini(Path::new(no)), "{no}");
        }
    }

    #[test]
    fn parses_lines_sections_quotes_and_comments() {
        let text = "[PHP]\nmemory_limit = 256M ; more\nerror_log = \"/var/log/php; errors.log\"\n; comment\n[xdebug]\nxdebug.mode=debug\nbroken line\nopen = \"x\n";
        let (entries, problems) = parse(text);
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].value, "256M");
        assert_eq!(&text[entries[0].value_range.clone()], "256M");
        assert_eq!(entries[1].value, "/var/log/php; errors.log");
        assert_eq!(entries[2].section.as_deref(), Some("xdebug"));
        assert_eq!(problems.len(), 2);
        assert!(problems[0].message.contains("name = value"));
        assert!(problems[1].message.contains("Unterminated"));
    }

    #[test]
    fn validates_values_and_names() {
        let text = "memory_limit = lots\ndisplay_errors = maybe\nerror_reporting = E_ALL & ~E_DEPRECATD\nshort_open_tag = Off\nmax_execution_time = 30s\nxdebug.mode = debug,profile,bogus\nmemroy_limit = 1M\nredis.timeout = 3\nopcache.enabel = 1\nupload_max_filesize = ${UPLOAD}\nextension=mbstring\nextension=intl\n";
        let problems = validate(text);
        let found: Vec<(&str, &str)> = problems
            .iter()
            .map(|p| (&text[p.range.clone()], p.message.as_str()))
            .collect();
        assert_eq!(found.len(), 7, "{found:#?}");
        assert!(found[0].0 == "lots" && found[0].1.contains("size"));
        assert!(found[1].0 == "maybe");
        assert!(found[2].1.contains("E_DEPRECATD"));
        assert!(found[3].0 == "30s" && found[3].1.contains("integer"));
        assert!(found[4].1.contains("bogus"));
        assert!(found[5].0 == "memroy_limit" && found[5].1.contains("Unknown"));
        assert_eq!(found[6].0, "opcache.enabel");
        // `opcache.enabel` is a typo of a known extension's directive.
        let typo = validate("opcache.enabel = 1\n");
        assert_eq!(typo.len(), 1);
    }

    #[test]
    fn completes_names_and_values() {
        let names = complete("memory_l", 8);
        assert_eq!(names[0].label, "memory_limit");
        assert_eq!(names[0].insert, "memory_limit = ");
        assert_eq!(names[0].start, 0);
        let text = "[x]\ndisplay_errors = O";
        let values = complete(text, text.len());
        assert_eq!(
            values.iter().map(|v| v.label.as_str()).collect::<Vec<_>>(),
            ["On", "Off"]
        );
        assert_eq!(values[0].start, text.len() - 1);
        let text = "error_reporting = E_ALL & ~E_DEP";
        let values = complete(text, text.len());
        assert_eq!(values[0].label, "E_DEPRECATED");
        let text = "xdebug.mode = debug,pro";
        assert_eq!(complete(text, text.len())[0].label, "profile");
        assert!(complete("; memory", 8).is_empty());
        let text = "extension=mbst";
        assert_eq!(complete(text, text.len())[0].label, "mbstring");
        assert_eq!(
            directive_at("memory_limit = 1M", 3).unwrap().name,
            "memory_limit"
        );
    }

    #[test]
    fn interpreter_probe_filters_version_and_extension_directives() {
        let info = crate::php::probe::PhpInfo {
            version: "7.4.33".into(),
            version_id: 70433,
            extensions: vec![
                "Core".into(),
                "standard".into(),
                "session".into(),
                "opcache".into(),
            ],
            ..Default::default()
        };
        let context = DirectiveContext::for_probe(&info, Path::new("php.ini"));
        assert_eq!(context.version_id, Some(70433));
        assert!(complete_for("memory_l", 8, context)
            .iter()
            .any(|completion| completion.label == "memory_limit"));
        let jit = complete_for("opcache.j", 9, context);
        assert!(jit.is_empty(), "{jit:?}");
        assert!(complete_for("fiber.", 6, context).is_empty());
        assert!(complete_for("xdebug.mode", 11, context).is_empty());
        let text = "opcache.jit=on\nxdebug.mode=debug\nmemroy_limit=1M\n";
        let problems = validate_for(text, context);
        assert_eq!(problems.len(), 3, "{problems:?}");
        assert!(problems[0].message.contains("requires PHP 8.0"));
        assert!(problems[1].message.contains("not loaded"));
        assert!(problems[2].message.contains("Unknown directive"));
        assert!(directive_at_for(text, 2, context).is_none());
        assert!(directive_at_for("memory_limit=128M", 2, context).is_some());
    }

    #[test]
    fn user_ini_and_zend_extension_probe_limit_completions() {
        let info = crate::php::probe::PhpInfo {
            version: "8.4.1".into(),
            version_id: 80401,
            extensions: vec!["Core".into(), "standard".into()],
            zend_extensions: vec!["Xdebug".into()],
            xdebug: Some(crate::php::probe::XdebugInfo {
                version: "3.4.0".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let full = DirectiveContext::for_probe(&info, Path::new("php.ini"));
        assert_eq!(complete_for("xdebug.mo", 10, full)[0].label, "xdebug.mode");
        assert!(complete_for("opcache.enable", 14, full).is_empty());
        assert!(validate_for("xdebug.mode=debug\n", full).is_empty());
        let user = DirectiveContext::for_probe(&info, Path::new(".user.ini"));
        assert!(complete_for("extension", 9, user).is_empty());
        assert!(complete_for("xdebug.mode", 11, user).is_empty());
        assert!(!complete_for("memory_l", 8, user).is_empty());
        let problems = validate_for("extension=mbstring\nxdebug.mode=debug\n", user);
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems
            .iter()
            .all(|problem| problem.message.contains(".user.ini")));
        let mut with_opcache = info.clone();
        with_opcache.zend_extensions.push("Zend OPcache".into());
        let opcache = DirectiveContext::for_probe(&with_opcache, Path::new("php.ini"));
        assert!(!complete_for("opcache.enable", 14, opcache).is_empty());
        let mut legacy = info.clone();
        legacy.xdebug.as_mut().unwrap().version = "2.9.8".into();
        let legacy_context = DirectiveContext::for_probe(&legacy, Path::new("php.ini"));
        assert!(complete_for("xdebug.mode", 11, legacy_context).is_empty());
        assert!(validate_for("xdebug.mode=debug", legacy_context)[0]
            .message
            .contains("requires Xdebug 3"));
    }

    #[test]
    fn probed_xdebug_generation_selects_legacy_and_shared_directives() {
        let mut info = crate::php::probe::PhpInfo {
            version: "7.4.33".into(),
            version_id: 70433,
            zend_extensions: vec!["Xdebug".into()],
            xdebug: Some(crate::php::probe::XdebugInfo {
                version: "2.9.8".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let old = DirectiveContext::for_probe(&info, Path::new("php.ini"));
        assert_eq!(directive("xdebug.remote_port").unwrap().default, "9000");
        assert_eq!(complete_for("xdebug.remote_", 14, old).len(), 6);
        assert!(complete_for("xdebug.max_nesting_level", 24, old)
            .iter()
            .any(|item| item.label == "xdebug.max_nesting_level"));
        assert!(validate_for("xdebug.remote_enable=On\nxdebug.remote_port=9000\n", old).is_empty());
        assert!(validate_for("xdebug.mode=debug\n", old)[0]
            .message
            .contains("requires Xdebug 3"));

        info.xdebug.as_mut().unwrap().version = "3.4.0".into();
        let modern = DirectiveContext::for_probe(&info, Path::new("php.ini"));
        assert!(complete_for("xdebug.remote_", 14, modern).is_empty());
        assert!(validate_for("xdebug.remote_enable=1\n", modern)[0]
            .message
            .contains("requires Xdebug 2"));
        assert!(validate_for("xdebug.max_nesting_level=512\n", modern).is_empty());
        assert!(complete_for("xdebug.mode", 11, modern)
            .iter()
            .any(|item| item.label == "xdebug.mode"));
    }

    #[test]
    fn unknown_probe_uses_bundled_catalog_and_version_banner_fallback() {
        let unknown = DirectiveContext::for_path(Path::new("php.ini"));
        assert!(!complete_for("opcache.j", 9, unknown).is_empty());
        assert!(!complete_for("xdebug.mo", 10, unknown).is_empty());
        assert!(validate_for("opcache.jit=on\n", unknown).is_empty());
        let info = crate::php::probe::PhpInfo {
            version: "8.2.13".into(),
            extensions: vec!["Core".into(), "standard".into()],
            ..Default::default()
        };
        let context = DirectiveContext::for_probe(&info, Path::new("php.ini"));
        assert_eq!(context.version_id, Some(80200));
        assert!(!complete_for("fiber.stack", 11, context).is_empty());
        assert!(complete_for("zend.max_allowed_stack", 22, context).is_empty());
    }

    #[test]
    fn bundled_php_version_boundaries_match_known_directives() {
        for rule in ini_versions::INTRODUCTIONS {
            let entry =
                directive(rule.name).expect("versioned name must be in the bundled catalog");
            assert_eq!(ini_versions::minimum(&entry.name), Some(rule.version_id));
        }
        assert!(directives()
            .iter()
            .filter(|entry| entry.name == "opcache.jit" || entry.name.starts_with("opcache.jit_"))
            .all(|entry| ini_versions::minimum(&entry.name) == Some(80000)));
        assert_eq!(ini_versions::minimum("memory_limit"), None);
    }

    #[test]
    fn php_version_filters_completion_docs_and_validation_at_release_boundaries() {
        let mut info = crate::php::probe::PhpInfo {
            extensions: vec!["Core".into(), "session".into(), "opcache".into()],
            ..Default::default()
        };
        for (name, value, before, after) in [
            ("session.cookie_samesite", "Lax", 70299, 70300),
            ("opcache.preload", "/app/preload.php", 70399, 70400),
            ("opcache.preload_user", "www-data", 70399, 70400),
            ("opcache.jit_hot_loop", "64", 70499, 80000),
            ("zend.exception_string_param_max_len", "64", 70499, 80000),
            ("fiber.stack_size", "128K", 80099, 80100),
            ("zend.max_allowed_stack_size", "256K", 80299, 80300),
        ] {
            info.version_id = before;
            let prior = DirectiveContext::for_probe(&info, Path::new("php.ini"));
            assert!(complete_for(name, name.len(), prior).is_empty(), "{name}");
            assert!(
                directive_at_for(&format!("{name}={value}"), 2, prior).is_none(),
                "{name}"
            );
            let warning = validate_for(&format!("{name}={value}"), prior);
            assert_eq!(warning.len(), 1, "{name}: {warning:?}");
            assert!(
                warning[0].message.contains("requires PHP"),
                "{name}: {warning:?}"
            );

            info.version_id = after;
            let current = DirectiveContext::for_probe(&info, Path::new("php.ini"));
            assert!(
                complete_for(name, name.len(), current)
                    .iter()
                    .any(|item| item.label == name),
                "{name}"
            );
            assert!(
                directive_at_for(&format!("{name}={value}"), 2, current).is_some(),
                "{name}"
            );
            assert!(
                validate_for(&format!("{name}={value}"), current).is_empty(),
                "{name}"
            );
        }
    }

    #[test]
    fn user_ini_access_and_unknown_probe_fallback_survive_version_filtering() {
        let mut info = crate::php::probe::PhpInfo {
            version_id: 70400,
            extensions: vec!["Core".into(), "session".into(), "opcache".into()],
            ..Default::default()
        };
        let user = DirectiveContext::for_probe(&info, Path::new(".user.ini"));
        assert!(complete_for("opcache.jit", 11, user).is_empty());
        assert!(validate_for("opcache.jit=off", user)[0]
            .message
            .contains("requires PHP 8.0"));
        assert!(validate_for("session.cookie_samesite=Lax", user).is_empty());
        info.version_id = 80000;
        let user = DirectiveContext::for_probe(&info, Path::new(".user.ini"));
        assert!(validate_for("opcache.jit=off", user).is_empty());
        assert!(validate_for("opcache.preload=/app/preload.php", user)[0]
            .message
            .contains("cannot be set in .user.ini"));
        let unknown = DirectiveContext::for_path(Path::new(".user.ini"));
        assert!(validate_for("opcache.jit=off", unknown).is_empty());
        assert!(complete_for("fiber.stack_size", 16, unknown)
            .iter()
            .any(|item| item.label == "fiber.stack_size"));
    }

    #[test]
    fn php_80_removals_hide_legacy_core_and_extension_directives() {
        let mut info = crate::php::probe::PhpInfo {
            version_id: 70433,
            extensions: vec!["Core".into(), "mbstring".into()],
            ..Default::default()
        };
        for (name, value) in [("track_errors", "On"), ("mbstring.func_overload", "2")] {
            let old = DirectiveContext::for_probe(&info, Path::new("php.ini"));
            let text = format!("{name}={value}");
            assert!(complete_for(name, name.len(), old)
                .iter()
                .any(|item| item.label == name));
            let legacy = directive_at_for(&text, 2, old).unwrap();
            assert!(legacy.documentation().contains("removed in PHP 8.0"));
            assert!(
                validate_for(&text, old)
                    .iter()
                    .any(|problem| problem.message.contains("Deprecated in PHP 7.2")),
                "{name}"
            );

            info.version_id = 80000;
            let current = DirectiveContext::for_probe(&info, Path::new("php.ini"));
            assert!(complete_for(name, name.len(), current).is_empty());
            assert!(directive_at_for(&text, 2, current).is_none());
            let problems = validate_for(&text, current);
            assert_eq!(problems.len(), 1, "{name}: {problems:?}");
            assert_eq!(problems[0].range, 0..name.len());
            assert!(problems[0].message.contains("removed in PHP 8.0"));
            info.version_id = 70433;
        }
        let overloaded = directive("mbstring.func_overload").unwrap();
        assert_eq!(overloaded.kind, ValueKind::Integer);
        assert_eq!(overloaded.access, "system");
        assert_eq!(directive("track_errors").unwrap().access, "all");
        assert!(ini_versions::REMOVALS
            .iter()
            .all(|rule| { directive(rule.name).is_some_and(|entry| entry.url == rule.source) }));
    }

    #[test]
    fn removal_probe_fallback_and_user_ini_access_stay_distinct() {
        let mut info = crate::php::probe::PhpInfo {
            version_id: 70433,
            extensions: vec!["Core".into(), "mbstring".into()],
            ..Default::default()
        };
        let old = DirectiveContext::for_probe(&info, Path::new(".user.ini"));
        assert!(validate_for("track_errors=On", old)
            .iter()
            .any(|problem| problem.message.contains("Deprecated in PHP 7.2")));
        assert!(validate_for("mbstring.func_overload=2", old)[0]
            .message
            .contains("cannot be set in .user.ini"));
        info.version_id = 80400;
        let new = DirectiveContext::for_probe(&info, Path::new(".user.ini"));
        assert!(validate_for("track_errors=On", new)[0]
            .message
            .contains("removed in PHP 8.0"));
        assert!(validate_for("mbstring.func_overload=2", new)[0]
            .message
            .contains("cannot be set in .user.ini"));

        let unknown = DirectiveContext::for_path(Path::new("php.ini"));
        assert!(complete_for("track_err", 9, unknown)
            .iter()
            .any(|item| item.label == "track_errors"));
        assert!(validate_for("track_errors=On\nmbstring.func_overload=2\n", unknown).is_empty());
        let unknown_user = DirectiveContext::for_path(Path::new(".user.ini"));
        assert!(validate_for("track_errors=On", unknown_user).is_empty());
        assert!(complete_for("mbstring.func_overload", 22, unknown_user).is_empty());
    }

    #[test]
    fn xdebug_templates_are_valid_ini() {
        for (title, text) in xdebug_templates() {
            assert!(validate(&text).is_empty(), "{title}: {:?}", validate(&text));
            assert!(text.starts_with("[xdebug]"));
        }
    }
}

#[cfg(test)]
#[path = "ini_php85_tests.rs"]
mod php85_tests;

#[cfg(test)]
#[path = "ini_history_tests.rs"]
mod history_tests;
