//! Guard rails for deletion. Everything here is deny-by-default:
//! a path must be inside `$HOME`, not in a protected area, not a symlink,
//! and (for permanent deletes) still match the artifact rule it was found by.

use crate::rules;
use std::path::{Component, Path, PathBuf};

/// Home-relative trees that are never touched (and never scanned for artifacts),
/// apart from the cache paths explicitly listed in `rules::RULES`.
/// Every hidden folder directly in $HOME (`~/.anything`) is protected too:
/// those hold tools, app plugins and config, not your projects.
pub const PROTECTED_HOME: &[&str] = &[
    "Library",
    "Applications",
    "miniconda3",
    "anaconda3",
    "miniforge3",
    "mambaforge",
    "micromamba",
];

/// Is this home-relative top-level name protected?
pub fn is_protected_top(name: &str) -> bool {
    name.starts_with('.') || PROTECTED_HOME.contains(&name)
}

/// Home-relative trees where moving things to the Trash by hand is fine
/// (individual cache folders, downloaded model files).
const TRASH_OK_HOME: &[&str] = &["Library/Caches", ".cache", ".lmstudio/models"];

/// Absolute system roots, refused even if `$HOME` were somehow set oddly.
const SYSTEM_ROOTS: &[&str] = &[
    "/System", "/usr", "/bin", "/sbin", "/etc", "/var", "/private", "/Library",
    "/Applications", "/opt", "/cores", "/dev", "/Volumes",
];

pub fn home_dir() -> Option<PathBuf> {
    let h = PathBuf::from(std::env::var_os("HOME")?);
    let h = h.canonicalize().ok()?;
    // Refuse a degenerate home like "/" or "/Users".
    if h.components().count() < 3 {
        return None;
    }
    Some(h)
}

/// Directory names below which we never flag artifacts.
pub fn suppresses_detection(name: &str) -> bool {
    matches!(name, "node_modules" | ".git" | "site-packages" | "dist-packages") || name.ends_with(".app")
}

/// Does `path` sit exactly where a cache rule says its cache lives?
fn is_cache_rule_path(artifact: u16, path: &Path, home: &Path) -> bool {
    let r = rules::rule(artifact);
    r.advice.is_none()
        && (r.home_rel.is_some_and(|rel| path == home.join(rel))
            || r.parent_rel.is_some_and(|rel| path.parent() == Some(&home.join(rel))))
}

/// Pure path checks (no filesystem access). Used to grey out rows in the UI
/// and as the first gate before deleting.
pub fn path_policy(path: &Path, home: &Path, artifact: Option<u16>) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("path is not absolute".into());
    }
    if let Some(cmd) = artifact.and_then(|a| rules::rule(a).advice) {
        return Err(format!("clean this with its own tool: {cmd}"));
    }
    if path
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err("path contains relative components".into());
    }
    for root in SYSTEM_ROOTS {
        if path.starts_with(root) {
            return Err(format!("system location ({root})"));
        }
    }
    let Ok(rel) = path.strip_prefix(home) else {
        return Err("outside your home folder".into());
    };
    let depth = rel.components().count();
    if depth == 0 {
        return Err("this is your home folder".into());
    }
    // Top-level home folders are off limits, unless a cache rule names that
    // exact folder (e.g. ~/.pub-cache).
    if depth == 1 && !artifact.is_some_and(|a| is_cache_rule_path(a, path, home)) {
        return Err("top-level home folders are protected".into());
    }
    if let Ok(exe) = std::env::current_exe() {
        if exe.starts_with(path) {
            return Err("contains this app".into());
        }
    }
    // Anything inside an installed package belongs to that package, e.g. global
    // installs under ~/.nvm or a venv's site-packages. Never pick at those.
    if let Some(c) = path.parent().and_then(|p| {
        p.components()
            .map(|c| c.as_os_str().to_string_lossy())
            .find(|c| matches!(c.as_ref(), "node_modules" | "site-packages" | "dist-packages"))
    }) {
        return Err(format!("inside an installed package ({c})"));
    }

    let top = rel.components().next().map(|c| c.as_os_str().to_string_lossy().into_owned());
    if let Some(p) = top.filter(|t| is_protected_top(t)) {
        let cache_ok = artifact.is_some_and(|a| is_cache_rule_path(a, path, home));
        let trash_ok = artifact.is_none()
            && TRASH_OK_HOME.iter().any(|t| rel.starts_with(t) && rel != Path::new(t));
        if !cache_ok && !trash_ok {
            return Err(format!("protected location (~/{p})"));
        }
    }
    Ok(())
}

/// Full check right before deleting: policy + live filesystem verification.
pub fn check_delete(
    path: &Path,
    home: &Path,
    artifact: Option<u16>,
    permanent: bool,
) -> Result<(), String> {
    path_policy(path, home, artifact)?;
    if permanent && artifact.is_none() {
        return Err("only detected artifacts can be deleted permanently; use Trash".into());
    }
    let md = path.symlink_metadata().map_err(|e| format!("cannot read: {e}"))?;
    if md.file_type().is_symlink() {
        return Err("is a symlink".into());
    }
    // Resolve any symlinked ancestors and make sure we still land in the same place.
    let real = path.canonicalize().map_err(|e| format!("cannot resolve: {e}"))?;
    if real != path {
        return Err("path resolves elsewhere (symlinked parent)".into());
    }
    if let Some(a) = artifact {
        rules::verify(a, path, home)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::RULES;

    fn h() -> PathBuf {
        PathBuf::from("/Users/test")
    }
    fn nm() -> Option<u16> {
        Some(0)
    }

    #[test]
    fn blocks_system_and_outside_home() {
        assert!(path_policy(Path::new("/System/Library"), &h(), None).is_err());
        assert!(path_policy(Path::new("/usr/local/lib/node_modules"), &h(), nm()).is_err());
        assert!(path_policy(Path::new("/Users/other/x/node_modules"), &h(), nm()).is_err());
        assert!(path_policy(Path::new("/Users/test"), &h(), None).is_err());
        assert!(path_policy(Path::new("/Users/test/Documents"), &h(), None).is_err());
        assert!(path_policy(Path::new("/Users/test/a/../../x"), &h(), None).is_err());
    }

    #[test]
    fn blocks_protected_home_areas() {
        let p = Path::new("/Users/test/.nvm/versions/node/v24/lib/node_modules/npm/node_modules");
        assert!(path_policy(p, &h(), nm()).is_err());
        let p = Path::new("/Users/test/.vscode/extensions/foo/node_modules");
        assert!(path_policy(p, &h(), nm()).is_err());
        let p = Path::new("/Users/test/Library/Application Support/Code/x/node_modules");
        assert!(path_policy(p, &h(), nm()).is_err());
        let p = Path::new("/Users/test/proj/node_modules/foo/node_modules");
        assert!(path_policy(p, &h(), nm()).is_err());
        // Any hidden folder in $HOME: app plugins, tool installs.
        let p = Path::new("/Users/test/.lmstudio/extensions/plugins/rag/node_modules");
        assert!(path_policy(p, &h(), nm()).is_err());
        let p = Path::new("/Users/test/miniconda3/envs/x/lib/python3.11/__pycache__");
        assert!(path_policy(p, &h(), None).is_err());
        let p = Path::new("/Users/test/code/app/.venv/lib/python3.11/site-packages/numpy/__pycache__");
        assert!(path_policy(p, &h(), None).is_err());
    }

    #[test]
    fn allows_projects_and_listed_caches() {
        assert!(path_policy(Path::new("/Users/test/code/app/node_modules"), &h(), nm()).is_ok());
        let npm = RULES.iter().position(|r| r.id == "npm-cache").map(|i| i as u16);
        assert!(path_policy(Path::new("/Users/test/.npm/_cacache"), &h(), npm).is_ok());
        // Cache rule only applies to its exact path.
        assert!(path_policy(Path::new("/Users/test/.npm/other"), &h(), npm).is_err());
        assert!(path_policy(Path::new("/Users/test/Library/Caches/foo"), &h(), None).is_ok());
        assert!(path_policy(Path::new("/Users/test/Library/Caches"), &h(), None).is_err());
        // ~/.cache contents are caches: files there can be trashed, the folder itself not.
        assert!(path_policy(Path::new("/Users/test/.cache/ojas/weights/m.awc"), &h(), None).is_ok());
        assert!(path_policy(Path::new("/Users/test/.cache"), &h(), None).is_err());
        let pubc = RULES.iter().position(|r| r.id == "pub-cache").map(|i| i as u16);
        assert!(path_policy(Path::new("/Users/test/.pub-cache"), &h(), pubc).is_ok());
        assert!(path_policy(Path::new("/Users/test/.pub-cache"), &h(), None).is_err());
        assert!(path_policy(Path::new("/Users/test/Downloads"), &h(), pubc).is_err());
    }
}
