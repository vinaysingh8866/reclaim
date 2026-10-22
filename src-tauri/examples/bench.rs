//! Headless scan benchmark: `cargo run --release --example bench -- ~/code`

use cleaner_lib::{safety, scan};
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Instant;

fn main() {
    let root = std::env::args().nth(1).unwrap_or_else(|| std::env::var("HOME").unwrap());
    let root = PathBuf::from(root).canonicalize().expect("root");
    let home = safety::home_dir();
    let ctx = scan::Ctx::new(home.as_deref());
    let pool = scan::make_pool();
    let t = Instant::now();
    let tree = pool.install(|| scan::scan(&ctx, &root));
    let el = t.elapsed();
    println!(
        "{}: {:.2} GB, {} files, {} dirs, {} errors, {} nodes, {} artifacts in {:.2?}",
        root.display(),
        tree.nodes[0].size as f64 / 1e9,
        ctx.files.load(Relaxed),
        ctx.dirs.load(Relaxed),
        ctx.errors.load(Relaxed),
        tree.nodes.len(),
        tree.artifacts.len(),
        el
    );
    let rows = tree.artifact_rows(home.as_deref(), None);
    let total: u64 = rows.iter().filter(|r| r.blocked.is_none()).map(|r| r.size).sum();
    println!("cleanable: {:.2} GB across {} items", total as f64 / 1e9, rows.len());
    let mut by_rule: std::collections::BTreeMap<&str, (u64, usize, usize)> = Default::default();
    for r in &rows {
        let e = by_rule.entry(r.rule).or_default();
        e.0 += r.size;
        e.1 += 1;
        e.2 += r.blocked.is_some() as usize;
    }
    let mut by_rule: Vec<_> = by_rule.into_iter().collect();
    by_rule.sort_by(|a, b| b.1 .0.cmp(&a.1 .0));
    for (rule, (size, n, blocked)) in &by_rule {
        println!("{:>9.2} GB {:>6} items {:>5} blocked  {}", *size as f64 / 1e9, n, blocked, rule);
    }
    let large = tree.large_files(home.as_deref(), 500_000_000, None, 2000);
    let mut kinds: std::collections::BTreeMap<&str, (u64, usize, usize)> = Default::default();
    for f in &large {
        let e = kinds.entry(f.kind).or_default();
        e.0 += f.size;
        e.1 += 1;
        e.2 += f.blocked.is_some() as usize;
    }
    println!("large files >= 500 MB:");
    for (k, (size, n, b)) in &kinds {
        println!("{:>9.2} GB {:>6} files {:>5} blocked  {}", *size as f64 / 1e9, n, b, k);
    }
    if std::env::var("BLOCKED_DUMP").is_ok() {
        for r in rows.iter().filter(|r| r.blocked.is_some() && r.advice.is_none()) {
            println!("BLOCKED {} {} -> {}", r.rule, r.path, r.blocked.as_deref().unwrap());
        }
        for f in large.iter().filter(|f| f.blocked.is_some()) {
            println!("LARGE-BLOCKED {:.2} GB {} {} -> {}", f.size as f64 / 1e9, f.kind, f.path, f.blocked.as_deref().unwrap());
        }
    }
    for r in rows.iter().take(15) {
        println!(
            "{:>9.1} MB  {:<22} {}{}",
            r.size as f64 / 1e6,
            r.label,
            r.path,
            r.blocked.as_ref().map(|b| format!("  [blocked: {b}]")).unwrap_or_default()
        );
    }
}
