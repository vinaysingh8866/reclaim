import { html, render, Component } from "./vendor/standalone.module.js";

const TAURI = window.__TAURI__;
const invoke = TAURI.core.invoke;
const listen = TAURI.event.listen;

// ---------- detectors (groups of backend rules) ----------
const GROUPS = [
  { id: "target", name: "Rust build folders", pat: "target/ next to Cargo.toml, and any folder holding Cargo's CACHEDIR.TAG", rules: ["cargo-target", "cargo-target-dir"] },
  { id: "node", name: "node_modules", pat: "**/node_modules next to package.json", rules: ["node_modules"] },
  { id: "fw", name: "Framework caches", pat: ".next, .nuxt, .svelte-kit, .turbo, .parcel-cache, .angular, .expo", rules: ["next", "nuxt", "svelte-kit", "turbo", "parcel", "angular", "expo", "astro", "docusaurus", "vercel-out"] },
  { id: "pm", name: "Package manager caches", pat: "npm, Yarn, pnpm, Bun, NuGet", rules: ["npm-cache", "yarn-cache", "pnpm-store", "bun-cache", "nuget"] },
  { id: "cargo", name: "Cargo registry", pat: "~/.cargo/registry, ~/.cargo/git", rules: ["cargo-registry-cache", "cargo-registry-src", "cargo-git"] },
  { id: "gradle", name: "Gradle & Maven", pat: ".gradle, build/ next to build.gradle, ~/.gradle caches, ~/.m2", rules: ["gradle-project", "gradle-build", "gradle-caches", "gradle-dists", "maven-target", "maven-repo"] },
  { id: "xcode", name: "Xcode", pat: "DerivedData, iOS DeviceSupport, Simulator caches", rules: ["xcode-derived", "xcode-device-support", "simulator-caches"] },
  { id: "mobile", name: "Pods, Flutter & Android", pat: "Pods/, CocoaPods caches, .dart_tool, pub cache, Android system images", rules: ["pods", "cocoapods-repos", "cocoapods-cache", "dart-tool", "flutter-build", "pub-cache", "android-images"] },
  { id: "py", name: "Python venv & caches", pat: "**/.venv, __pycache__, .pytest_cache, pip cache", rules: ["venv", "pycache", "py-tools", "pip-cache"] },
  { id: "ai", name: "AI model caches", pat: "~/.cache/huggingface/hub (re-downloads on next use)", rules: ["hf-hub"] },
  { id: "browsers", name: "Test browsers", pat: "Playwright, Cypress, Puppeteer downloads", rules: ["playwright", "cypress", "puppeteer"] },
  { id: "other", name: "Other build caches", pat: "Zig, Elixir, Haskell, CMake, Go, any folder tagged CACHEDIR.TAG", rules: ["zig", "elixir", "stack", "cmake", "go-build", "tagged-cache"] },
  { id: "brew", name: "Homebrew cache", pat: "~/Library/Caches/Homebrew", rules: ["homebrew-cache"] },
  { id: "appcache", name: "App caches", pat: "Each folder in ~/Library/Caches and ~/.cache. Apps rebuild them, but may re-download data", rules: ["app-cache", "xdg-cache"], off: true },
  { id: "dist", name: "Generic build outputs", pat: "dist/, build/, out/, coverage/ next to package.json — can hold hand-written files", rules: ["js-dist"], off: true },
];
const RULE_GROUP = Object.fromEntries(GROUPS.flatMap((g) => g.rules.map((r) => [r, g.id])));
const GROUP_NAME = Object.fromEntries(GROUPS.map((g) => [g.id, g.name]));
const groupOf = (rule) => RULE_GROUP[rule] || "other";

const KINDS = [
  { id: "video", name: "Videos" },
  { id: "model", name: "AI models" },
  { id: "data", name: "Data" },
  { id: "archive", name: "Archives" },
  { id: "image", name: "Disk images & installers" },
  { id: "audio", name: "Audio" },
  { id: "photo", name: "Images" },
  { id: "other", name: "Other" },
];
const KIND_NAME = Object.fromEntries(KINDS.map((k) => [k.id, k.name]));
const LARGE_MINS = [{ label: "100 MB", v: 100e6 }, { label: "500 MB", v: 500e6 }, { label: "1 GB", v: 1e9 }, { label: "5 GB", v: 5e9 }];
const HIGHLIGHT = { fill: "#d99a2b", hover: "#f2b84b", collected: "#6b4d1a", collectedHover: "#8a6424" };

const RING_DEPTH = 3;
const UNDO_MS = 6000;
const GREYS = ["#5a5653", "#46423f", "#383533", "#2e2c2a"];

// ---------- helpers ----------
function fmt(n) {
  if (!n || n <= 0) return "0 B";
  if (n < 1000) return `${n} B`;
  const u = ["KB", "MB", "GB", "TB"];
  let i = -1;
  do { n /= 1000; i++; } while (n >= 1000 && i < u.length - 1);
  return `${n >= 100 ? n.toFixed(0) : n.toFixed(1)} ${u[i]}`;
}
const fmtNum = (n) => (n || 0).toLocaleString();
const daysSince = (secs) => Math.max(0, Math.floor((Date.now() / 1000 - secs) / 86400));
const basename = (p) => p.split("/").filter(Boolean).pop() || "/";
const parentOf = (p) => p.slice(0, p.lastIndexOf("/")) || "/";
const join = (parent, name) => (parent === "/" ? `/${name}` : `${parent}/${name}`);
const isUnder = (p, anc) => p === anc || p.startsWith(anc === "/" ? "/" : anc + "/");
const artLabel = (path) => `${basename(parentOf(path))}/${basename(path)}`;

function arc(r0, r1, a0, a1) {
  const c = 300, o = -Math.PI / 2;
  if (a1 - a0 >= Math.PI * 2 - 1e-4) a1 = a0 + Math.PI * 2 - 1e-4;
  const L = a1 - a0 > Math.PI ? 1 : 0;
  const p = (r, a) => `${(c + r * Math.cos(a + o)).toFixed(2)} ${(c + r * Math.sin(a + o)).toFixed(2)}`;
  return `M ${p(r1, a0)} A ${r1} ${r1} 0 ${L} 1 ${p(r1, a1)} L ${p(r0, a1)} A ${r0} ${r0} 0 ${L} 0 ${p(r0, a0)} Z`;
}

const store = {
  get(k, d) { try { const v = localStorage.getItem(`reclaim.${k}`); return v == null ? d : JSON.parse(v); } catch { return d; } },
  set(k, v) { try { localStorage.setItem(`reclaim.${k}`, JSON.stringify(v)); } catch {} },
};

const defaultSettings = () => ({
  enabled: Object.fromEntries(GROUPS.map((g) => [g.id, !g.off])),
  minAge: 0,
  defMode: "ask",
  excluded: [],
});

// ---------- app ----------
class App extends Component {
  constructor() {
    super();
    const saved = store.get("settings", {});
    const def = defaultSettings();
    this.state = {
      screen: "start",
      home: null, disk: null, suggest: [], lastFolder: store.get("lastFolder", null),
      rootPath: null, focusId: 0, focusPath: "", view: null, crumbs: [], arts: [], allArts: [],
      hover: null, reveal: true,
      scan: null,
      tab: "junk", large: [], largeMin: store.get("largeMin", 500e6), largeKind: "all",
      collected: [], pending: null, toast: null, toastW: "100%", toastMs: 0,
      drag: null, review: false, mode: null, settings: false, exInput: "",
      clean: null, lastClean: null, freedSession: 0, osDrag: false,
      enabled: { ...def.enabled, ...(saved.enabled || {}) },
      minAge: saved.minAge ?? def.minAge,
      defMode: saved.defMode ?? def.defMode,
      excluded: saved.excluded ?? def.excluded,
    };
    this.trayRef = { current: null };
    this.trashRef = { current: null };
  }

  async componentDidMount() {
    const [home, disk, suggest] = await Promise.all([
      invoke("home_dir").catch(() => null),
      invoke("disk_info", { path: "/" }).catch(() => null),
      invoke("suggest_folders").catch(() => []),
    ]);
    this.setState({ home, disk, suggest });

    listen("scan-progress", ({ payload: p }) => this.onProgress(p));
    listen("scan-done", ({ payload: p }) => this.onScanDone(p));
    TAURI.webview.getCurrentWebview().onDragDropEvent((ev) => this.onOsDrag(ev.payload));
    window.addEventListener("keydown", this.onKey);
    const auto = await invoke("autoscan_path").catch(() => null);
    if (auto) this.startScan(auto);
  }

  saveSettings() {
    const { enabled, minAge, defMode, excluded } = this.state;
    store.set("settings", { enabled, minAge, defMode, excluded });
  }
  setSetting(patch) { this.setState(patch, () => this.saveSettings()); }

  // ----- toast -----
  showToast(text, { undo = false, ms = UNDO_MS } = {}) {
    clearTimeout(this.toastT);
    this.setState({ toast: { text, undo }, toastW: "100%", toastMs: 0 });
    setTimeout(() => this.setState({ toastW: "0%", toastMs: ms }), 30);
    this.toastT = setTimeout(() => this.setState({ toast: null }), ms);
  }

  // ----- scanning -----
  async startScan(path) {
    if (!path) return;
    await this.flushPending();
    const est = store.get("scanBytes", {})[path] ||
      (path === "/" && this.state.disk ? this.state.disk.total - this.state.disk.available : null);
    try {
      await invoke("start_scan", { path });
    } catch (e) {
      this.showToast(String(e), { ms: 5000 });
      return;
    }
    this.scanKey = path;
    this.setState({
      screen: "scan", rootPath: path, collected: [], review: false, clean: null, settings: false, focusId: 0, view: null,
      scan: { files: 0, bytes: 0, elapsed: 0, current: path, found: [], foundTotal: 0, est },
    });
  }

  onProgress(p) {
    this.setState((s) => {
      if (s.screen !== "scan" || !s.scan) return null;
      // Only count enabled detectors (tools are reported separately), and only
      // list notable finds; tiny ones still count toward the total.
      const counted = p.found.filter((f) => RULE_GROUP[f.rule] && s.enabled[RULE_GROUP[f.rule]]);
      const big = counted.filter((f) => f.size >= 1e6);
      const found = big.length ? [...big.reverse(), ...s.scan.found].slice(0, 300) : s.scan.found;
      const add = counted.reduce((a, f) => a + f.size, 0);
      return { scan: { ...s.scan, files: p.files, bytes: p.bytes, elapsed: p.elapsed_ms, current: p.current || s.scan.current, found, foundTotal: s.scan.foundTotal + add } };
    });
  }

  async onScanDone(p) {
    if (p.cancelled) {
      if (this.state.screen === "scan") this.setState({ screen: "start", scan: null });
      return;
    }
    const sizes = store.get("scanBytes", {});
    sizes[this.scanKey || p.root] = p.bytes;
    store.set("scanBytes", sizes);
    this.setState({ rootPath: p.root, scanStats: p });
    await this.navigate(0);
    await this.loadAllArts();
    this.setState({ screen: "results" });
  }

  cancelScan = () => invoke("cancel_scan");

  async pickFolder() {
    const p = await TAURI.dialog.open({ directory: true, multiple: false });
    if (!p) return;
    store.set("lastFolder", p);
    this.setState({ lastFolder: p });
    this.startScan(p);
  }

  onOsDrag(e) {
    const s = this.state;
    if (s.screen === "scan" || s.screen === "clean") return;
    if (e.type === "enter" || e.type === "over") { if (!s.osDrag) this.setState({ osDrag: true }); }
    else if (e.type === "leave") this.setState({ osDrag: false });
    else if (e.type === "drop") {
      this.setState({ osDrag: false });
      const p = e.paths && e.paths[0];
      if (p) { store.set("lastFolder", p); this.setState({ lastFolder: p }); this.startScan(p); }
    }
  }

  // ----- navigation & data -----
  async navigate(id) {
    try {
      const [view, crumbs, focusPath, arts, large] = await Promise.all([
        invoke("get_view", { id, depth: RING_DEPTH }),
        invoke("get_crumbs", { id }),
        invoke("get_path", { id }),
        invoke("get_artifacts", { under: id }),
        invoke("get_large_files", { minSize: Math.round(this.state.largeMin), under: id }),
      ]);
      this.setState({ focusId: id, view, crumbs, focusPath, arts, large, hover: null, reveal: false });
      setTimeout(() => this.setState({ reveal: true }), 40);
      return true;
    } catch {
      return false;
    }
  }

  async reload() {
    // The focused folder may have been deleted; walk up until something exists.
    const chain = [...this.state.crumbs].reverse();
    for (const c of chain) if (await this.navigate(c.id)) break;
    await this.loadAllArts();
  }

  async setLargeMin(v) {
    store.set("largeMin", v);
    this.setState({ largeMin: v });
    const large = await invoke("get_large_files", { minSize: Math.round(v), under: this.state.focusId }).catch(() => []);
    this.setState({ large });
  }

  async copy(text) {
    try {
      await navigator.clipboard.writeText(text);
      this.showToast("Copied. Paste it into Terminal.", { ms: 2500 });
    } catch {
      this.showToast(text, { ms: 8000 });
    }
  }

  async loadAllArts() {
    const allArts = await invoke("get_artifacts", { under: null }).catch(() => []);
    this.setState({ allArts });
  }

  goUp = () => {
    const c = this.state.crumbs;
    if (c.length > 1) this.navigate(c[c.length - 2].id);
  };

  // ----- junk rules -----
  expand(p) {
    const h = this.state.home;
    p = p.trim().replace(/\/+$/, "");
    return h && (p === "~" || p.startsWith("~/")) ? h + p.slice(1) : p;
  }
  isExcluded(path) { return this.state.excluded.some((x) => { const ex = this.expand(x); return ex && (isUnder(path, ex) || isUnder(ex, path)); }); }
  isJunk(a) {
    if (!a || a.blocked || a.advice) return false;
    const s = this.state;
    if (!s.enabled[groupOf(a.rule)]) return false;
    if (s.minAge && a.modified && daysSince(a.modified) < s.minAge) return false;
    return !this.isExcluded(a.path);
  }
  pendingAdj(path) {
    const p = this.state.pending;
    return p && isUnder(p.path, path) ? p.size : 0;
  }
  isPending(path) { const p = this.state.pending; return !!p && isUnder(path, p.path); }

  itemFromArt(a) {
    return { id: a.id, path: a.path, label: artLabel(a.path), size: a.size, art: true, junk: this.isJunk(a), rule: a.rule, blocked: a.blocked, modified: a.modified };
  }
  itemFromNode(n, path, artById) {
    const a = artById.get(n.id);
    if (a) return this.itemFromArt(a);
    return { id: n.id, path, label: n.name, size: Math.max(0, n.size - this.pendingAdj(path)), art: false, junk: false, kind: n.kind, large: n.kind === "file" };
  }
  itemFromLarge(f) {
    return { id: f.id, path: f.path, label: basename(f.path), size: f.size, art: false, junk: false, large: true, fileKind: f.kind, blocked: f.blocked };
  }

  // ----- collecting -----
  collect(items) {
    this.setState((s) => {
      let col = s.collected;
      for (const it of items) {
        if (col.some((c) => isUnder(it.path, c.path))) continue; // already covered by a parent
        col = col.filter((c) => !isUnder(c.path, it.path));
        col = [...col, it];
      }
      return { collected: col };
    });
  }
  uncollect(id) { this.setState((s) => ({ collected: s.collected.filter((c) => c.id !== id) })); }
  toggleCollect(it) { this.state.collected.some((c) => c.id === it.id) ? this.uncollect(it.id) : this.collect([it]); }

  // ----- drag & drop (pointer based) -----
  down(e, item, kind, node) {
    if (e.button !== 0) return;
    e.preventDefault();
    this.cand = { item, kind, node, x: e.clientX, y: e.clientY };
    this.unbind();
    window.addEventListener("pointermove", this.onMove);
    window.addEventListener("pointerup", this.onUp);
  }
  unbind() {
    window.removeEventListener("pointermove", this.onMove);
    window.removeEventListener("pointerup", this.onUp);
  }
  hitRef(ref, x, y) {
    const el = ref.current;
    if (!el) return false;
    const r = el.getBoundingClientRect();
    return x >= r.left && x <= r.right && y >= r.top && y <= r.bottom;
  }
  onMove = (e) => {
    const c = this.cand;
    if (!c) return;
    const x = e.clientX, y = e.clientY;
    if (!this.state.drag && Math.hypot(x - c.x, y - c.y) < 6) return;
    const over = this.hitRef(this.trayRef, x, y) ? "tray" : this.hitRef(this.trashRef, x, y) ? "trash" : null;
    this.setState({ drag: { item: c.item, x, y, over } });
  };
  onUp = () => {
    this.unbind();
    const c = this.cand;
    this.cand = null;
    const d = this.state.drag;
    if (d) {
      if (d.over === "tray") this.collect([d.item]);
      else if (d.over === "trash") this.trashNow(d.item);
      this.setState({ drag: null });
      return;
    }
    if (!c || c.kind !== "seg") return;
    if (c.node.kind === "dir") this.navigate(c.node.id);
    else if (c.node.kind === "file") this.toggleCollect(c.item);
  };

  // ----- trash zone with undo -----
  // The move is deferred until the undo window closes, so Undo is a true no-op.
  trashNow(item) {
    if (item.size <= 0) return;
    this.flushPending();
    clearTimeout(this.pendingT);
    this.setState((s) => ({
      pending: item,
      collected: s.collected.filter((c) => !isUnder(c.path, item.path)),
      hover: null,
    }));
    this.showToast(`Moved ${item.label} to Trash · ${fmt(item.size)}`, { undo: true });
    this.pendingT = setTimeout(() => this.flushPending(), UNDO_MS);
    // Leave the folder if we were inside the thing being trashed.
    if (isUnder(this.state.focusPath, item.path)) {
      const up = [...this.state.crumbs].reverse().find((c) => c.id !== this.state.focusId);
      if (up) this.navigate(up.id);
    }
  }
  undo = () => {
    clearTimeout(this.pendingT);
    clearTimeout(this.toastT);
    this.setState({ pending: null, toast: null });
  };
  async flushPending() {
    const p = this.state.pending;
    if (!p) return;
    clearTimeout(this.pendingT);
    this.setState({ pending: null });
    const res = await invoke("delete_items", { items: [{ id: p.id, path: p.path }], permanent: false, exclude: this.state.excluded }).catch((e) => [{ ok: false, error: String(e) }]);
    const r = res[0] || { ok: false, error: "already gone" };
    if (r.ok) this.setState((s) => ({ freedSession: s.freedSession + r.freed }));
    else this.showToast(`Kept ${p.label}: ${r.error}`, { ms: 6000 });
    await this.reload();
  }

  // ----- cleaning -----
  openReview = () => {
    const s = this.state;
    this.setState({ review: true, mode: s.defMode === "ask" ? null : s.defMode });
  };
  async confirmClean() {
    const s = this.state;
    if (!s.mode || !s.collected.length) return;
    const mode = s.mode;
    const items = s.collected.map((c) => ({ ...c, status: "queued", error: null }));
    const total = items.reduce((a, b) => a + b.size, 0);
    const before = await invoke("disk_info", { path: s.rootPath }).catch(() => null);
    this.setState({ review: false, screen: "clean", clean: { items, total, freed: 0, mode, shown: 0 } });
    this.animateFreed();

    let freed = 0;
    for (let i = 0; i < items.length; i++) {
      this.setClean(i, { status: "active" });
      const it = items[i];
      let r;
      try {
        const res = await invoke("delete_items", {
          items: [{ id: it.id, path: it.path }],
          permanent: mode === "delete" && it.art,
          exclude: this.state.excluded,
        });
        r = res[0] || { ok: false, error: "already gone" };
      } catch (e) {
        r = { ok: false, error: String(e) };
      }
      freed += r.ok ? r.freed : 0;
      this.setClean(i, { status: r.ok ? "done" : "failed", error: r.ok ? null : r.error }, freed);
    }
    const after = await invoke("disk_info", { path: s.rootPath }).catch(() => null);
    const failed = this.state.clean.items.filter((x) => x.status === "failed");
    this.setState((st) => ({ collected: [], freedSession: st.freedSession + freed, lastClean: { freed, total, mode, failed, before, after } }));
    await this.reload();
    setTimeout(() => this.setState({ screen: "done" }), 600);
  }
  setClean(i, patch, freed) {
    this.setState((s) => ({
      clean: { ...s.clean, freed: freed ?? s.clean.freed, items: s.clean.items.map((x, k) => (k === i ? { ...x, ...patch } : x)) },
    }));
  }
  // Ease the big number toward the real freed total.
  animateFreed() {
    const tick = () => {
      const c = this.state.clean;
      if (!c || this.state.screen !== "clean") return;
      const diff = c.freed - c.shown;
      if (Math.abs(diff) > 1) this.setState({ clean: { ...c, shown: c.shown + diff * 0.18 } });
      requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
  }

  onKey = (e) => {
    if (e.target && e.target.tagName === "INPUT") return;
    const s = this.state;
    if (e.key === "Escape") {
      if (s.settings) return this.setState({ settings: false });
      if (s.review) return this.setState({ review: false });
    }
    if ((e.key === "Escape" || e.key === "Backspace") && s.screen === "results") this.goUp();
  };

  goStart = async () => {
    await this.flushPending();
    if (this.state.screen === "scan") invoke("cancel_scan");
    this.setState({ screen: "start", review: false, drag: null });
    invoke("disk_info", { path: "/" }).then((disk) => this.setState({ disk })).catch(() => {});
  };

  // ----- render -----
  rootLabel() {
    const { rootPath, home } = this.state;
    if (!rootPath) return "";
    return rootPath === home ? "Home" : rootPath === "/" ? "/" : basename(rootPath);
  }
  tilde(p) {
    const h = this.state.home;
    return h && isUnder(p, h) ? "~" + p.slice(h.length) : p;
  }

  render(_, s) {
    const showCrumbs = ["results", "clean", "done"].includes(s.screen);
    return html`
      <div class="app">
        ${this.renderHeader(s, showCrumbs)}
        ${s.screen === "start" && this.renderStart(s)}
        ${s.screen === "scan" && this.renderScan(s)}
        ${s.screen === "results" && this.renderResults(s)}
        ${s.screen === "clean" && this.renderClean(s)}
        ${s.screen === "done" && this.renderDone(s)}
        ${this.renderToast(s)}
        ${this.renderReview(s)}
        ${this.renderSettings(s)}
        ${s.drag && this.renderGhost(s)}
        ${s.osDrag && html`<div class="os-drop"><b>Drop to scan</b><span>Reclaim will map the folder and flag what can be rebuilt.</span></div>`}
      </div>
    `;
  }

  renderHeader(s, showCrumbs) {
    const crumbs = showCrumbs ? s.crumbs : [];
    return html`
      <header class="top" data-tauri-drag-region>
        <div class="brand" onClick=${this.goStart}><b>Reclaim</b></div>
        <div class="crumbs" data-tauri-drag-region>
          ${crumbs.map((c, i) => html`
            <span class="c" style=${`color:${i === crumbs.length - 1 ? "var(--text)" : "var(--muted)"}`}
              onClick=${() => { this.setState({ screen: "results" }); this.navigate(c.id); }}>${i === 0 ? this.rootLabel() : c.name}</span>
            ${i < crumbs.length - 1 && html`<span class="sep">/</span>`}
          `)}
        </div>
        ${s.freedSession > 0 && html`<div class="freed"><span>Reclaimed</span><b>${fmt(s.freedSession)}</b></div>`}
        ${(s.screen === "results" || s.screen === "done") && html`<button class="btn" onClick=${this.goStart}>New scan</button>`}
        <button class="btn" onClick=${() => this.setState({ settings: true })}>Settings</button>
      </header>
    `;
  }

  renderStart(s) {
    const on = GROUPS.filter((g) => s.enabled[g.id]).length;
    const used = s.disk ? s.disk.total - s.disk.available : 0;
    const pct = s.disk ? `${((used / s.disk.total) * 100).toFixed(1)}%` : "0%";
    const usedLabel = s.disk ? `${fmt(used)} of ${fmt(s.disk.total)} used` : "";
    const folder = s.lastFolder || s.suggest[0];
    const sources = [
      { name: "System disk", path: "/", desc: "Everything, including apps and system files.", go: () => this.startScan("/") },
      { name: "Home", path: "~", desc: "Your files, dotfolders and app caches.", go: () => this.startScan(s.home) },
      folder
        ? { name: basename(folder), path: this.tilde(folder), desc: "Just your code. Fastest scan.", go: () => this.startScan(folder) }
        : { name: "Projects", path: "Choose…", desc: "Pick the folder where you keep code.", go: () => this.pickFolder() },
    ];
    return html`
      <main class="start"><div class="start-inner">
        <div class="hero">
          <div class="kicker" style="font-size:12px">${on} of ${GROUPS.length} detectors on</div>
          <h1>Find the build artifacts and caches eating your disk.</h1>
          <p>target/, node_modules, package-manager caches, DerivedData, framework build output. Everything flagged can be rebuilt or re-downloaded.</p>
        </div>
        <div class="sources">
          ${sources.map((x) => html`
            <div class="source" onClick=${x.go}>
              <div class="path">${x.path}</div>
              <div class="body"><div class="name">${x.name}</div><div class="desc">${x.desc}</div></div>
              <div style="display:flex;flex-direction:column;gap:8px">
                <div class="bar"><i style=${`width:${pct}`}></i></div>
                <div class="foot"><span>${usedLabel}</span><span>Scan →</span></div>
              </div>
            </div>`)}
        </div>
        <div class="drop" onClick=${() => this.pickFolder()}>
          <div><h3>Drop any folder here</h3><p>Or anywhere in this window. Click to choose one instead.</p></div>
          <div class="arrow">↓</div>
        </div>
      </div></main>
    `;
  }

  renderScan(s) {
    const sc = s.scan;
    const C = 1256.64;
    const known = sc.est > 0;
    const p = known ? Math.min(0.99, sc.bytes / sc.est) : 0;
    return html`
      <main class="split scan">
        <div class="scan-main">
          <div class="ring">
            <svg viewBox="0 0 440 440">
              <circle cx="220" cy="220" r="200" fill="none" stroke="#2c2a28" stroke-width="2" />
              ${known
                ? html`<circle cx="220" cy="220" r="200" fill="none" stroke="#ec3013" stroke-width="10" stroke-dasharray=${C} stroke-dashoffset=${(C * (1 - p)).toFixed(1)} style="transition:stroke-dashoffset 120ms linear" />`
                : html`<circle class="spinner" cx="220" cy="220" r="200" fill="none" stroke="#ec3013" stroke-width="10" stroke-dasharray=${`${C * 0.18} ${C}`} />`}
              <circle cx="220" cy="220" r="176" fill="none" stroke="#2c2a28" stroke-width="1" stroke-dasharray="2 6" />
            </svg>
            <div class="center">
              <div class="pct">${known ? `${Math.round(p * 100)}%` : fmt(sc.bytes)}</div>
              <div class="sub">${fmtNum(sc.files)} files · ${(sc.elapsed / 1000).toFixed(1)}s</div>
            </div>
          </div>
          <div class="scan-label">
            <div class="t">Scanning ${s.rootPath === s.home ? "Home" : s.rootPath === "/" ? "System disk" : basename(s.rootPath || "")}</div>
            <div class="p ellipsis">${this.tilde(sc.current || "")}</div>
            <button class="btn" style="margin-top:14px" onClick=${this.cancelScan}>Cancel</button>
          </div>
        </div>
        <aside class="side">
          <div class="side-head"><div class="stack"><div class="kicker">Found so far</div><div class="big-red">${fmt(sc.foundTotal)}</div></div></div>
          <div class="scroll">
            ${sc.found.map((f) => html`
              <div class="found-row" key=${f.path}>
                <div class="l"><div class="n ellipsis">${artLabel(f.path)}</div><div class="c">${GROUP_NAME[groupOf(f.rule)]}</div></div>
                <div class="s">${fmt(f.size)}</div>
              </div>`)}
          </div>
        </aside>
      </main>
    `;
  }

  buildSegments(s, artById, highlight, highlightPaths) {
    const R0 = 92, R1 = 292, w = (R1 - R0) / RING_DEPTH;
    const segs = [];
    const hovId = s.drag ? s.drag.item.id : s.hover;
    const colIds = new Set(s.collected.map((c) => c.id));
    let idx = 0;
    const lay = (n, path, a0, a1, d, junkAnc) => {
      const tot = Math.max(0, n.size - this.pendingAdj(path));
      if (tot <= 0 || d > RING_DEPTH) return;
      const kids = n.children
        .map((c) => ({ c, path: join(path, c.name) }))
        .filter((k) => !this.isPending(k.path))
        .map((k) => ({ ...k, size: Math.max(0, k.c.size - this.pendingAdj(k.path)) }))
        .filter((k) => k.size > 0);
      if (n.rest > 0) kids.push({ c: { id: `rest-${n.id}`, name: "Smaller items", kind: "rest", children: [], rest: 0, size: n.rest }, path: `${path}/…`, size: n.rest });
      kids.sort((x, y) => y.size - x.size);
      let a = a0;
      for (const k of kids) {
        const span = ((a1 - a0) * k.size) / tot, b = a + span;
        if (span > 0.008) {
          const c = k.c;
          const art = artById.get(c.id);
          const junk = junkAnc || this.isJunk(art);
          const col = colIds.has(c.id) || s.collected.some((x) => isUnder(k.path, x.path));
          const hov = hovId === c.id;
          const pad = Math.min(0.004, span / 5);
          const inert = c.kind === "rest" || c.kind === "small";
          const hl = highlight.has(c.id);
          const holdsHl = !hl && c.kind === "dir" && highlightPaths.some((p) => isUnder(p, k.path));
          const fill = inert ? (hov ? "#4a4644" : "#2a2827")
            : hl ? (col ? (hov ? HIGHLIGHT.collectedHover : HIGHLIGHT.collected) : (hov ? HIGHLIGHT.hover : HIGHLIGHT.fill))
            : holdsHl ? (hov ? "#6e5426" : "#4f3d1d")
            : junk && s.tab === "junk" ? (col ? (hov ? "#7a2a1d" : "#5c2219") : (hov ? "#ff5a3c" : "#ec3013"))
            : junk ? (hov ? "#8a4a3d" : "#6e3a2f")
            : col ? (hov ? "#8a7f7a" : "#6b625e")
            : (hov ? "#7d7774" : GREYS[d - 1]);
          segs.push({ key: c.id, d: arc(R0 + (d - 1) * w + 1.5, R0 + d * w - 1.5, a + pad, b - pad), fill, depth: d, i: idx++, node: c, path: k.path, size: k.size, inert, art, junk });
          if (c.children && c.children.length) lay(c, k.path, a, b, d + 1, junk);
        }
        a = b;
      }
    };
    if (s.view) lay(s.view, s.focusPath, 0, Math.PI * 2, 1, false);
    return segs;
  }

  renderResults(s) {
    const artById = new Map(s.arts.map((a) => [a.id, a]));
    const largeList = s.large.filter((f) => !this.isPending(f.path) && (s.largeKind === "all" || f.kind === s.largeKind));
    const toolList = s.arts.filter((a) => a.advice);
    const highlight = new Set(s.tab === "large" ? largeList.map((f) => f.id) : s.tab === "tools" ? toolList.map((a) => a.id) : []);
    const highlightPaths = s.tab === "large" ? largeList.map((f) => f.path) : s.tab === "tools" ? toolList.map((a) => a.path) : [];
    const segs = this.buildSegments(s, artById, highlight, highlightPaths);
    const largeById = new Map(s.large.map((f) => [f.id, f]));
    const junkList = s.arts.filter((a) => this.isJunk(a) && !this.isPending(a.path));
    const jt = junkList.reduce((a, b) => a + b.size, 0);
    const hseg = s.hover != null ? segs.find((g) => g.key === s.hover) : null;
    const hoverArt = s.hover != null && !hseg ? artById.get(s.hover) : null;
    const focusName = s.focusId === 0 ? this.rootLabel() : s.view ? s.view.name : "";
    let center;
    if (hseg) {
      const under = s.arts.filter((a) => isUnder(a.path, hseg.path) && this.isJunk(a));
      const lf = largeById.get(hseg.node.id);
      const sub = hseg.art && hseg.art.advice ? "Clean with its own tool"
        : hseg.junk && hseg.art ? GROUP_NAME[groupOf(hseg.art.rule)]
        : lf ? KIND_NAME[lf.kind] + (lf.blocked ? " · protected" : "")
        : hseg.art && hseg.art.blocked ? `Protected: ${hseg.art.blocked}`
        : under.length ? `${fmt(under.reduce((x, y) => x + y.size, 0))} reclaimable` : "Not reclaimable";
      center = { name: hseg.node.name, size: fmt(hseg.size), sub, color: hseg.junk ? "var(--accent-soft)" : lf ? HIGHLIGHT.hover : "var(--muted)" };
    } else if (s.hover != null && largeById.has(s.hover)) {
      const f = largeById.get(s.hover);
      center = { name: basename(f.path), size: fmt(f.size), sub: KIND_NAME[f.kind], color: HIGHLIGHT.hover };
    } else if (hoverArt) {
      center = { name: artLabel(hoverArt.path), size: fmt(hoverArt.size), sub: GROUP_NAME[groupOf(hoverArt.rule)], color: "var(--accent-soft)" };
    } else {
      const size = s.view ? Math.max(0, s.view.size - this.pendingAdj(s.focusPath)) : 0;
      center = s.focusId !== 0
        ? { name: focusName, size: fmt(size), sub: "↑ Up", color: "var(--muted)" }
        : { name: focusName, size: fmt(size), sub: `${fmt(jt)} reclaimable`, color: "var(--accent-soft)" };
    }

    const coll = s.collected;
    const ct = coll.reduce((a, b) => a + b.size, 0);
    const drag = s.drag;
    const ROW_CAP = 400, CHIP_CAP = 40;
    return html`
      <main class="split results">
        <section class="map-col">
          <div class="map-area">
            <div class="burst">
              <svg viewBox="0 0 600 600">
                ${segs.map((g) => html`
                  <path key=${g.key} d=${g.d}
                    onPointerDown=${g.inert ? null : (e) => this.down(e, this.itemFromNode(g.node, g.path, artById), "seg", g.node)}
                    onPointerEnter=${() => this.setState({ hover: g.key })}
                    onPointerLeave=${() => this.setState((st) => (st.hover === g.key ? { hover: null } : null))}
                    style=${`fill:${g.fill};opacity:${s.reveal ? 1 : 0};transform:scale(${s.reveal ? 1 : 0.55});transition:transform 700ms cubic-bezier(.2,.8,.2,1) ${s.reveal ? Math.min(500, (g.depth - 1) * 110 + g.i * 4) : 0}ms, opacity 450ms ease ${s.reveal ? Math.min(500, (g.depth - 1) * 110 + g.i * 4) : 0}ms, fill 160ms ease;cursor:${g.inert ? "default" : g.node.kind === "dir" ? "pointer" : "grab"}`} />`)}
              </svg>
              <div class="center">
                <div class="n ellipsis">${center.name}</div>
                <div class="s">${center.size}</div>
                <div class="u" style=${`color:${center.color}`}>${center.sub}</div>
              </div>
              ${s.focusId !== 0 && html`<div class="up" onClick=${this.goUp}></div>`}
            </div>
          </div>
          <div class="legend">
            <div class="keys">
              ${s.tab === "junk"
                ? html`<div class="k"><i style="background:#ec3013"></i>Reclaimable</div>`
                : html`<div class="k"><i style=${`background:${HIGHLIGHT.fill}`}></i>${s.tab === "large" ? "Large files" : "Needs its own tool"}</div>
                       <div class="k"><i style="background:#6e3a2f"></i>Reclaimable</div>`}
              <div class="k"><i style="background:#4f4b48"></i>Everything else</div>
            </div>
            <div>Click a ring to zoom · drag anything to the tray</div>
          </div>
        </section>

        <aside class="side">
          ${this.renderSideTabs(s, jt, largeList, toolList)}
          ${s.tab === "junk" && this.renderJunkTab(s, junkList, jt, focusName)}
          ${s.tab === "large" && this.renderLargeTab(s, largeList, focusName)}
          ${s.tab === "tools" && this.renderToolsTab(s, toolList)}
        </aside>
      </main>

      <footer class="tray-bar">
        <div class="tray" ref=${(el) => (this.trayRef.current = el)}
          style=${`background:${drag && drag.over === "tray" ? "rgba(236,48,19,0.10)" : "transparent"};outline:${drag ? (drag.over === "tray" ? "2px solid #ec3013" : "2px dashed #3a3735") : "0 solid transparent"}`}>
          ${coll.length === 0 && html`
            <div class="tray-hint" style=${`color:${drag ? "var(--text)" : "var(--dim)"}`}>
              <i></i>${drag ? "Drop here to collect" : "Drag folders here to collect them for cleaning"}
            </div>`}
          ${coll.slice(0, CHIP_CAP).map((c) => html`
            <div class=${`chip${c.junk ? "" : " plain"}`} key=${c.id}>
              <b>${c.label}</b><span>${fmt(c.size)}</span>
              <button class="x" onClick=${() => this.uncollect(c.id)}>×</button>
            </div>`)}
          ${coll.length > CHIP_CAP && html`<div class="chip plain"><b>+${fmtNum(coll.length - CHIP_CAP)} more</b><span></span><button class="x" style="visibility:hidden">×</button></div>`}
        </div>
        <div class="tray-total">
          <div style="display:flex;flex-direction:column;gap:2px">
            <div class="kicker">${coll.length === 1 ? "1 item" : `${fmtNum(coll.length)} items`}</div>
            <div class="v">${fmt(ct)}</div>
          </div>
          <button class=${`btn-primary${coll.length ? "" : " disabled"}`} onClick=${this.openReview}>Review & clean →</button>
        </div>
        <div class="trash-zone" ref=${(el) => (this.trashRef.current = el)}
          style=${`background:${drag && drag.over === "trash" ? "#ec3013" : drag ? "#1b1a19" : "transparent"};color:${drag && drag.over === "trash" ? "#fff" : drag ? "var(--text)" : "var(--dim)"}`}>
          <b>${drag && drag.over === "trash" ? "Release to trash" : "Trash zone"}</b>
          <span>${drag ? `Moves to Trash · undo for ${UNDO_MS / 1000} s` : "Drop here to trash immediately"}</span>
        </div>
      </footer>
    `;
  }

  renderSideTabs(s, jt, largeList, toolList) {
    const tabs = [
      { id: "junk", label: "Reclaimable", size: jt },
      { id: "large", label: "Large files", size: s.large.reduce((a, f) => a + f.size, 0) },
      { id: "tools", label: "Tools", size: toolList.reduce((a, t) => a + t.size, 0) },
    ];
    return html`
      <div class="side-tabs">
        ${tabs.map((t) => html`
          <div class=${`side-tab${s.tab === t.id ? " on" : ""}`} onClick=${() => this.setState({ tab: t.id, hover: null })}>
            <b>${t.label}</b><span>${fmt(t.size)}</span>
          </div>`)}
      </div>`;
  }

  rowHandlers(id) {
    return {
      onPointerEnter: () => this.setState({ hover: id }),
      onPointerLeave: () => this.setState((st) => (st.hover === id ? { hover: null } : null)),
    };
  }

  renderJunkTab(s, junkList, jt, focusName) {
    const ROW_CAP = 400;
    const coll = s.collected;
    return html`
      <div class="side-head">
        <div class="stack">
          <div class="kicker ellipsis">Reclaimable in ${focusName}</div>
          <div class="big-red">${fmt(jt)}</div>
        </div>
        <button class="btn accent-hover" onClick=${() => this.collect(junkList.map((a) => this.itemFromArt(a)))}>Collect all</button>
      </div>
      <div class="scroll">
        ${junkList.slice(0, ROW_CAP).map((a) => {
          const inTray = coll.some((c) => c.id === a.id || isUnder(a.path, c.path));
          const it = this.itemFromArt(a);
          const age = a.modified ? ` · ${daysSince(a.modified)}d old` : "";
          return html`
            <div class="jrow" key=${a.id} ...${this.rowHandlers(a.id)}
              style=${`opacity:${inTray ? 0.5 : 1};background:${s.hover === a.id ? "var(--row-hi)" : "transparent"}`}
              onPointerDown=${(e) => this.down(e, it, "row")}>
              <div class="l">
                <div class="n ellipsis">${it.label}</div>
                <div class="m ellipsis" title=${a.path}>${GROUP_NAME[groupOf(a.rule)]}${age}</div>
              </div>
              <div class="s">${fmt(a.size)}</div>
              <button class=${`tog${inTray ? " on" : ""}`} onPointerDown=${(e) => e.stopPropagation()}
                onClick=${() => this.toggleCollect(it)}>${inTray ? "✓" : "+"}</button>
            </div>`;
        })}
        ${junkList.length > ROW_CAP && html`<div class="more">+ ${fmtNum(junkList.length - ROW_CAP)} smaller items · Collect all includes them</div>`}
        ${junkList.length === 0 && html`<div class="note">Nothing reclaimable here. Go up a level or adjust detectors in Settings.</div>`}
      </div>`;
  }

  renderLargeTab(s, largeList, focusName) {
    const coll = s.collected;
    const counts = {};
    for (const f of s.large) counts[f.kind] = (counts[f.kind] || 0) + f.size;
    const total = largeList.reduce((a, f) => a + f.size, 0);
    const chip = (id, label, size) => html`
      <div class=${`kchip${s.largeKind === id ? " on" : ""}`} onClick=${() => this.setState({ largeKind: id })}>${label}${size ? html`<span>${fmt(size)}</span>` : null}</div>`;
    return html`
      <div class="side-head" style="flex-direction:column;align-items:stretch;gap:14px">
        <div class="stack">
          <div class="kicker ellipsis">Large files in ${focusName}</div>
          <div class="big-red" style=${`color:${HIGHLIGHT.fill}`}>${fmt(total)}</div>
        </div>
        <div style="display:flex;align-items:center;gap:10px">
          <span class="kicker">Over</span>
          <div class="mini-seg">
            ${LARGE_MINS.map((m) => html`<div class=${s.largeMin === m.v ? "on" : ""} onClick=${() => this.setLargeMin(m.v)}>${m.label}</div>`)}
          </div>
        </div>
        <div class="kchips">
          ${chip("all", "All")}
          ${KINDS.filter((k) => counts[k.id]).map((k) => chip(k.id, k.name, counts[k.id]))}
        </div>
      </div>
      <div class="scroll">
        ${largeList.slice(0, 500).map((f) => {
          const it = this.itemFromLarge(f);
          const inTray = coll.some((c) => c.id === f.id || isUnder(f.path, c.path));
          const where = this.tilde(parentOf(f.path));
          return html`
            <div class="jrow" key=${f.id} ...${this.rowHandlers(f.id)}
              style=${`opacity:${inTray ? 0.5 : 1};background:${s.hover === f.id ? "var(--row-hi)" : "transparent"};cursor:${f.blocked ? "default" : "grab"}`}
              onPointerDown=${f.blocked ? null : (e) => this.down(e, it, "row")}>
              <div class="l">
                <div class="n ellipsis" title=${f.path}>${it.label}</div>
                <div class="m ellipsis" title=${f.blocked || f.path} style=${f.blocked ? "color:var(--accent-soft)" : ""}>
                  ${f.blocked ? `Protected · ${where}` : `${KIND_NAME[f.kind]} · ${where}${f.modified ? ` · ${daysSince(f.modified)}d old` : ""}`}
                </div>
              </div>
              <div class="s">${fmt(f.size)}</div>
              ${f.blocked
                ? html`<button class="tog" title="Show in Finder" onPointerDown=${(e) => e.stopPropagation()} onClick=${() => invoke("reveal", { id: f.id })}>↗</button>`
                : html`<button class=${`tog${inTray ? " on" : ""}`} onPointerDown=${(e) => e.stopPropagation()}
                    onClick=${() => this.toggleCollect(it)}>${inTray ? "✓" : "+"}</button>`}
            </div>`;
        })}
        ${largeList.length === 0 && html`<div class="note">No files over ${fmt(s.largeMin)} here. Try a smaller size or go up a level.</div>`}
        ${largeList.length > 0 && html`<div class="more">Your own files, so they only ever go to the Trash. Files inside .git, app bundles and media libraries aren't listed.</div>`}
      </div>`;
  }

  renderToolsTab(s, toolList) {
    const total = toolList.reduce((a, t) => a + t.size, 0);
    return html`
      <div class="side-head">
        <div class="stack">
          <div class="kicker">Clean with its own tool</div>
          <div class="big-red" style=${`color:${HIGHLIGHT.fill}`}>${fmt(total)}</div>
        </div>
      </div>
      <div class="scroll">
        ${toolList.map((t) => html`
          <div class="trow" key=${t.id} ...${this.rowHandlers(t.id)} style=${`background:${s.hover === t.id ? "var(--row-hi)" : "transparent"}`}>
            <div class="top">
              <div class="l"><div class="n">${t.label}</div><div class="m ellipsis">${this.tilde(t.path)}</div></div>
              <div class="s">${fmt(t.size)}</div>
            </div>
            <div class="cmd"><code>${t.advice}</code><button class="btn" onClick=${() => this.copy(t.advice.split("   #")[0])}>Copy</button></div>
          </div>`)}
        ${toolList.length === 0 && html`<div class="note">Nothing here needs a separate tool.</div>`}
        ${toolList.length > 0 && html`<div class="more">Reclaim never deletes these itself: removing the files directly would break the tool that owns them. Run the command in Terminal, then rescan.</div>`}
      </div>`;
  }

  renderClean(s) {
    const c = s.clean;
    if (!c) return null;
    const pct = c.total ? (c.freed / c.total) * 100 : 0;
    return html`
      <main class="split clean">
        <div class="clean-main">
          <div class="kicker" style="font-size:12px">${c.mode === "delete" ? "Deleting permanently" : "Moving to Trash"}</div>
          <div class="num">${fmt(c.shown)}</div>
          <div class="of">of ${fmt(c.total)}</div>
          <div class="progress"><i style=${`width:${pct.toFixed(1)}%`}></i></div>
        </div>
        <aside class="side"><div class="scroll">
          ${c.items.map((it) => {
            const mark = it.status === "done" ? "✓" : it.status === "active" ? "●" : it.status === "failed" ? "✕" : "—";
            const color = it.status === "queued" ? "var(--dim)" : "var(--accent)";
            return html`
              <div class="citem" key=${it.id} style=${`opacity:${it.status === "queued" ? 0.45 : 1}`}>
                <div class="mk" style=${`color:${color};animation:${it.status === "active" ? "pulse 700ms ease infinite" : "none"}`}>${mark}</div>
                <div class="l">
                  <div class="n ellipsis">${it.label}</div>
                  <div class=${`p ellipsis${it.error ? " err" : ""}`} title=${it.error || it.path}>${it.error ? `Skipped: ${it.error}` : this.tilde(it.path)}</div>
                </div>
                <div class="s">${fmt(it.size)}</div>
              </div>`;
          })}
        </div></aside>
      </main>
    `;
  }

  renderDone(s) {
    const lc = s.lastClean;
    if (!lc) return null;
    const total = (lc.after || lc.before || {}).total || 1;
    const usedB = lc.before ? lc.before.total - lc.before.available : 0;
    const usedA = lc.after ? lc.after.total - lc.after.available : usedB;
    const note = lc.mode === "delete"
      ? "The space is available now. Everything removed will be rebuilt or re-downloaded the next time a project needs it."
      : "Empty the Trash to free the space. Until then you can restore anything from it.";
    return html`
      <main class="done"><div class="done-inner">
        <div class="hero">
          <div class="kicker" style="font-size:12px">${lc.mode === "delete" ? "Deleted permanently" : "Moved to Trash"}</div>
          <h1><em>${fmt(lc.freed)}</em> back.</h1>
          <p>${note}</p>
        </div>
        ${lc.before && html`
          <div style="display:flex;flex-direction:column;gap:14px;max-width:720px">
            <div class="disk-row"><span>Before</span><div class="b"><i style=${`width:${((usedB / total) * 100).toFixed(1)}%;background:#4f4b48`}></i></div><span>${fmt(usedB)} used</span></div>
            <div class="disk-row" style="color:var(--text)"><span>After</span><div class="b"><i style=${`width:${((usedA / total) * 100).toFixed(1)}%;background:#a19c98`}></i></div><span>${fmt(usedA)} used</span></div>
          </div>`}
        ${lc.failed.length > 0 && html`
          <div class="skipped">
            <div class="h">${lc.failed.length} ${lc.failed.length === 1 ? "item was" : "items were"} skipped by safety checks</div>
            ${lc.failed.slice(0, 50).map((f) => html`<div class="r"><div class="ellipsis">${this.tilde(f.path)}</div><div class="e">${f.error}</div></div>`)}
          </div>`}
        <div style="display:flex;gap:12px">
          <button class="btn-primary btn-lg" style="min-width:170px" onClick=${() => { this.setState({ screen: "results" }); this.navigate(0); }}>Back to map</button>
          <button class="btn btn-lg" style="height:46px" onClick=${this.goStart}>New scan</button>
        </div>
      </div></main>
    `;
  }

  renderToast(s) {
    const t = s.toast;
    return html`
      <div class="toast" style=${`bottom:${t ? (s.screen === "results" ? "120px" : "32px") : "16px"};opacity:${t ? 1 : 0};pointer-events:${t ? "auto" : "none"}`}>
        <div class="in">
          <div class="t">${t ? t.text : ""}</div>
          ${t && t.undo && html`<button onClick=${this.undo}>Undo</button>`}
        </div>
        <div class="bar2" style=${`width:${s.toastW};transition:width ${s.toastMs}ms linear`}></div>
      </div>
    `;
  }

  renderReview(s) {
    const coll = s.collected;
    const ct = coll.reduce((a, b) => a + b.size, 0);
    const nonArt = coll.filter((c) => !c.art).length;
    const modes = [
      { v: "trash", label: "Move to Trash", desc: "Recoverable until you empty it." },
      { v: "delete", label: "Delete permanently", desc: nonArt ? `Frees space now. No undo. ${nonArt} non-cache ${nonArt === 1 ? "item goes" : "items go"} to Trash.` : "Frees space now. No undo." },
    ];
    const label = s.mode === "delete" ? `Delete ${fmt(ct)}` : s.mode === "trash" ? `Move ${fmt(ct)} to Trash` : "Choose how to clean";
    return html`
      <div class="scrim" style=${`opacity:${s.review ? 1 : 0};pointer-events:${s.review ? "auto" : "none"}`} onClick=${() => this.setState({ review: false })}>
        <div class="modal" style=${`transform:translateY(${s.review ? "0px" : "18px"})`} onClick=${(e) => e.stopPropagation()}>
          <div class="head">
            <div class="kicker">Review · ${coll.length === 1 ? "1 item" : `${fmtNum(coll.length)} items`}</div>
            <h2>Clean ${fmt(ct)}</h2>
          </div>
          <div class="list">
            ${coll.slice(0, 300).map((c) => {
              const note = c.junk ? `${this.tilde(c.path)} · rebuilt on next build`
                : c.large ? `${this.tilde(c.path)} · your file, goes to Trash`
                : c.blocked ? `Protected: ${c.blocked}`
                : c.art ? `${this.tilde(c.path)} · detector off or too recent`
                : `${this.tilde(c.path)} · not a cache, contains your files`;
              return html`
                <div class="rrow" key=${c.id}>
                  <div class="l"><div class="n ellipsis">${c.label}</div><div class="m ellipsis" style=${`color:${c.junk ? "var(--dim)" : c.large ? HIGHLIGHT.hover : "var(--accent-soft)"}`} title=${c.path}>${note}</div></div>
                  <div class="s">${fmt(c.size)}</div>
                  <button class="x" onClick=${() => this.uncollect(c.id)}>×</button>
                </div>`;
            })}
            ${coll.length > 300 && html`<div class="more">+ ${fmtNum(coll.length - 300)} more</div>`}
          </div>
          <div class="foot">
            <div class="modes">
              ${modes.map((m) => html`
                <div class=${`mode${s.mode === m.v ? " on" : ""}`} onClick=${() => this.setState({ mode: m.v })}>
                  <b>${m.label}</b><span>${m.desc}</span>
                </div>`)}
            </div>
            <div class="acts">
              <button class="btn" onClick=${() => this.setState({ review: false })}>Cancel</button>
              <button class=${`btn-primary${s.mode && coll.length ? "" : " disabled"}`} style="min-width:170px" onClick=${() => this.confirmClean()}>${label}</button>
            </div>
          </div>
        </div>
      </div>
    `;
  }

  renderSettings(s) {
    const sizes = {};
    for (const a of s.allArts) { if (a.advice) continue; const g = groupOf(a.rule); sizes[g] = (sizes[g] || 0) + a.size; }
    const seg = (key, opts) => html`
      <div class="seg" style=${`grid-template-columns:repeat(${opts.length},1fr)`}>
        ${opts.map((o) => html`<div class=${s[key] === o.v ? "on" : ""} onClick=${() => this.setSetting({ [key]: o.v })}>${o.label}</div>`)}
      </div>`;
    const addEx = () => {
      const v = s.exInput.trim().replace(/\/+$/, "");
      if (!v) return;
      this.setSetting({ excluded: s.excluded.includes(v) ? s.excluded : [...s.excluded, v], exInput: "" });
    };
    return html`
      <div class="drawer-scrim" style=${`opacity:${s.settings ? 1 : 0};pointer-events:${s.settings ? "auto" : "none"}`} onClick=${() => this.setState({ settings: false })}></div>
      <aside class="drawer" style=${`transform:translateX(${s.settings ? "0%" : "104%"})`}>
        <div class="head"><b>Settings</b><button class="btn" onClick=${() => this.setState({ settings: false })}>×</button></div>
        <div class="scroll">
          <div class="sec kicker">Detectors</div>
          ${GROUPS.map((g) => {
            const on = s.enabled[g.id];
            return html`
              <div class="det" key=${g.id} onClick=${() => this.setSetting({ enabled: { ...s.enabled, [g.id]: !on } })}>
                <div class="l"><div class="n" style=${`color:${on ? "var(--text)" : "var(--muted)"}`}>${g.name}</div><div class="p ellipsis" title=${g.pat}>${g.pat}</div></div>
                <div class="sz">${sizes[g.id] ? fmt(sizes[g.id]) : ""}</div>
                <div class="switch" style=${`background:${on ? "#ec3013" : "#3a3735"}`}><i style=${`left:${on ? "19px" : "3px"}`}></i></div>
              </div>`;
          })}
          <div class="sec kicker">Only flag folders untouched for</div>
          ${seg("minAge", [{ label: "Any", v: 0 }, { label: "7 days", v: 7 }, { label: "30 days", v: 30 }, { label: "90 days", v: 90 }])}
          <div class="sec kicker">When cleaning</div>
          ${seg("defMode", [{ label: "Ask", v: "ask" }, { label: "Trash", v: "trash" }, { label: "Delete", v: "delete" }])}
          <div class="hint">Trash-zone drops always move to Trash and can be undone. Only detected caches can ever be deleted permanently.</div>
          <div class="sec kicker">Never touch</div>
          ${s.excluded.map((p) => html`
            <div class="ex" key=${p}><div>${p}</div><button class="x" onClick=${() => this.setSetting({ excluded: s.excluded.filter((x) => x !== p) })}>×</button></div>`)}
          <div style="padding:12px 24px 8px">
            <input class="ex-input" value=${s.exInput} placeholder="Add a path, then press Enter"
              onInput=${(e) => this.setState({ exInput: e.target.value })}
              onKeyDown=${(e) => { if (e.key === "Enter") addEx(); }} />
          </div>
          <div class="hint" style="padding-bottom:32px">Always protected: anything outside your home folder, top-level home folders, ~/Library (except caches), every hidden folder in your home (~/.ssh, ~/.nvm, app plugin folders…) apart from ~/.cache and the package caches above, and conda installs. Nothing inside an installed package (node_modules, site-packages), a .git folder or an .app bundle is ever flagged.</div>
        </div>
      </aside>
    `;
  }

  renderGhost(s) {
    const d = s.drag;
    return html`
      <div class="ghost" style=${`left:${d.x + 14}px;top:${d.y + 10}px;background:${d.item.junk ? "#ec3013" : "#4f4b48"};transform:scale(${d.over ? 1.08 : 1}) rotate(-2deg)`}>
        ${d.item.label}<span>${fmt(d.item.size)}</span>
      </div>
    `;
  }
}

render(html`<${App} />`, document.getElementById("root"));
