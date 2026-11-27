//! Static include-library inputs, not a claim about a live interpreter's CWD
//! or include-path priority. Every configured spelling is tracked; lookups and
//! source keys use the proven canonical directory, with frozen aliases.
use super::*;
use rustphp_project::php::project_settings::{PhpProjectSettings, PROJECT_DIR_MACRO};
#[derive(Clone, Debug)]
pub(super) struct IncludeRoot {
    pub original: PathBuf,
    pub canonical: PathBuf,
}
fn add(
    reader: &mut Reader<'_>,
    base: &Path,
    source: &Path,
    raw: &str,
    expanded: &Path,
    roots: &mut Vec<IncludeRoot>,
) -> Result<(), CaptureError> {
    check(reader.token)?;
    let static_part = raw.strip_prefix(PROJECT_DIR_MACRO).unwrap_or(raw);
    if raw.trim().is_empty()
        || static_part.contains(['$', '%', '\0'])
        || raw.contains("://")
        || raw.starts_with('~')
    {
        return Err(error(
            CaptureErrorKind::Incomplete,
            Some(source.into()),
            format!("include_path entry is not a static directory: {raw:?}"),
        ));
    }
    if roots.len() >= 256 {
        return Err(error(
            CaptureErrorKind::Budget,
            Some(source.into()),
            "Configured include paths exceed 256 entries",
        ));
    }
    let original = absolute(base, expanded)?;
    reader.baseline(&original)?;
    let canonical = original.canonicalize_plain().map_err(|e| {
        error(
            CaptureErrorKind::Incomplete,
            Some(original.clone()),
            format!("Configured include_path directory is unavailable: {e}"),
        )
    })?;
    if !canonical.is_dir() {
        return Err(error(CaptureErrorKind::Incomplete,Some(original),"Configured include_path must be an inventoried directory; archives/Phar streams are unsupported"));
    }
    reader.baseline(&canonical)?;
    // Parent symlinks can change a configured root without changing its text.
    // Pin their payload/resolution as well as the directory identity.
    for ancestor in original.ancestors() {
        check(reader.token)?;
        if stamp(ancestor)?.is_some_and(|s| s.kind == 2) {
            reader.baseline(ancestor)?;
            let target = std::fs::read_link(ancestor).map_err(|e| {
                error(
                    CaptureErrorKind::Symlink,
                    Some(ancestor.into()),
                    e.to_string(),
                )
            })?;
            let resolved = ancestor.canonicalize_plain().map_err(|e| {
                error(
                    CaptureErrorKind::Symlink,
                    Some(ancestor.into()),
                    e.to_string(),
                )
            })?;
            let baseline = reader.baselines.get_mut(ancestor).unwrap();
            baseline.link_target = Some(target);
            baseline.resolved_link = Some(resolved);
        }
    }
    if !reader.allowed.contains(&canonical) {
        reader.allowed.push(canonical.clone());
    }
    // Preserve distinct configured aliases even when their canonical lookup
    // directory is equal. Snapshot lookup paths are deduplicated separately.
    if !roots
        .iter()
        .any(|r| r.original == original && r.canonical == canonical)
    {
        roots.push(IncludeRoot {
            original,
            canonical,
        });
    }
    Ok(())
}
pub(super) fn project(
    reader: &mut Reader<'_>,
    root: &Path,
    roots: &mut Vec<IncludeRoot>,
) -> Result<(), CaptureError> {
    let path = root.join(".rustphp/php.xml");
    reader.baseline(&path)?;
    if !path.is_file() && !reader.overlays.contains_key(&path) {
        return Ok(());
    }
    let text = reader.text(&path)?;
    if text.contains("<!DOCTYPE") || text.contains("<!ENTITY") {
        return Err(error(
            CaptureErrorKind::Configuration,
            Some(path),
            "PHP project settings entities/DTDs cannot establish include-path authority",
        ));
    }
    let settings = PhpProjectSettings::from_xml(&text).ok_or_else(|| {
        error(
            CaptureErrorKind::Configuration,
            Some(path.clone()),
            "Invalid PHP project settings XML; include paths cannot be captured",
        )
    })?;
    if settings.include_path.len() > 256 {
        return Err(error(
            CaptureErrorKind::Budget,
            Some(path),
            "PHP project include_path exceeds 256 entries",
        ));
    }
    let expanded = settings.include_path_dirs(root);
    for (raw, path_value) in settings.include_path.iter().zip(&expanded) {
        add(reader, root, &path, raw, path_value, roots)?;
    }
    Ok(())
}
pub(super) fn composer(
    reader: &mut Reader<'_>,
    value: &Value,
    base: &Path,
    source: &Path,
    roots: &mut Vec<IncludeRoot>,
) -> Result<(), CaptureError> {
    let Some(paths) = value.get("include-path") else {
        return Ok(());
    };
    let paths = paths.as_array().ok_or_else(|| {
        error(
            CaptureErrorKind::Configuration,
            Some(source.into()),
            "Composer include-path must be an array of literal directory strings",
        )
    })?;
    if paths.len() > 256 {
        return Err(error(
            CaptureErrorKind::Budget,
            Some(source.into()),
            "Composer include-path exceeds 256 entries",
        ));
    }
    for path in paths {
        let raw = path.as_str().ok_or_else(|| {
            error(
                CaptureErrorKind::Configuration,
                Some(source.into()),
                "Composer include-path entries must be literal directory strings",
            )
        })?;
        add(reader, base, source, raw, Path::new(raw), roots)?;
    }
    Ok(())
}
pub(super) fn lookup_paths(roots: &[IncludeRoot], project_root: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for root in roots {
        if !paths.contains(&root.canonical) {
            paths.push(root.canonical.clone());
        }
    }
    // A possible project-CWD candidate only, never runtime ordering evidence.
    if !paths.iter().any(|p| p == project_root) {
        paths.push(project_root.into());
    }
    paths
}
pub(super) fn is_library(path: &Path, roots: &[IncludeRoot]) -> bool {
    roots
        .iter()
        .any(|r| path.starts_with(&r.canonical) || path.starts_with(&r.original))
}

/// A local INI directory has already passed PHP-specific literal/path parsing.
pub(super) fn directory(
    reader: &mut Reader<'_>,
    source: &Path,
    directory: &Path,
    roots: &mut Vec<IncludeRoot>,
) -> Result<(), CaptureError> {
    add(
        reader,
        Path::new("/"),
        source,
        &directory.to_string_lossy(),
        directory,
        roots,
    )
}
