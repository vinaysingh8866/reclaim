//! Parallel directory scanner and the in-memory size tree.

use crate::fsread::{list, DirFd, Entry, EntryKind};
use crate::rules::{self, RULES};
use crate::safety;
use dashmap::DashSet;
use rayon::prelude::*;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

/// Files smaller than this are folded into one "small files" node per folder,
/// which keeps memory bounded on trees with millions of files.
const KEEP_FILE_MIN: u64 = 1024 * 1024;

/// Paths never descended into when scanning from `/`.
const SKIP_ABS: &[&str] = &[
    "/System/Volumes",
    "/Volumes",
    "/dev",
    "/net",
    "/home",
    "/private/var/vm",
    "/.vol",
    "/.MobileBackups",
    "/.Spotlight-V100",
    "/.fseventsd",
];

pub struct Ctx {
    pub cancel: AtomicBool,
    pub files: AtomicU64,
    pub dirs: AtomicU64,
    pub bytes: AtomicU64,
    pub errors: AtomicU64,
    seen_inodes: DashSet<u64>,
    skip: HashSet<PathBuf>,
    /// Absolute path -> rule index for path rules (global caches).
    cache_paths: HashMap<PathBuf, u16>,
    /// Absolute paths under which name rules are not applied.
    no_detect: HashSet<PathBuf>,
    home: Option<PathBuf>,
    /// Absolute folder -> parent rule matching each of its children.
    parent_rules: HashMap<PathBuf, u16>,
    /// Folders that contain a cache path (e.g. ~/.cache/huggingface). Parent
    /// rules skip these so the specific rule deeper down still applies.
    cache_ancestors: HashSet<PathBuf>,
    /// Artifacts found so far, in discovery order (for live progress).
    pub found: Mutex<Vec<Found>>,
    /// A recently visited folder, sampled for the progress display.
    pub current: Mutex<String>,
}

#[derive(Serialize, Clone)]
pub struct Found {
    pub path: String,
    pub rule: &'static str,
    pub label: &'static str,
    pub size: u64,
}

impl Ctx {
    pub fn new(home: Option<&Path>) -> Self {
        let mut cache_paths = HashMap::new();
        let mut parent_rules = HashMap::new();
        let mut cache_ancestors = HashSet::new();
        let mut no_detect = HashSet::new();
        if let Some(home) = home {
            for (i, r) in RULES.iter().enumerate() {
                if let Some(rel) = r.home_rel {
                    cache_paths.insert(home.join(rel), i as u16);
                }
                if let Some(rel) = r.parent_rel {
                    parent_rules.insert(home.join(rel), i as u16);
                }
            }
            for p in cache_paths.keys() {
                cache_ancestors.extend(p.ancestors().skip(1).map(Path::to_path_buf));
            }
            for p in safety::PROTECTED_HOME {
                no_detect.insert(home.join(p));
            }
        }
        Ctx {
            cancel: AtomicBool::new(false),
            files: AtomicU64::new(0),
            dirs: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
            errors: AtomicU64::new(0),
            seen_inodes: DashSet::new(),
            skip: SKIP_ABS.iter().map(PathBuf::from).collect(),
            cache_paths,
            no_detect,
            home: home.map(Path::to_path_buf),
            parent_rules,
            cache_ancestors,
            found: Mutex::new(Vec::new()),
            current: Mutex::new(String::new()),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum NodeKind {
    Dir,
    File,
    /// Aggregate of small files in a folder.
    Small,
}

struct TmpNode {
    name: Box<str>,
    size: u64,
    items: u64,
    kind: NodeKind,
    artifact: Option<u16>,
    /// Project last-modified time (secs), only set for artifacts.
    modified: u64,
    children: Vec<TmpNode>,
}

/// Per-thread progress tallies, flushed to the shared atomics in batches so
/// scan threads don't all contend on the same cache lines.
#[derive(Default)]
struct Tally {
    files: u64,
    bytes: u64,
    dirs: u64,
}

thread_local! {
    static TALLY: std::cell::RefCell<Tally> = Default::default();
}

fn tally(ctx: &Ctx, files: u64, bytes: u64, path: &Path) {
    TALLY.with(|t| {
        let mut t = t.borrow_mut();
        t.files += files;
        t.bytes += bytes;
        t.dirs += 1;
        if t.dirs >= 64 {
            flush_tally(ctx, &mut t);
            if let Ok(mut cur) = ctx.current.try_lock() {
                *cur = path.to_string_lossy().into_owned();
            }
        }
    });
}

fn flush_tally(ctx: &Ctx, t: &mut Tally) {
    ctx.files.fetch_add(t.files, Relaxed);
    ctx.bytes.fetch_add(t.bytes, Relaxed);
    ctx.dirs.fetch_add(t.dirs, Relaxed);
    *t = Tally::default();
}

fn keep_name(kind: EntryKind, size: u64, name: &[u8]) -> bool {
    match kind {
        EntryKind::Dir => true,
        EntryKind::File => size >= KEEP_FILE_MIN || rules::is_marker(name),
        _ => false,
    }
}

/// Result of scanning one directory.
#[derive(Default)]
struct Scanned {
    children: Vec<TmpNode>,
    size: u64,
    items: u64,
    /// Content rule this directory matched from its own listing.
    self_rule: Option<u16>,
}

fn scan_dir(
    ctx: &Ctx,
    dir: &DirFd,
    path: &Path,
    expected: Option<u32>,
    in_artifact: bool,
    suppressed: bool,
) -> Scanned {
    if ctx.cancel.load(Relaxed) {
        return Scanned::default();
    }
    let mut entries: Vec<Entry> = Vec::new();
    if list(dir, expected, keep_name, &mut entries).is_err() {
        ctx.errors.fetch_add(1, Relaxed);
        return Scanned::default();
    }
    // A folder can identify itself as a cache (e.g. a Cargo target dir with a
    // custom name). Everything below it then belongs to that artifact.
    let self_rule = if in_artifact || suppressed { None } else { rules::detect_by_contents(&entries) };
    let in_artifact = in_artifact || self_rule.is_some();

    let mut out = Vec::new();
    let (mut total, mut items) = (0u64, 0u64);
    let (mut small_size, mut small_count) = (0u64, 0u64);
    let mut subdirs: Vec<&Entry> = Vec::new();
    let mut file_bytes = 0u64;
    let mut file_count = 0u64;

    for e in &entries {
        match e.kind {
            EntryKind::File => {
                // Count hard-linked files once.
                let size = if e.nlink > 1 && !ctx.seen_inodes.insert(e.ino) { 0 } else { e.size };
                file_bytes += size;
                file_count += 1;
                if size >= KEEP_FILE_MIN {
                    out.push(TmpNode {
                        name: e.name.clone(),
                        size,
                        items: 1,
                        kind: NodeKind::File,
                        artifact: None,
                        modified: 0,
                        children: Vec::new(),
                    });
                } else {
                    small_size += size;
                    small_count += 1;
                }
            }
            EntryKind::Dir if !e.mount_point => subdirs.push(e),
            _ => {}
        }
    }
    tally(ctx, file_count, file_bytes, path);
    total += file_bytes;
    items += file_count;
    if small_count > 0 {
        out.push(TmpNode {
            name: format!("{small_count} small files").into(),
            size: small_size,
            items: small_count,
            kind: NodeKind::Small,
            artifact: None,
            modified: 0,
            children: Vec::new(),
        });
    }

    let dir_nodes: Vec<TmpNode> = subdirs
        .par_iter()
        .filter_map(|e| {
            let child = path.join(&*e.name);
            if ctx.skip.contains(&child) {
                return None;
            }
            let mut artifact = None;
            if !in_artifact {
                artifact = ctx.cache_paths.get(&child).copied();
                if artifact.is_none() && !ctx.cache_ancestors.contains(&child) {
                    artifact = ctx.parent_rules.get(path).copied();
                }
                if artifact.is_none() && !suppressed {
                    artifact = rules::detect_by_name(path, &e.name, &entries);
                }
            }
            let child_suppressed = suppressed
                || safety::suppresses_detection(&e.name)
                || ctx.no_detect.contains(&child)
                || (ctx.home.as_deref() == Some(path) && safety::is_protected_top(&e.name));
            let child_in_artifact = in_artifact || artifact.is_some();
            let sub = if e.entry_count == Some(0) {
                // Known-empty folders need no syscalls at all.
                tally(ctx, 0, 0, &child);
                Scanned::default()
            } else {
                match dir.open_child(&e.name) {
                    Ok(fd) => scan_dir(ctx, &fd, &child, e.entry_count, child_in_artifact, child_suppressed),
                    Err(_) => {
                        ctx.errors.fetch_add(1, Relaxed);
                        Scanned::default()
                    }
                }
            };
            let Scanned { children, size, items: n, self_rule } = sub;
            let artifact = artifact.or(self_rule);
            let mut modified = 0;
            if let Some(a) = artifact {
                let r = rules::rule(a);
                modified = artifact_mtime(r, path, &child).unwrap_or(0);
                if size > 0 {
                    ctx.found.lock().unwrap().push(Found {
                        path: child.to_string_lossy().into_owned(),
                        rule: r.id,
                        label: r.label,
                        size,
                    });
                }
            }
            Some(TmpNode {
                name: e.name.clone(),
                size,
                items: n,
                kind: NodeKind::Dir,
                artifact,
                modified,
                children,
            })
        })
        .collect();

    for d in dir_nodes {
        total += d.size;
        items += d.items;
        out.push(d);
    }
    Scanned { children: out, size: total, items, self_rule }
}

pub struct Node {
    pub name: Box<str>,
    pub parent: u32,
    pub size: u64,
    pub items: u64,
    pub kind: NodeKind,
    pub artifact: Option<u16>,
    pub first_child: u32,
    pub n_children: u32,
    pub deleted: bool,
}

pub struct Tree {
    pub root: PathBuf,
    pub nodes: Vec<Node>,
    pub artifacts: Vec<u32>,
    /// Artifact node id -> project last-modified time (secs since epoch).
    pub art_modified: HashMap<u32, u64>,
}

pub const NO_PARENT: u32 = u32::MAX;

/// Scan `root` (must be canonical) and build the tree. Runs on the caller's
/// rayon pool; call from inside `pool.install` to control parallelism.
pub fn scan(ctx: &Ctx, root: &Path) -> Tree {
    let suppressed = ctx.no_detect.contains(root);
    let Scanned { children, size, items, .. } = match DirFd::open(root) {
        Ok(fd) => scan_dir(ctx, &fd, root, None, false, suppressed),
        Err(_) => {
            ctx.errors.fetch_add(1, Relaxed);
            Scanned::default()
        }
    };
    // Flush what each worker still holds (and this thread, if it isn't one).
    rayon::broadcast(|_| TALLY.with(|t| flush_tally(ctx, &mut t.borrow_mut())));
    TALLY.with(|t| flush_tally(ctx, &mut t.borrow_mut()));
    let mut tree = Tree {
        root: root.to_path_buf(),
        nodes: Vec::new(),
        artifacts: Vec::new(),
        art_modified: HashMap::new(),
    };
    let name = root.to_string_lossy();
    tree.nodes.push(Node {
        name: name.as_ref().into(),
        parent: NO_PARENT,
        size,
        items,
        kind: NodeKind::Dir,
        artifact: None,
        first_child: 0,
        n_children: 0,
        deleted: false,
    });
    place(&mut tree, 0, children);
    tree
}

/// Flatten children into a contiguous block (sorted by size), then recurse.
fn place(tree: &mut Tree, idx: u32, mut children: Vec<TmpNode>) {
    children.sort_unstable_by(|a, b| b.size.cmp(&a.size));
    let first = tree.nodes.len() as u32;
    let mut grandkids = Vec::with_capacity(children.len());
    for (i, mut c) in children.into_iter().enumerate() {
        let id = first + i as u32;
        if c.artifact.is_some() {
            tree.artifacts.push(id);
            if c.modified > 0 {
                tree.art_modified.insert(id, c.modified);
            }
        }
        grandkids.push(std::mem::take(&mut c.children));
        tree.nodes.push(Node {
            name: c.name,
            parent: idx,
            size: c.size,
            items: c.items,
            kind: c.kind,
            artifact: c.artifact,
            first_child: 0,
            n_children: 0,
            deleted: false,
        });
    }
    let n = grandkids.len() as u32;
    tree.nodes[idx as usize].first_child = first;
    tree.nodes[idx as usize].n_children = n;
    for (i, gk) in grandkids.into_iter().enumerate() {
        if !gk.is_empty() {
            place(tree, first + i as u32, gk);
        }
    }
}

#[derive(Serialize)]
pub struct ViewNode {
    pub id: u32,
    pub name: String,
    pub size: u64,
    pub items: u64,
    pub kind: NodeKind,
    pub art: Option<&'static str>,
    pub children: Vec<ViewNode>,
    /// Combined size of children too small to show individually.
    pub rest: u64,
}

#[derive(Serialize)]
pub struct ArtifactRow {
    pub id: u32,
    pub path: String,
    pub project: String,
    pub rule: &'static str,
    pub label: &'static str,
    pub category: rules::Category,
    pub size: u64,
    pub items: u64,
    /// Seconds since epoch of the project's last change (marker file mtime).
    pub modified: Option<u64>,
    pub default_selected: bool,
    pub blocked: Option<String>,
    /// For space only the owning tool should free: the command to run.
    pub advice: Option<&'static str>,
}

#[derive(Serialize)]
pub struct LargeFile {
    pub id: u32,
    pub path: String,
    pub size: u64,
    pub kind: &'static str,
    pub modified: Option<u64>,
    pub blocked: Option<String>,
}

/// Media libraries managed by an app: removing files from inside breaks them.
fn is_app_library(name: &str) -> bool {
    [".photoslibrary", ".imovielibrary", ".fcpbundle", ".musiclibrary", ".tvlibrary", ".logicx", ".band", ".lrdata"]
        .iter()
        .any(|ext| name.ends_with(ext))
}

/// Rough file type from the extension, for the Large files view.
pub fn file_kind(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "mp4" | "mov" | "mkv" | "avi" | "m4v" | "webm" | "wmv" | "flv" | "mts" | "m2ts" | "3gp" | "mpg" | "mpeg" => "video",
        "gguf" | "safetensors" | "ckpt" | "pt" | "pth" | "onnx" | "mlmodel" | "h5" | "tflite" | "npz" => "model",
        "dmg" | "iso" | "img" | "xip" | "pkg" | "apk" | "aab" | "ipa" | "qcow2" | "vmdk" | "vdi" | "exe" | "msi" => "image",
        "zip" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "7z" | "rar" | "zst" | "conda" => "archive",
        "mp3" | "wav" | "flac" | "m4a" | "aiff" | "aif" | "ogg" | "opus" => "audio",
        "jpg" | "jpeg" | "png" | "heic" | "tif" | "tiff" | "raw" | "dng" | "cr2" | "nef" | "arw" | "psd" => "photo",
        "parquet" | "csv" | "jsonl" | "db" | "sqlite" | "fits" | "h5ad" | "arrow" | "feather" | "npy" | "dat" => "data",
        _ => "other",
    }
}

impl Tree {
    pub fn children(&self, id: u32) -> impl Iterator<Item = (u32, &Node)> {
        let n = &self.nodes[id as usize];
        (n.first_child..n.first_child + n.n_children)
            .map(move |c| (c, &self.nodes[c as usize]))
            .filter(|(_, c)| !c.deleted)
    }

    pub fn path_of(&self, id: u32) -> PathBuf {
        let mut parts = Vec::new();
        let mut cur = id;
        while cur != 0 && cur != NO_PARENT {
            let n = &self.nodes[cur as usize];
            parts.push(&*n.name);
            cur = n.parent;
        }
        let mut p = self.root.clone();
        for part in parts.iter().rev() {
            p.push(part);
        }
        p
    }

    pub fn view(&self, id: u32, depth: u8, min_size: u64) -> ViewNode {
        let n = &self.nodes[id as usize];
        let mut v = ViewNode {
            id,
            name: n.name.to_string(),
            size: n.size,
            items: n.items,
            kind: n.kind,
            art: n.artifact.map(|a| rules::rule(a).label),
            children: Vec::new(),
            rest: 0,
        };
        if depth > 0 {
            let mut kids: Vec<(u32, &Node)> = self.children(id).collect();
            kids.sort_unstable_by(|a, b| b.1.size.cmp(&a.1.size));
            let limit = if depth >= 3 { 120 } else { 40 };
            for (i, (cid, c)) in kids.into_iter().enumerate() {
                if c.size == 0 {
                    continue;
                }
                if i < limit && c.size >= min_size {
                    v.children.push(self.view(cid, depth - 1, min_size));
                } else {
                    v.rest += c.size;
                }
            }
        }
        v
    }

    fn is_under(&self, id: u32, ancestor: u32) -> bool {
        let mut cur = id;
        while cur != NO_PARENT {
            if cur == ancestor {
                return true;
            }
            cur = self.nodes[cur as usize].parent;
        }
        false
    }

    /// Live artifacts, largest first. With `under`, only those inside that node.
    pub fn artifact_rows(&self, home: Option<&Path>, under: Option<u32>) -> Vec<ArtifactRow> {
        let mut rows: Vec<ArtifactRow> = self
            .artifacts
            .iter()
            .filter(|&&id| !self.is_deleted(id))
            .filter(|&&id| under.is_none_or(|u| self.is_under(id, u)))
            .map(|&id| {
                let n = &self.nodes[id as usize];
                let rule_idx = n.artifact.unwrap();
                let r = rules::rule(rule_idx);
                let path = self.path_of(id);
                let project = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
                let modified = self.art_modified.get(&id).copied();
                let blocked = match home {
                    Some(h) => safety::path_policy(&path, h, Some(rule_idx)).err(),
                    None => Some("home folder unknown".into()),
                };
                ArtifactRow {
                    id,
                    path: path.to_string_lossy().into_owned(),
                    project: project.to_string_lossy().into_owned(),
                    rule: r.id,
                    label: r.label,
                    category: r.category,
                    size: n.size,
                    items: n.items,
                    modified,
                    default_selected: r.default_selected,
                    blocked,
                    advice: r.advice,
                }
            })
            .filter(|r| r.size > 0)
            .collect();
        rows.sort_unstable_by(|a, b| b.size.cmp(&a.size));
        rows
    }

    /// Individual files of at least `min` bytes, largest first. Skips files
    /// inside build/dependency artifacts (they're listed as a whole) and places
    /// that are never yours to delete piecemeal (.git, app bundles, installed
    /// packages). Files inside cache folders are listed: big model weights in
    /// ~/.cache are worth seeing one by one.
    pub fn large_files(&self, home: Option<&Path>, min: u64, under: Option<u32>, limit: usize) -> Vec<LargeFile> {
        let start = under.unwrap_or(0);
        let opaque = |n: &Node| n.artifact.is_some_and(|a| rules::rule(a).category != rules::Category::Cache);
        let mut picked: Vec<u32> = Vec::new();
        let mut stack = vec![start];
        while let Some(id) = stack.pop() {
            let n = &self.nodes[id as usize];
            if n.deleted || n.size < min || (id != start && opaque(n)) {
                continue;
            }
            if id != start
                && n.kind == NodeKind::Dir
                && (safety::suppresses_detection(&n.name) || is_app_library(&n.name))
            {
                continue;
            }
            match n.kind {
                NodeKind::File => picked.push(id),
                NodeKind::Dir => stack.extend(n.first_child..n.first_child + n.n_children),
                NodeKind::Small => {}
            }
        }
        // Inside an artifact's subtree when `under` itself is one.
        if opaque(&self.nodes[start as usize]) {
            picked.clear();
        }
        picked.sort_unstable_by(|a, b| self.nodes[*b as usize].size.cmp(&self.nodes[*a as usize].size));
        picked.truncate(limit);
        picked
            .into_iter()
            .map(|id| {
                let n = &self.nodes[id as usize];
                let path = self.path_of(id);
                let blocked = match home {
                    Some(h) => safety::path_policy(&path, h, None).err(),
                    None => Some("home folder unknown".into()),
                };
                LargeFile {
                    id,
                    size: n.size,
                    kind: file_kind(&n.name),
                    modified: mtime_of(&path),
                    blocked,
                    path: path.to_string_lossy().into_owned(),
                }
            })
            .collect()
    }

    /// A node is gone if it or any ancestor was deleted.
    pub fn is_deleted(&self, id: u32) -> bool {
        let mut cur = id;
        while cur != NO_PARENT {
            let n = &self.nodes[cur as usize];
            if n.deleted {
                return true;
            }
            cur = n.parent;
        }
        false
    }

    /// Mark deleted and subtract its size from all ancestors.
    pub fn remove(&mut self, id: u32) {
        if self.is_deleted(id) {
            return;
        }
        let (size, items) = {
            let n = &mut self.nodes[id as usize];
            n.deleted = true;
            (n.size, n.items)
        };
        let mut cur = self.nodes[id as usize].parent;
        while cur != NO_PARENT {
            let p = &mut self.nodes[cur as usize];
            p.size = p.size.saturating_sub(size);
            p.items = p.items.saturating_sub(items);
            cur = p.parent;
        }
    }
}

fn mtime_of(path: &Path) -> Option<u64> {
    let md = path.metadata().ok()?;
    md.modified().ok()?.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs())
}

/// When was this artifact's project last active? For name rules that's the
/// project marker (e.g. package.json); for content rules a file inside that
/// the tool rewrites on every build (e.g. .rustc_info.json); otherwise the
/// folder itself.
fn artifact_mtime(r: &rules::Rule, parent: &Path, dir: &Path) -> Option<u64> {
    let from = |base: &Path, files: &[&str]| files.iter().rev().find_map(|f| mtime_of(&base.join(f)));
    from(parent, r.markers)
        .or_else(|| from(dir, r.contains))
        .or_else(|| if r.markers.is_empty() { mtime_of(dir) } else { mtime_of(parent) })
}

/// Build a rayon pool tuned for metadata-heavy IO. The work is kernel-bound,
/// so more threads than ~5/6 of cores mostly adds lock contention.
pub fn make_pool() -> rayon::ThreadPool {
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(8);
    rayon::ThreadPoolBuilder::new()
        .num_threads(
            std::env::var("CLEANER_THREADS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or((cores * 5 / 6).clamp(4, 16)),
        )
        .stack_size(16 * 1024 * 1024)
        .thread_name(|i| format!("scan-{i}"))
        .build()
        .expect("thread pool")
}
