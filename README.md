# Reclaim

A macOS disk-space tool for developers. Reclaim maps a folder as a sunburst
chart and flags everything in it that can be rebuilt or re-downloaded: Rust
`target/` folders, `node_modules`, framework build caches, package-manager
caches, Xcode DerivedData and more. You collect what you want to remove,
review it, and Reclaim moves it to the Trash or deletes it.

Built with Rust and Tauri 2. The UI is plain HTML/CSS with Preact + htm, so
there is no JavaScript build step.

## Using it

1. **Pick what to scan.** Choose the whole disk, your home folder, a project
   folder, or drop any folder onto the window.
2. **Explore.** Red segments are reclaimable. Click a ring to zoom in, and click
   the centre or press Backspace to go back up. The sidebar lists everything
   reclaimable in the current folder.
3. **Collect.** Use **+**, **Collect all**, or drag any segment or row onto the
   tray at the bottom.
4. **Review & clean.** Check the list, then choose **Move to Trash** or
   **Delete permanently**.

To remove a single item quickly, drag it onto the **Trash zone**. You have six
seconds to undo before anything is touched on disk.

**Settings** lets you turn detectors on or off, ignore projects touched
recently (7/30/90 days), set the default clean mode, and keep a **Never touch**
list of paths.

## What gets detected

The sidebar has three tabs.

### Reclaimable

These are folders that can be rebuilt or re-downloaded. A project folder only
counts if its marker file sits next to it. For example, `node_modules` must be
next to a `package.json`. Build folders can also identify themselves with the
standard `CACHEDIR.TAG` file, so Rust build folders with custom names (set with
`CARGO_TARGET_DIR` or `--target-dir`) are found too.

| Detector | Matches |
| --- | --- |
| Rust build folders | `target/` next to `Cargo.toml`, any folder with Cargo's `CACHEDIR.TAG` |
| node_modules | `node_modules` next to `package.json` |
| Framework caches | `.next`, `.nuxt`, `.svelte-kit`, `.turbo`, `.parcel-cache`, `.angular`, `.expo`, `.astro` |
| Package manager caches | npm `_cacache`, Yarn, pnpm store, Bun, NuGet |
| Cargo registry | `~/.cargo/registry`, `~/.cargo/git/checkouts` |
| Gradle & Maven | `.gradle`, Gradle `build/`, `~/.gradle` caches and distributions, `~/.m2/repository` |
| Xcode | DerivedData, iOS DeviceSupport, Simulator caches |
| Pods, Flutter & Android | `Pods/`, CocoaPods caches, `.dart_tool`, Flutter `build/`, pub cache, Android system images |
| Python | virtualenvs (`pyvenv.cfg`), `__pycache__`, pytest/mypy/ruff caches, pip cache |
| AI model caches | `~/.cache/huggingface/hub` |
| Other | Zig, Elixir, Haskell Stack, CMake, Go build cache, Playwright/Cypress/Puppeteer, Homebrew, any folder tagged `CACHEDIR.TAG` |
| App caches *(off by default)* | each folder in `~/Library/Caches` and `~/.cache` |
| Generic outputs *(off by default)* | `dist/`, `build/`, `out/`, `coverage/` next to `package.json` |

Detector rules live in `src-tauri/src/rules.rs`.

### Large files

This tab lists individual files over a size you choose (100 MB to 5 GB),
grouped into videos, AI models, data, archives, disk images and installers,
audio, images and other files. These are your own files, so they are never
pre-selected and can only go to the Trash.

Some files are left out of this list:
- files inside build artifacts, `.git` folders, app bundles and installed packages;
- files inside media libraries (Photos, iMovie, Final Cut, Logic), because
  removing them would break the library.

Files in protected locations such as `~/Library/Application Support` are still
listed so you can see them. They are marked as protected and can be revealed
in Finder, but not removed.

### Tools

Some space should only be freed by the tool that owns it. Reclaim shows its
size and the command to run, and never deletes it itself:

| Item | Command |
| --- | --- |
| Docker disk image | `docker system prune -a --volumes` |
| iOS Simulators | `xcrun simctl delete unavailable` |
| Rust toolchains | `rustup toolchain uninstall <name>` |
| conda package cache | `conda clean --all` |
| pyenv versions | `pyenv uninstall <version>` |
| Ollama models | `ollama rm <model>` |
| Go module cache | `go clean -modcache` |
| Android emulators | Android Studio → Device Manager |

## Safety

Deletion is deny-by-default. The rules are enforced in Rust, so the UI cannot
bypass them.

- Only paths inside your home folder can be removed. Your home folder itself
  and its top-level folders (Documents, Desktop, …) cannot.
- Protected areas are never touched: `~/Library` (apart from known caches),
  every hidden folder in your home (`~/.ssh`, `~/.nvm`, `~/.vscode`, app
  plugin folders, …) apart from `~/.cache` and the package caches listed above, and conda
  installs (`~/miniconda3`, `~/anaconda3`, …). These hold tools and app
  plugins, not projects, and their dependencies don't regenerate.
- Nothing inside an installed package (`node_modules`, `site-packages`),
  a `.git` folder or an `.app` bundle is ever flagged.
- Right before each item is removed, it is checked again on disk:
  - it is not a symlink and has no symlinked parent;
  - its marker file still exists;
  - it does not contain a `.git` folder;
  - it still matches the path you selected.
- Paths on your Never touch list are refused, along with anything inside them
  and any folder that contains them.
- Permanent deletion is only allowed for detected caches. Everything else can
  only go to the Trash.
- Every removal is logged to `~/Library/Logs/inc.ajna.cleaner/deletions.log`.

## Performance

The scanner uses macOS `getattrlistbulk(2)`. One system call returns the names,
types and allocated sizes for a whole batch of directory entries, instead of
one `lstat` per file. Folders are scanned in parallel, and hard-linked files
are counted once. Files under 1 MB are grouped per folder, which keeps memory
use flat on trees with millions of files.

Folders are opened relative to their parent (`openat`), so the kernel never
re-resolves long paths. Names are only kept for folders, large files and
project markers, and progress counters are batched per thread. With all of
that, almost all scan time is spent inside the kernel reading file metadata.

As a reference point, a folder with 5.8M files (790 GB) scans in about 21
seconds on an M-series MacBook with a warm cache. Totals match `du` exactly.

For full coverage, grant Reclaim **Full Disk Access** in System Settings →
Privacy & Security. Without it, macOS-protected folders are skipped and
reported as unreadable.

## Development

```sh
cd src-tauri
cargo tauri dev                                   # run the app
cargo tauri build --bundles app                   # build Reclaim.app
cargo test                                        # safety and scanner tests
cargo run --release --example bench -- ~/code     # headless scan benchmark
```

Project layout:

```
src/                 UI (index.html, app.js, styles.css, vendored Preact + fonts)
src-tauri/src/
  fsread.rs          fast directory listing (getattrlistbulk)
  scan.rs            parallel scanner and size tree
  rules.rs           artifact detectors
  safety.rs          deletion policy
  lib.rs             Tauri commands
```
