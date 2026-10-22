//! Read-only survey of what's big under a folder and isn't a detected artifact:
//! `cargo run --release --example explore -- ~`

use cleaner_lib::{safety, scan};
use std::collections::HashMap;
use std::path::PathBuf;

fn main() {
    let root = std::env::args().nth(1).unwrap_or_else(|| std::env::var("HOME").unwrap());
    let root = PathBuf::from(root).canonicalize().expect("root");
    let home = safety::home_dir();
    let ctx = scan::Ctx::new(home.as_deref());
    let tree = scan::make_pool().install(|| scan::scan(&ctx, &root));

    // Large individual files, and totals by extension.
    let mut files: Vec<(u64, PathBuf)> = Vec::new();
    let mut by_ext: HashMap<String, (u64, u64)> = HashMap::new();
    for (id, n) in tree.nodes.iter().enumerate() {
        if !matches!(n.kind, scan::NodeKind::File) {
            continue;
        }
        let ext = n.name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default();
        let e = by_ext.entry(ext).or_default();
        e.0 += n.size;
        e.1 += 1;
        files.push((n.size, tree.path_of(id as u32)));
    }
    files.sort_by(|a, b| b.0.cmp(&a.0));
    println!("== largest files (>= 1 MB tracked) ==");
    for (s, p) in files.iter().take(60) {
        println!("{:>9.2} GB  {}", *s as f64 / 1e9, p.display());
    }
    let mut exts: Vec<_> = by_ext.into_iter().collect();
    exts.sort_by(|a, b| b.1 .0.cmp(&a.1 .0));
    println!("\n== files >= 1 MB by extension ==");
    for (e, (s, c)) in exts.iter().take(40) {
        println!("{:>9.2} GB {:>7}  .{}", *s as f64 / 1e9, c, e);
    }

    // Biggest folders 2-4 levels down that are not artifacts and contain none.
    println!("\n== largest non-artifact folders (depth 2-4) ==");
    let depth = |mut id: u32| {
        let mut d = 0;
        while tree.nodes[id as usize].parent != scan::NO_PARENT {
            id = tree.nodes[id as usize].parent;
            d += 1;
        }
        d
    };
    let mut dirs: Vec<(u64, u32)> = tree
        .nodes
        .iter()
        .enumerate()
        .filter(|(i, n)| matches!(n.kind, scan::NodeKind::Dir) && n.artifact.is_none() && (2..=4).contains(&depth(*i as u32)))
        .map(|(i, n)| (n.size, i as u32))
        .collect();
    dirs.sort_by(|a, b| b.0.cmp(&a.0));
    for (s, id) in dirs.iter().take(70) {
        println!("{:>9.2} GB  {}", *s as f64 / 1e9, tree.path_of(*id).display());
    }
}
