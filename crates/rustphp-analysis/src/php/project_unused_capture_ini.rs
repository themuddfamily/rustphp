//! Local INI source facts, never evidence of the active SAPI configuration.
//! Ordinary sections are organizational; PATH/HOST conditional contexts are
//! unioned without claiming activation or runtime precedence. `.`/empty only
//! retain the snapshot's already documented possible project-CWD candidate.
use super::*;

fn unavailable(path: &Path, message: &str) -> CaptureError {
    error(CaptureErrorKind::Incomplete, Some(path.into()), message)
}
pub(super) fn is_ini(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|n| n == "php.ini" || n == ".user.ini")
}
fn literal(raw: &str, path: &Path) -> Result<String, CaptureError> {
    let raw = raw.trim();
    if raw.contains("<?")
        || raw.contains("eval(")
        || raw.contains("<!ENTITY")
        || raw.contains("<!DOCTYPE")
    {
        return Err(unavailable(
            path,
            "Executable/entity input cannot establish local INI path authority",
        ));
    }
    let quote = raw.chars().next().filter(|c| matches!(c, '\'' | '"'));
    let quoted = quote.is_some();
    let value = if let Some(quote) = quote {
        let rest = &raw[1..];
        let Some(end) = rest.find(quote) else {
            return Err(unavailable(
                path,
                "Unterminated/multiline INI include_path is not statically proven",
            ));
        };
        let tail = rest[end + 1..].trim_start();
        if !tail.is_empty() && !tail.starts_with(';') {
            return Err(unavailable(
                path,
                "INI include_path expressions/concatenation are unsupported",
            ));
        }
        // Escaped quotes, interpolation and variable/constant evaluation need
        // PHP's runtime scanner; never approximate them using host environment.
        if rest[..end].ends_with('\\') {
            return Err(unavailable(
                path,
                "Ambiguous escaped INI include_path quote",
            ));
        }
        rest[..end].to_owned()
    } else {
        let value = raw.split(';').next().unwrap_or("").trim();
        if value.contains(['\'', '"']) {
            return Err(unavailable(
                path,
                "INI include_path constant/quoted expressions are unsupported",
            ));
        }
        if matches!(
            value.to_ascii_lowercase().as_str(),
            "none" | "null" | "off" | "false" | "no"
        ) {
            String::new()
        } else {
            value.to_owned()
        }
    };
    // `|&()~` are expression operators only outside quotes; inside a quoted value they
    // are literal (Windows 8.3 names such as `C:\PROGRA~1\php` contain `~`).
    let operators: &[char] = if quoted {
        &['$', '\0', '\r', '\n']
    } else {
        &['$', '\0', '\r', '\n', '|', '&', '(', ')', '~']
    };
    if value.contains(operators) || value.contains("://") {
        return Err(unavailable(
            path,
            "INI include_path has environment, expression, or stream-dependent paths",
        ));
    }
    Ok(value)
}
/// Parse only statically literal local include directories. No getenv, PHP
/// constants, remote platform mapping, relative-CWD or active-config inference.
pub(super) fn paths(source: &str, path: &Path) -> Result<Vec<PathBuf>, CaptureError> {
    if source.contains("<?")
        || source.contains("eval(")
        || source.contains("<!ENTITY")
        || source.contains("<!DOCTYPE")
    {
        return Err(unavailable(
            path,
            "Executable/entity INI source is not a proven static configuration",
        ));
    }
    let mut context = String::new();
    let mut final_values = BTreeMap::new();
    for line in source.trim_start_matches('\u{feff}').lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with([';', '#']) {
            continue;
        }
        if line.starts_with('[') {
            let Some(end) = line.find(']') else {
                return Err(unavailable(
                    path,
                    "Malformed INI section prevents include_path resolution",
                ));
            };
            let tail = line[end + 1..].trim_start();
            if !tail.is_empty() && !tail.starts_with(';') {
                return Err(unavailable(path, "Malformed INI section suffix"));
            }
            let section = &line[1..end];
            context = if section.get(..5).is_some_and(|prefix| {
                prefix.eq_ignore_ascii_case("PATH=") || prefix.eq_ignore_ascii_case("HOST=")
            }) {
                section.to_owned()
            } else {
                String::new()
            };
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            if line.starts_with("include_path") {
                return Err(unavailable(path, "Malformed INI include_path directive"));
            }
            continue;
        };
        if key.trim() == "include_path" {
            // Validate quoting now: a malformed multi-line value cannot be
            // treated as a harmless overridden assignment on another line.
            let parsed = literal(value, path);
            if parsed.as_ref().err().is_some_and(|e| {
                e.message.contains("Unterminated") || e.message.contains("Ambiguous escaped")
            }) {
                return parsed.map(|_| vec![]);
            }
            final_values.insert(context.clone(), value.to_owned());
        } else if key
            .trim()
            .strip_prefix("include_path")
            .is_some_and(|rest| rest.trim_start().starts_with('['))
            || key
                .trim()
                .trim_matches(['\'', '"'])
                .eq_ignore_ascii_case("include_path")
        {
            return Err(unavailable(
                path,
                "Array/quoted/noncanonical INI include_path keys are not statically proven",
            ));
        }
    }
    let mut paths = Vec::new();
    for value in final_values.values() {
        let value = literal(value, path)?;
        let separator = if cfg!(windows) { ';' } else { ':' };
        for entry in value.split(separator) {
            // Preserve spaces within quoted names. Empty and dot mean an
            // unknown runtime CWD, not the directory containing this INI.
            if entry.is_empty() || entry == "." {
                continue;
            }
            let candidate = PathBuf::from(entry);
            if !candidate.is_absolute() || (!cfg!(windows) && entry.contains('\\')) {
                return Err(unavailable(path, "INI include_path requires proven absolute local directories; relative CWD/foreign-platform paths are unavailable"));
            }
            if !paths.contains(&candidate) {
                paths.push(candidate);
            }
            if paths.len() > 256 {
                return Err(error(
                    CaptureErrorKind::Budget,
                    Some(path.into()),
                    "INI include_path exceeds 256 directories",
                ));
            }
        }
    }
    Ok(paths)
}
/// Discover physical INIs and unsaved INIs inside the proven source universe.
/// New libraries can reveal additional overlays; each configuration is read once.
pub(super) fn expand(
    reader: &mut Reader<'_>,
    roots: &mut Vec<include_paths::IncludeRoot>,
    seen: &mut BTreeSet<PathBuf>,
    physical: Option<&Path>,
) -> Result<(), CaptureError> {
    let mut pending: BTreeSet<PathBuf> = physical.into_iter().map(Path::to_path_buf).collect();
    let mut scanned_roots = usize::MAX;
    loop {
        if scanned_roots != reader.allowed.len() {
            check(reader.token)?;
            pending.extend(
                reader
                    .overlays
                    .keys()
                    .filter(|p| {
                        is_ini(p)
                            && reader.allowed.iter().any(|root| p.starts_with(root))
                            && !seen.contains(*p)
                    })
                    .cloned(),
            );
            scanned_roots = reader.allowed.len();
        }
        let Some(path) = pending.pop_first() else {
            break;
        };
        if !seen.insert(path.clone()) {
            continue;
        }
        check(reader.token)?;
        let text = reader.text(&path)?;
        for directory in paths(&text, &path)? {
            include_paths::directory(reader, &path, &directory, roots)?;
        }
    }
    Ok(())
}

/// Proven include-path directives are source-location metadata, not external
/// callable expressions. Keep all other configuration subject to the existing
/// external-reference safety checks, including raw PHP/eval text.
pub(super) fn reference_context(source: &str) -> String {
    source
        .lines()
        .filter(|line| {
            !line
                .trim_start()
                .split_once('=')
                .is_some_and(|(key, _)| key.trim() == "include_path")
        })
        .collect::<Vec<_>>()
        .join("\n")
}
