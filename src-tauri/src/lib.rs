pub mod fsread;
pub mod rules;
pub mod safety;
pub mod scan;

use scan::{ArtifactRow, Ctx, Found, LargeFile, Tree, ViewNode};
use serde::Serialize;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager, State};

#[derive(Default)]
struct AppState {
    tree: Arc<RwLock<Option<Tree>>>,
    scan: Mutex<Option<Arc<Ctx>>>,
}

#[derive(Serialize, Clone)]
struct Progress {
    files: u64,
    dirs: u64,
    bytes: u64,
    errors: u64,
    elapsed_ms: u64,
    current: String,
    /// Artifacts discovered since the previous progress event.
    found: Vec<Found>,
}

#[derive(Serialize, Clone)]
struct Done {
    root: String,
    cancelled: bool,
    #[serde(flatten)]
    progress: Progress,
    artifacts: usize,
}

fn progress(ctx: &Ctx, start: Instant, sent: &mut usize) -> Progress {
    let found = {
        let f = ctx.found.lock().unwrap();
        let new = f[(*sent).min(f.len())..].to_vec();
        *sent = f.len();
        new
    };
    Progress {
        current: ctx.current.lock().map(|c| c.clone()).unwrap_or_default(),
        found,
        files: ctx.files.load(Relaxed),
        dirs: ctx.dirs.load(Relaxed),
        bytes: ctx.bytes.load(Relaxed),
        errors: ctx.errors.load(Relaxed),
        elapsed_ms: start.elapsed().as_millis() as u64,
    }
}

#[tauri::command]
fn home_dir() -> Option<String> {
    safety::home_dir().map(|p| p.to_string_lossy().into_owned())
}

#[tauri::command]
fn start_scan(app: AppHandle, state: State<AppState>, path: String) -> Result<(), String> {
    let root = PathBuf::from(&path)
        .canonicalize()
        .map_err(|e| format!("{path}: {e}"))?;
    if !root.is_dir() {
        return Err(format!("{path} is not a folder"));
    }
    let mut slot = state.scan.lock().unwrap();
    if let Some(prev) = slot.as_ref() {
        prev.cancel.store(true, Relaxed);
    }
    let home = safety::home_dir();
    let ctx = Arc::new(Ctx::new(home.as_deref()));
    *slot = Some(ctx.clone());
    drop(slot);

    let tree_slot = state.tree.clone();
    std::thread::Builder::new()
        .name("scan-main".into())
        .stack_size(64 * 1024 * 1024)
        .spawn(move || {
            let start = Instant::now();
            let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
            {
                let (ctx, app, done) = (ctx.clone(), app.clone(), done.clone());
                std::thread::spawn(move || {
                    let mut sent = 0;
                    while !done.load(Relaxed) {
                        let _ = app.emit("scan-progress", progress(&ctx, start, &mut sent));
                        std::thread::sleep(Duration::from_millis(100));
                    }
                });
            }
            let pool = scan::make_pool();
            let tree = pool.install(|| scan::scan(&ctx, &root));
            done.store(true, Relaxed);
            let cancelled = ctx.cancel.load(Relaxed);
            // The UI fetches the full artifact list after this, so skip `found`.
            let mut skip_found = usize::MAX;
            let payload = Done {
                root: root.to_string_lossy().into_owned(),
                cancelled,
                progress: progress(&ctx, start, &mut skip_found),
                artifacts: tree.artifacts.len(),
            };
            if !cancelled {
                *tree_slot.write().unwrap() = Some(tree);
            }
            let _ = app.emit("scan-done", payload);
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
fn cancel_scan(state: State<AppState>) {
    if let Some(ctx) = state.scan.lock().unwrap().as_ref() {
        ctx.cancel.store(true, Relaxed);
    }
}

#[tauri::command]
fn get_view(state: State<AppState>, id: u32, depth: u8) -> Result<ViewNode, String> {
    let guard = state.tree.read().unwrap();
    let tree = guard.as_ref().ok_or("no scan yet")?;
    if id as usize >= tree.nodes.len() || tree.is_deleted(id) {
        return Err("item no longer exists".into());
    }
    // Hide slivers smaller than 0.05% of the current view.
    let min = tree.nodes[id as usize].size / 2000;
    Ok(tree.view(id, depth.min(4), min))
}

#[derive(Serialize)]
struct Crumb {
    id: u32,
    name: String,
}

#[tauri::command]
fn get_crumbs(state: State<AppState>, id: u32) -> Result<Vec<Crumb>, String> {
    let guard = state.tree.read().unwrap();
    let tree = guard.as_ref().ok_or("no scan yet")?;
    let mut out = Vec::new();
    let mut cur = id;
    while cur != scan::NO_PARENT && (cur as usize) < tree.nodes.len() {
        let n = &tree.nodes[cur as usize];
        out.push(Crumb { id: cur, name: n.name.to_string() });
        cur = n.parent;
    }
    out.reverse();
    Ok(out)
}

#[tauri::command]
fn get_path(state: State<AppState>, id: u32) -> Result<String, String> {
    let guard = state.tree.read().unwrap();
    let tree = guard.as_ref().ok_or("no scan yet")?;
    Ok(tree.path_of(id).to_string_lossy().into_owned())
}

#[tauri::command]
async fn get_artifacts(
    state: State<'_, AppState>,
    under: Option<u32>,
) -> Result<Vec<ArtifactRow>, String> {
    let tree = state.tree.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let guard = tree.read().unwrap();
        let tree = guard.as_ref().ok_or("no scan yet")?;
        Ok(tree.artifact_rows(safety::home_dir().as_deref(), under))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(serde::Deserialize)]
struct DeleteReq {
    id: u32,
    path: String,
}

#[tauri::command]
async fn get_large_files(
    state: State<'_, AppState>,
    min_size: u64,
    under: Option<u32>,
) -> Result<Vec<LargeFile>, String> {
    let tree = state.tree.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let guard = tree.read().unwrap();
        let tree = guard.as_ref().ok_or("no scan yet")?;
        Ok(tree.large_files(safety::home_dir().as_deref(), min_size.max(1), under, 2000))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Serialize)]
struct DeleteResult {
    id: u32,
    path: String,
    ok: bool,
    freed: u64,
    error: Option<String>,
}

#[tauri::command]
async fn delete_items(
    app: AppHandle,
    state: State<'_, AppState>,
    items: Vec<DeleteReq>,
    permanent: bool,
    exclude: Vec<String>,
) -> Result<Vec<DeleteResult>, String> {
    let tree = state.tree.clone();
    let log_dir = app.path().app_log_dir().ok();
    tauri::async_runtime::spawn_blocking(move || {
        let home = safety::home_dir().ok_or("cannot determine home folder; deletion disabled")?;
        let exclude: Vec<PathBuf> = exclude
            .iter()
            .filter(|e| !e.trim().is_empty())
            .map(|e| match e.trim().strip_prefix("~") {
                Some(rest) => home.join(rest.trim_start_matches('/')),
                None => PathBuf::from(e.trim()),
            })
            .collect();

        // Snapshot targets under a read lock; do the slow IO without holding it.
        // Each request names the path the UI showed. Ids are only meaningful
        // within one scan, so a mismatch means the tree changed: refuse.
        let targets: Vec<(u32, PathBuf, Option<u16>, u64, Result<(), String>)> = {
            let guard = tree.read().unwrap();
            let t = guard.as_ref().ok_or("no scan yet")?;
            items
                .iter()
                .map(|req| {
                    let id = req.id;
                    let live = id != 0 && (id as usize) < t.nodes.len() && !t.is_deleted(id);
                    if !live {
                        return (id, PathBuf::from(&req.path), None, 0, Err("no longer in the scan".into()));
                    }
                    let n = &t.nodes[id as usize];
                    let path = t.path_of(id);
                    let ok = if path.as_os_str() == req.path.as_str() {
                        Ok(())
                    } else {
                        Err("scan changed since this was selected; rescan".into())
                    };
                    (id, path, n.artifact, n.size, ok)
                })
                .collect()
        };

        let trash_ctx = make_trash_ctx();
        let mut results = Vec::with_capacity(targets.len());
        for (id, path, artifact, size, matches) in targets {
            let res = matches
                .and_then(|_| excluded(&path, &exclude))
                .and_then(|_| safety::check_delete(&path, &home, artifact, permanent))
                .and_then(|_| {
                if permanent {
                    let md = path.symlink_metadata().map_err(|e| e.to_string())?;
                    // std's remove_dir_all never follows symlinks.
                    if md.is_dir() {
                        std::fs::remove_dir_all(&path)
                    } else {
                        std::fs::remove_file(&path)
                    }
                    .map_err(|e| e.to_string())
                } else {
                    trash_ctx.delete(&path).map_err(|e| e.to_string())
                }
            });
            results.push(DeleteResult {
                id,
                path: path.to_string_lossy().into_owned(),
                ok: res.is_ok(),
                freed: if res.is_ok() { size } else { 0 },
                error: res.err(),
            });
        }

        {
            let mut guard = tree.write().unwrap();
            if let Some(t) = guard.as_mut() {
                for r in results.iter().filter(|r| r.ok) {
                    t.remove(r.id);
                }
            }
        }
        if let Some(dir) = log_dir {
            log_deletions(&dir, &results, permanent);
        }
        Ok(results)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// User "Never touch" list: refuse the path itself, anything inside it, and
/// any ancestor (deleting a parent would take the excluded folder with it).
fn excluded(path: &std::path::Path, exclude: &[PathBuf]) -> Result<(), String> {
    match exclude.iter().find(|ex| path.starts_with(ex) || ex.starts_with(path)) {
        Some(ex) => Err(format!("on your Never touch list ({})", ex.display())),
        None => Ok(()),
    }
}

#[derive(Serialize)]
struct DiskInfo {
    total: u64,
    available: u64,
}

#[tauri::command]
fn disk_info(path: Option<String>) -> Result<DiskInfo, String> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let p = PathBuf::from(path.unwrap_or_else(|| "/".into()));
    let c = CString::new(p.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    let mut st: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(c.as_ptr(), &mut st) } != 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let bs = st.f_bsize as u64;
    Ok(DiskInfo { total: st.f_blocks as u64 * bs, available: st.f_bavail as u64 * bs })
}

/// Dev/testing aid: scan this folder on launch (`RECLAIM_AUTOSCAN=/path`).
#[tauri::command]
fn autoscan_path() -> Option<String> {
    std::env::var("RECLAIM_AUTOSCAN").ok().filter(|p| !p.is_empty())
}

/// Common places people keep code, for the start screen.
#[tauri::command]
fn suggest_folders() -> Vec<String> {
    let Some(home) = safety::home_dir() else { return Vec::new() };
    ["Projects", "projects", "Developer", "code", "Code", "dev", "src", "repos", "work", "workspace", "git", "GitHub"]
        .iter()
        .map(|d| home.join(d))
        .filter(|p| p.is_dir())
        .map(|p| p.to_string_lossy().into_owned())
        .collect()
}

fn make_trash_ctx() -> trash::TrashContext {
    #[allow(unused_mut)]
    let mut ctx = trash::TrashContext::default();
    #[cfg(target_os = "macos")]
    {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        // Uses NSFileManager: fast, and needs no Finder automation permission.
        ctx.set_delete_method(DeleteMethod::NsFileManager);
    }
    ctx
}

fn log_deletions(dir: &std::path::Path, results: &[DeleteResult], permanent: bool) {
    let _ = std::fs::create_dir_all(dir);
    let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("deletions.log"))
    else {
        return;
    };
    let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let mode = if permanent { "delete" } else { "trash" };
    for r in results {
        let status = if r.ok { "ok".to_string() } else { format!("refused: {}", r.error.as_deref().unwrap_or("")) };
        let _ = writeln!(f, "{ts}\t{mode}\t{}\t{}\t{status}", r.freed, r.path);
    }
}

#[tauri::command]
fn reveal(state: State<AppState>, id: u32) -> Result<(), String> {
    let path = {
        let guard = state.tree.read().unwrap();
        guard.as_ref().ok_or("no scan yet")?.path_of(id)
    };
    #[cfg(target_os = "macos")]
    std::process::Command::new("open").arg("-R").arg(&path).spawn().map_err(|e| e.to_string())?;
    #[cfg(not(target_os = "macos"))]
    let _ = path;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::default())
        .invoke_handler(tauri::generate_handler![
            home_dir,
            start_scan,
            cancel_scan,
            get_view,
            get_crumbs,
            get_path,
            get_artifacts,
            get_large_files,
            delete_items,
            disk_info,
            suggest_folders,
            autoscan_path,
            reveal
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
