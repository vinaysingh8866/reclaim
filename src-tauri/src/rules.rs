//! Which directories count as regenerable dev artifacts.
//!
//! - A *name rule* matches a directory by name, but only when a marker file sits
//!   next to it (e.g. `node_modules` beside `package.json`). That marker is what
//!   stops us flagging things like a global `~/.nvm/.../lib/node_modules`.
//! - A *content rule* matches any directory that contains certain files, e.g.
//!   the standard `CACHEDIR.TAG` Cargo writes into every target dir, so build
//!   folders with custom names are found too.
//! - A *path rule* matches one well-known cache directory under `$HOME`.
//! - A *parent rule* matches every direct child of a home-relative folder
//!   (each app's folder in `~/Library/Caches`).
//! - An *advice rule* is a path rule for space that must be freed with its
//!   owning tool (Docker, rustup, conda…). It is reported, never deleted.

use crate::fsread::{Entry, EntryKind};
use serde::Serialize;
use std::path::Path;

#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    Dependencies,
    Build,
    Cache,
    Tool,
}

pub struct Rule {
    pub id: &'static str,
    pub label: &'static str,
    pub category: Category,
    /// Directory names this rule applies to (name rules).
    pub names: &'static [&'static str],
    /// At least one of these must exist as a sibling of the directory.
    pub markers: &'static [&'static str],
    /// If non-empty, at least one of these must exist inside the directory.
    pub inner: &'static [&'static str],
    /// Content rules: all of these must exist inside the directory.
    pub contains: &'static [&'static str],
    /// Path relative to `$HOME` (path and advice rules).
    pub home_rel: Option<&'static str>,
    /// Parent rules: every direct child of this `$HOME`-relative folder.
    pub parent_rel: Option<&'static str>,
    /// Advice rules: the command that frees this space properly.
    pub advice: Option<&'static str>,
    pub default_selected: bool,
}

const BASE: Rule = Rule {
    id: "",
    label: "",
    category: Category::Build,
    names: &[],
    markers: &[],
    inner: &[],
    contains: &[],
    home_rel: None,
    parent_rel: None,
    advice: None,
    default_selected: false,
};

const JS: &[&str] = &["package.json"];
const fn name_rule(
    id: &'static str,
    label: &'static str,
    category: Category,
    names: &'static [&'static str],
    markers: &'static [&'static str],
    default_selected: bool,
) -> Rule {
    Rule { id, label, category, names, markers, default_selected, ..BASE }
}
const fn cache(id: &'static str, label: &'static str, rel: &'static str) -> Rule {
    Rule { id, label, category: Category::Cache, home_rel: Some(rel), ..BASE }
}
const fn advice(id: &'static str, label: &'static str, rel: &'static str, cmd: &'static str) -> Rule {
    Rule { id, label, category: Category::Tool, home_rel: Some(rel), advice: Some(cmd), ..BASE }
}

use Category::*;

/// Order matters: the first matching rule wins (e.g. Gradle `build` before JS `build`).
pub static RULES: &[Rule] = &[
    // JavaScript / TypeScript
    name_rule("node_modules", "node_modules", Dependencies, &["node_modules"], JS, true),
    name_rule("next", "Next.js build", Build, &[".next"], JS, true),
    name_rule("nuxt", "Nuxt build", Build, &[".nuxt", ".output"], JS, true),
    name_rule("svelte-kit", "SvelteKit build", Build, &[".svelte-kit"], JS, true),
    name_rule("turbo", "Turborepo cache", Build, &[".turbo"], JS, true),
    name_rule("parcel", "Parcel cache", Build, &[".parcel-cache"], JS, true),
    name_rule("angular", "Angular cache", Build, &[".angular"], JS, true),
    name_rule("expo", "Expo cache", Build, &[".expo"], JS, true),
    name_rule("astro", "Astro cache", Build, &[".astro"], JS, true),
    name_rule("docusaurus", "Docusaurus cache", Build, &[".docusaurus"], JS, true),
    name_rule("vercel-out", "Vercel build output", Build, &[".vercel"], JS, false),
    // Rust
    Rule {
        id: "cargo-target",
        label: "Rust target/",
        names: &["target"],
        markers: &["Cargo.toml"],
        inner: &["CACHEDIR.TAG", ".rustc_info.json", "debug", "release"],
        default_selected: true,
        ..BASE
    },
    // Any folder Cargo used as a target dir (CARGO_TARGET_DIR, --target-dir).
    Rule {
        id: "cargo-target-dir",
        label: "Rust build dir",
        contains: &["CACHEDIR.TAG", ".rustc_info.json"],
        default_selected: true,
        ..BASE
    },
    // JVM / Android
    name_rule("gradle-project", "Gradle cache", Build, &[".gradle"], &["build.gradle", "build.gradle.kts", "settings.gradle", "settings.gradle.kts"], true),
    name_rule("gradle-build", "Gradle build/", Build, &["build"], &["build.gradle", "build.gradle.kts"], true),
    name_rule("maven-target", "Maven target/", Build, &["target"], &["pom.xml"], true),
    // Apple
    name_rule("pods", "CocoaPods", Dependencies, &["Pods"], &["Podfile"], false),
    // Flutter / Dart
    name_rule("dart-tool", "Dart tool cache", Build, &[".dart_tool"], &["pubspec.yaml"], true),
    name_rule("flutter-build", "Flutter build/", Build, &["build"], &["pubspec.yaml"], true),
    // Python
    name_rule("pycache", "__pycache__", Build, &["__pycache__"], &[], true),
    name_rule("py-tools", "Python tool cache", Build, &[".pytest_cache", ".mypy_cache", ".ruff_cache", ".tox", ".nox"], &[], true),
    Rule {
        id: "venv",
        label: "Python virtualenv",
        category: Dependencies,
        names: &[".venv", "venv", "env"],
        inner: &["pyvenv.cfg"],
        ..BASE
    },
    // Others
    name_rule("zig", "Zig cache", Build, &[".zig-cache", "zig-cache", "zig-out"], &["build.zig"], true),
    name_rule("elixir", "Elixir build", Build, &["_build", "deps"], &["mix.exs"], true),
    name_rule("stack", "Haskell Stack", Build, &[".stack-work"], &["stack.yaml"], true),
    name_rule("cmake", "CMake build", Build, &["cmake-build-debug", "cmake-build-release"], &["CMakeLists.txt"], true),
    // JS build outputs last: generic names, so never pre-selected.
    name_rule("js-dist", "JS build output", Build, &["dist", "build", "out", "storybook-static", "coverage"], JS, false),
    // Any other folder that declares itself a cache via the CACHEDIR.TAG standard.
    Rule { id: "tagged-cache", label: "Tagged cache", category: Cache, contains: &["CACHEDIR.TAG"], ..BASE },
    // Global caches (path rules)
    cache("npm-cache", "npm cache", ".npm/_cacache"),
    cache("yarn-cache", "Yarn cache", "Library/Caches/Yarn"),
    cache("pnpm-store", "pnpm store", "Library/pnpm/store"),
    cache("bun-cache", "Bun cache", ".bun/install/cache"),
    cache("cargo-registry-cache", "Cargo registry cache", ".cargo/registry/cache"),
    cache("cargo-registry-src", "Cargo registry sources", ".cargo/registry/src"),
    cache("cargo-git", "Cargo git checkouts", ".cargo/git/checkouts"),
    cache("gradle-caches", "Gradle caches", ".gradle/caches"),
    cache("gradle-dists", "Gradle distributions", ".gradle/wrapper/dists"),
    cache("maven-repo", "Maven repository", ".m2/repository"),
    cache("cocoapods-repos", "CocoaPods spec repos", ".cocoapods/repos"),
    cache("cocoapods-cache", "CocoaPods cache", "Library/Caches/CocoaPods"),
    cache("pub-cache", "Dart pub cache", ".pub-cache"),
    cache("nuget", "NuGet packages", ".nuget/packages"),
    cache("xcode-derived", "Xcode DerivedData", "Library/Developer/Xcode/DerivedData"),
    cache("xcode-device-support", "iOS DeviceSupport", "Library/Developer/Xcode/iOS DeviceSupport"),
    cache("simulator-caches", "Simulator caches", "Library/Developer/CoreSimulator/Caches"),
    cache("android-images", "Android system images", "Library/Android/sdk/system-images"),
    cache("hf-hub", "Hugging Face cache", ".cache/huggingface/hub"),
    cache("playwright", "Playwright browsers", "Library/Caches/ms-playwright"),
    cache("cypress", "Cypress binaries", "Library/Caches/Cypress"),
    cache("puppeteer", "Puppeteer browsers", ".cache/puppeteer"),
    cache("pip-cache", "pip cache", "Library/Caches/pip"),
    cache("go-build", "Go build cache", "Library/Caches/go-build"),
    cache("homebrew-cache", "Homebrew downloads", "Library/Caches/Homebrew"),
    // Every other app's folder in ~/Library/Caches. Matched after the specific
    // cache rules above, so those keep their own labels.
    Rule { id: "app-cache", label: "App cache", category: Cache, parent_rel: Some("Library/Caches"), ..BASE },
    // Same for the XDG cache folder many CLI tools use.
    Rule { id: "xdg-cache", label: "Cache folder", category: Cache, parent_rel: Some(".cache"), ..BASE },
    // Space only the owning tool should free. Reported, never deleted.
    advice("docker", "Docker disk image", "Library/Containers/com.docker.docker/Data/vms", "docker system prune -a --volumes"),
    advice("simulators", "iOS Simulators", "Library/Developer/CoreSimulator/Devices", "xcrun simctl delete unavailable"),
    advice("rustup", "Rust toolchains", ".rustup/toolchains", "rustup toolchain list   # then: rustup toolchain uninstall <name>"),
    advice("conda-pkgs", "conda package cache", "miniconda3/pkgs", "conda clean --all"),
    advice("anaconda-pkgs", "conda package cache", "anaconda3/pkgs", "conda clean --all"),
    advice("miniforge-pkgs", "conda package cache", "miniforge3/pkgs", "conda clean --all"),
    advice("pyenv", "pyenv Python versions", ".pyenv/versions", "pyenv versions   # then: pyenv uninstall <version>"),
    advice("ollama", "Ollama models", ".ollama/models", "ollama list   # then: ollama rm <model>"),
    advice("go-mod", "Go module cache", "go/pkg/mod", "go clean -modcache"),
    advice("android-avd", "Android emulators", ".android/avd", "Android Studio → Device Manager → delete unused devices"),
];

/// Is `name` a file any rule looks for (e.g. `package.json`, `CACHEDIR.TAG`)?
/// The scanner keeps names only for these, folders and large files.
pub fn is_marker(name: &[u8]) -> bool {
    RULES
        .iter()
        .any(|r| r.markers.iter().chain(r.contains).any(|m| m.as_bytes() == name))
}

pub fn rule(idx: u16) -> &'static Rule {
    &RULES[idx as usize]
}

/// Match a subdirectory `name` of `parent`, given the already-listed siblings.
pub fn detect_by_name(parent: &Path, name: &str, siblings: &[Entry]) -> Option<u16> {
    for (i, r) in RULES.iter().enumerate() {
        if !r.names.contains(&name) {
            continue;
        }
        let marker_ok = r.markers.is_empty()
            || siblings
                .iter()
                .any(|e| e.kind == EntryKind::File && r.markers.contains(&&*e.name));
        if !marker_ok {
            continue;
        }
        if !r.inner.is_empty() {
            let dir = parent.join(name);
            if !r.inner.iter().any(|f| dir.join(f).symlink_metadata().is_ok()) {
                continue;
            }
        }
        return Some(i as u16);
    }
    None
}

/// Match a directory by what it contains (its own listing).
pub fn detect_by_contents(entries: &[Entry]) -> Option<u16> {
    RULES.iter().position(|r| {
        !r.contains.is_empty()
            && r.contains.iter().all(|f| entries.iter().any(|e| e.kind == EntryKind::File && &*e.name == *f))
    })
    .map(|i| i as u16)
}

/// Index of the parent rule whose folder is `dir` (relative to `$HOME`).
pub fn parent_rule_for(rel: &Path) -> Option<u16> {
    RULES
        .iter()
        .position(|r| r.parent_rel.is_some_and(|p| rel == Path::new(p)))
        .map(|i| i as u16)
}

/// Re-check a rule against the live filesystem right before deletion.
pub fn verify(idx: u16, path: &Path, home: &Path) -> Result<(), String> {
    let r = rule(idx);
    if let Some(cmd) = r.advice {
        return Err(format!("clean this with its own tool: {cmd}"));
    }
    if let Some(rel) = r.home_rel {
        return if path == home.join(rel) {
            Ok(())
        } else {
            Err(format!("path no longer matches {}", r.label))
        };
    }
    if let Some(rel) = r.parent_rel {
        return if path.parent() == Some(&home.join(rel)) {
            Ok(())
        } else {
            Err(format!("no longer directly inside ~/{rel}"))
        };
    }
    if !r.contains.is_empty() {
        if !r.contains.iter().all(|f| path.join(f).is_file()) {
            return Err(format!("no longer contains {}", r.contains.join(" + ")));
        }
    } else {
        let name = path.file_name().and_then(|n| n.to_str()).ok_or("bad file name")?;
        if !r.names.contains(&name) {
            return Err("directory name no longer matches".into());
        }
        let parent = path.parent().ok_or("no parent")?;
        if !r.markers.is_empty() && !r.markers.iter().any(|m| parent.join(m).is_file()) {
            return Err(format!("marker file ({}) no longer present", r.markers.join(" / ")));
        }
        if !r.inner.is_empty() && !r.inner.iter().any(|f| path.join(f).symlink_metadata().is_ok()) {
            return Err("expected contents not found".into());
        }
    }
    // A build/ or dist/ that is itself a git repo is source, not output.
    if path.join(".git").symlink_metadata().is_ok() {
        return Err("contains a .git directory".into());
    }
    Ok(())
}
