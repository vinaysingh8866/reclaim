//! Exercises `check_delete` against a real directory tree. Runs inside
//! `target/` so it lives under $HOME like real projects do.

use cleaner_lib::{rules::RULES, safety, scan};
use std::fs;
use std::path::{Path, PathBuf};

fn rule(id: &str) -> Option<u16> {
    RULES.iter().position(|r| r.id == id).map(|i| i as u16)
}

fn sandbox(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/safety-test").join(name);
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

#[test]
fn live_checks() {
    let home = safety::home_dir().expect("home");
    let root = sandbox("live");
    assert!(root.starts_with(&home), "test must run under $HOME");
    let nm = rule("node_modules");

    // Real project: allowed.
    let app = root.join("app");
    fs::create_dir_all(app.join("node_modules/react")).unwrap();
    fs::write(app.join("package.json"), "{}").unwrap();
    assert_eq!(safety::check_delete(&app.join("node_modules"), &home, nm, true), Ok(()));

    // No package.json next to it (like a global install): refused.
    let global = root.join("global/lib");
    fs::create_dir_all(global.join("node_modules")).unwrap();
    assert!(safety::check_delete(&global.join("node_modules"), &home, nm, true).is_err());

    // Symlinked node_modules pointing somewhere precious: refused.
    let precious = root.join("precious");
    fs::create_dir_all(&precious).unwrap();
    let linked = root.join("linked");
    fs::create_dir_all(&linked).unwrap();
    fs::write(linked.join("package.json"), "{}").unwrap();
    std::os::unix::fs::symlink(&precious, linked.join("node_modules")).unwrap();
    assert!(safety::check_delete(&linked.join("node_modules"), &home, nm, true).is_err());

    // Path reached through a symlinked parent: refused.
    std::os::unix::fs::symlink(&app, root.join("alias")).unwrap();
    assert!(safety::check_delete(&root.join("alias/node_modules"), &home, nm, true).is_err());

    // A dist/ that is its own git repo: refused.
    let lib = root.join("lib");
    fs::create_dir_all(lib.join("dist/.git")).unwrap();
    fs::write(lib.join("package.json"), "{}").unwrap();
    assert!(safety::check_delete(&lib.join("dist"), &home, rule("js-dist"), true).is_err());

    // Arbitrary folders can only go to the Trash, never be deleted outright.
    assert!(safety::check_delete(&precious, &home, None, true).is_err());
    assert_eq!(safety::check_delete(&precious, &home, None, false), Ok(()));
}

#[test]
fn scanner_flags_only_real_artifacts() {
    let root = sandbox("scan");
    let p = root.join("proj");
    fs::create_dir_all(p.join("node_modules/dep/node_modules/inner")).unwrap();
    fs::write(p.join("node_modules/dep/package.json"), "{}").unwrap();
    fs::write(p.join("package.json"), "{}").unwrap();
    fs::write(p.join("node_modules/dep/index.js"), vec![1u8; 4096]).unwrap();
    fs::create_dir_all(p.join("crate/target/debug")).unwrap();
    fs::write(p.join("crate/Cargo.toml"), "").unwrap();
    fs::create_dir_all(p.join("other/target")).unwrap(); // no Cargo.toml
    fs::create_dir_all(root.join("tools/lib/node_modules/x/node_modules")).unwrap();
    fs::write(root.join("tools/lib/node_modules/x/package.json"), "{}").unwrap();

    // Pretend `root` is $HOME: a plugin under ~/.app must not be flagged.
    fs::create_dir_all(root.join(".someapp/plugins/p/node_modules")).unwrap();
    fs::write(root.join(".someapp/plugins/p/package.json"), "{}").unwrap();
    fs::create_dir_all(root.join("proj/.venv/lib/site-packages/pkg/__pycache__")).unwrap();
    fs::write(root.join("proj/.venv/pyvenv.cfg"), "").unwrap();

    let ctx = scan::Ctx::new(Some(&root));
    let tree = scan::scan(&ctx, &root);
    let mut found: Vec<String> = tree
        .artifacts
        .iter()
        .map(|&id| tree.path_of(id).strip_prefix(&root).unwrap().display().to_string())
        .collect();
    found.sort();
    assert_eq!(found, vec!["proj/.venv", "proj/crate/target", "proj/node_modules"]);
    assert!(tree.nodes[0].size >= 4096);
}

#[test]
fn content_parent_and_advice_rules() {
    let home = sandbox("home2");
    // A Cargo target dir with a custom name, found by its CACHEDIR.TAG.
    let t = home.join("code/.target-parity");
    fs::create_dir_all(t.join("debug/deps")).unwrap();
    fs::write(t.join("CACHEDIR.TAG"), "Signature: 8a477f597d28d172789f06886806bc55").unwrap();
    fs::write(t.join(".rustc_info.json"), "{}").unwrap();
    fs::write(t.join("debug/deps/libx.rlib"), vec![0u8; 8192]).unwrap();
    // App caches: every folder in ~/Library/Caches (specific rules win).
    fs::create_dir_all(home.join("Library/Caches/com.example.app")).unwrap();
    fs::write(home.join("Library/Caches/com.example.app/blob"), vec![0u8; 4096]).unwrap();
    fs::create_dir_all(home.join("Library/Caches/Yarn/v6")).unwrap();
    fs::write(home.join("Library/Caches/Yarn/v6/x"), vec![0u8; 4096]).unwrap();
    // ~/.cache: each folder is a cache, but huggingface/hub keeps its own rule.
    fs::create_dir_all(home.join(".cache/ojas/weights")).unwrap();
    fs::write(home.join(".cache/ojas/weights/m.awc"), vec![0u8; 2 << 20]).unwrap();
    fs::create_dir_all(home.join(".cache/huggingface/hub/models--x")).unwrap();
    fs::write(home.join(".cache/huggingface/hub/models--x/blob"), vec![0u8; 4096]).unwrap();
    // Advice: reported, never deletable.
    fs::create_dir_all(home.join(".rustup/toolchains/stable")).unwrap();
    fs::write(home.join(".rustup/toolchains/stable/rustc"), vec![0u8; 4096]).unwrap();
    // A large video, plus one inside an iMovie library (must be skipped).
    fs::create_dir_all(home.join("Movies/My.imovielibrary/media")).unwrap();
    fs::write(home.join("Movies/clip.mov"), vec![0u8; 2 << 20]).unwrap();
    fs::write(home.join("Movies/My.imovielibrary/media/clip.mov"), vec![0u8; 2 << 20]).unwrap();

    let ctx = scan::Ctx::new(Some(&home));
    let tree = scan::scan(&ctx, &home);
    let rows = tree.artifact_rows(Some(&home), None);
    let get = |rel: &str| rows.iter().find(|r| r.path == home.join(rel).to_string_lossy()).map(|r| r.rule);
    assert_eq!(get("code/.target-parity"), Some("cargo-target-dir"));
    assert_eq!(get("Library/Caches/com.example.app"), Some("app-cache"));
    assert_eq!(get("Library/Caches/Yarn"), Some("yarn-cache"));
    assert_eq!(get(".rustup/toolchains"), Some("rustup"));
    assert_eq!(get(".cache/ojas"), Some("xdg-cache"));
    assert_eq!(get(".cache/huggingface/hub"), Some("hf-hub"));
    assert_eq!(get(".cache/huggingface"), None);
    let ojas = rows.iter().find(|r| r.rule == "xdg-cache").unwrap();
    assert!(ojas.blocked.is_none(), "{:?}", ojas.blocked);
    // Nothing inside an artifact is reported separately.
    assert!(rows.iter().all(|r| !r.path.contains("/debug/")));

    let blocked = |rel: &str| rows.iter().find(|r| r.path == home.join(rel).to_string_lossy()).unwrap().blocked.clone();
    assert!(blocked("Library/Caches/com.example.app").is_none());
    assert!(blocked(".rustup/toolchains").unwrap().contains("rustup"));
    let rule = |id: &str| RULES.iter().position(|r| r.id == id).map(|i| i as u16);
    assert!(safety::check_delete(&home.join(".rustup/toolchains"), &home, rule("rustup"), false).is_err());
    assert_eq!(safety::check_delete(&t, &home, rule("cargo-target-dir"), true), Ok(()));

    let large = tree.large_files(Some(&home), 1 << 20, None, 100);
    let mut paths: Vec<_> = large.iter().map(|f| f.path.clone()).collect();
    paths.sort();
    let want = |rel: &str| home.join(rel).to_string_lossy().into_owned();
    // The iMovie copy is skipped; the cache file is listed and deletable.
    assert_eq!(paths, vec![want(".cache/ojas/weights/m.awc"), want("Movies/clip.mov")]);
    assert!(large.iter().all(|f| f.blocked.is_none()));
    assert_eq!(large.iter().find(|f| f.path.ends_with(".mov")).unwrap().kind, "video");
}
