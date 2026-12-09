// AppLauncher for OpenDeck: a key that starts an installed app, showing the app's own
// sharp icon (SVG or the largest PNG of your icon theme) or, for Steam games, the
// game's library art. Press = launch, with a short spark animation round the border.
//
// Stream Deck SDK v2 protocol over the local WebSocket. Zero dependencies: Node >= 22
// ships a global WebSocket client. Frames are SVGs pushed with setImage.

const { listApps, findApp, appVisual, appsForPicker, fileUri } = require("./apps.js");
const { renderKey, gameArt, GAME_DEFS, LAUNCH_MS, TILE } = require("./render.js");
const { launch } = require("./launch.js");
const { raise, isRunning } = require("./focus.js");
const raster = require("./raster.js");

// ---------- CLI args (-port N -pluginUUID U -registerEvent E -info {...}) ----------
const args = {};
for (let i = 2; i < process.argv.length; i += 2) args[process.argv[i].replace(/^-+/, "")] = process.argv[i + 1];
const log = (...m) => console.error("[applauncher]", ...m);

const TICK_MS = 66;            // ~15 fps while a launch animation runs
const DEBOUNCE_MS = 700;       // a second press this soon is ignored (no double launch)
const DEFAULTS = { app: "", appName: "", showName: true, name: "", art: "banner", args: "", customIcon: "", newInstance: false };
const MAX_ICON = 400 * 1024;   // custom icon upload limit (stored in the key's settings)

// ---------- key model (what the renderer draws) ----------
// Big inputs are pre-rendered at key size once (raster.js, cached on disk), so the
// animation frames stay small. Without rsvg-convert the originals are embedded and the
// key skips the animation.
function buildModel(s) {
  if (!s.app) return { kind: "empty" };
  const app = findApp(s.app);
  const name = s.name || (app ? app.name : s.appName || s.app);
  if (!app) return { kind: "missing", name, icon: s.customIcon || null };
  const v = appVisual(app);
  const base = { name, showName: s.showName !== false, accent: v.accent, app };
  if (s.customIcon) return { ...base, kind: "app", icon: s.customIcon, light: s.customIcon.length < 120000 };
  if (app.steamId && v.art && (v.art.hero || v.art.cover)) {
    const mode = s.art === "cover" && v.art.cover ? "cover" : "banner";
    const layers = { mode, hero: v.art.hero && fileUri(v.art.hero), logo: v.art.logo && fileUri(v.art.logo), cover: v.art.cover && fileUri(v.art.cover) };
    const art = gameArt(layers, name, base.showName);
    const flat = raster.svgToPngUri(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="9 9 126 126" width="144" height="144"><defs>${GAME_DEFS}</defs><g clip-path="url(#cv)">${art}</g></svg>`, 144);
    if (flat) return { ...base, kind: "game", art: { image: flat }, light: true };
    return { ...base, kind: "game", art: layers, light: false };
  }
  let icon = v.icon;
  if (icon && icon.length > 90000) icon = raster.thumbUri(icon, 288) || icon; // huge SVGs / PNGs
  return { ...base, kind: "app", icon, light: !icon || icon.length < 160000 };
}

// ---------- per-key state ----------
class Key {
  constructor(context, action, settings = {}) {
    this.context = context;
    this.action = action;
    this.settings = { ...DEFAULTS, ...settings };
    this.model = null;
    this.animAt = 0;       // ms the launch animation started (0 = idle)
    this.failed = false;
    this.lastPress = 0;
    this.lastSvg = "";
    this.rebuild();
  }

  rebuild() {
    try { this.model = buildModel(this.settings); } catch (e) { log("model:", e.message); this.model = { kind: "missing", name: this.settings.appName || "?" }; }
    // remember the name, so a later uninstall still shows which app this key was
    if (this.model.app && this.settings.appName !== this.model.app.name) { this.settings.appName = this.model.app.name; this.save(); }
    this.lastSvg = "";
  }

  save() { send({ event: "setSettings", context: this.context, payload: this.settings }); }

  anim(now) {
    if (!this.animAt) return { k: 1 };
    const k = Math.min(1, (now - this.animAt) / LAUNCH_MS);
    if (k >= 1) { this.animAt = 0; this.failed = false; return { k: 1 }; }
    return { k, failed: this.failed };
  }

  svg(now = Date.now()) { return renderKey(this.model, this.anim(now)); }

  render(force = false, now = Date.now()) {
    const a = this.anim(now);
    // Heavy keys (no rasteriser for big art) only get the start and end frames.
    if (!force && a.k < 1 && this.model && this.model.light === false && now - this.animAt > 120) return;
    const svg = renderKey(this.model, a);
    if (!force && svg === this.lastSvg) return;
    this.lastSvg = svg;
    send({ event: "setImage", context: this.context, payload: { image: "data:image/svg+xml;base64," + Buffer.from(svg).toString("base64"), target: 0, state: 0 } });
  }

  async press(now = Date.now()) {
    if (now - this.lastPress < DEBOUNCE_MS) return;
    this.lastPress = now;
    const m = this.model;
    if (!m || m.kind === "empty") return;
    this.animAt = now;
    this.failed = false;
    if (m.kind === "missing") { this.failed = true; return; }
    // Already open? Switch to it instead of starting another copy: apps like Chrome web
    // apps (PWAs) or Firefox open a new window on every launch. KDE only; elsewhere we
    // can't see other apps' windows and always launch.
    if (!this.settings.newInstance && (await isRunning(m.app).catch(() => false))) {
      raise(m.app).catch(() => {});
      return;
    }
    // KDE: bring its window up (Wayland won't let the app raise itself); runs alongside the launch
    raise(m.app).catch(() => {});
    const ok = await launch(m.app, this.settings.args);
    if (!ok) { this.failed = true; log("could not start", m.app.id); }
  }
}

// ---------- Stream Deck SDK v2 protocol ----------
let ws = null;
const keys = new Map(); // context -> Key

function send(obj) {
  if (ws && ws.readyState === 1) ws.send(JSON.stringify(obj));
}

function toInspector(k, payload) {
  send({ event: "sendToPropertyInspector", action: k.action, context: k.context, payload });
}
function sendPreview(k) { toInspector(k, { type: "preview", svg: k.svg(), info: describe(k) }); }
function describe(k) {
  const m = k.model;
  if (!m || m.kind === "empty") return "";
  if (m.kind === "missing") return "This app is no longer installed.";
  if (m.kind === "game") return `Steam game · library art${m.light === false ? " (install librsvg for the launch animation)" : ""}`;
  if (k.settings.customIcon) return "Custom icon";
  const v = appVisual(m.app);
  return `${v.iconInfo}${v.mono ? " · monochrome, painted light" : ""}`;
}

function applyConfig(k, p) {
  const s = k.settings;
  if (typeof p.app === "string") { if (p.app !== s.app) s.customIcon = ""; s.app = p.app; }
  if (typeof p.showName === "boolean") s.showName = p.showName;
  if (typeof p.name === "string") s.name = p.name.trim().slice(0, 40);
  if (p.art === "banner" || p.art === "cover") s.art = p.art;
  if (typeof p.args === "string") s.args = p.args.slice(0, 500);
  if (typeof p.newInstance === "boolean") s.newInstance = p.newInstance;
  if (typeof p.customIcon === "string") {
    s.customIcon = /^data:image\/(png|jpeg|svg\+xml);base64,/.test(p.customIcon) && p.customIcon.length <= MAX_ICON * 1.4 ? p.customIcon : "";
  }
}

function handle(msg) {
  const { event, context, payload = {} } = msg;
  const k = keys.get(context);
  switch (event) {
    case "willAppear": {
      const key = new Key(context, msg.action, payload.settings || {});
      keys.set(context, key);
      // Text lives in the image; keep the OpenDeck title empty so nothing overlaps it.
      send({ event: "setTitle", context, payload: { title: "", target: 0, state: 0 } });
      key.render(true);
      break;
    }
    case "willDisappear":
      keys.delete(context);
      break;
    case "keyUp":
      if (k) k.press().catch((e) => log("press:", e.message));
      break;
    case "didReceiveSettings":
      if (k && payload.settings) {
        const before = JSON.stringify(k.settings);
        k.settings = { ...DEFAULTS, ...payload.settings };
        if (JSON.stringify(k.settings) !== before) { k.rebuild(); k.render(true); }
      }
      break;
    case "propertyInspectorDidAppear":
      // the panel asks for the app list itself (getApps) once its socket is open
      break;
    case "sendToPlugin": {
      if (!k) break;
      const p = payload || {};
      if (p.type === "getApps") {
        listApps(true); // pick up apps installed since the last look
        k.rebuild();
        k.render(true);
        toInspector(k, { type: "apps", apps: appsForPicker(), settings: k.settings, rsvg: raster.available() });
        sendPreview(k);
      } else if (p.type === "config") {
        applyConfig(k, p);
        k.save();
        k.rebuild();
        k.render(true);
        sendPreview(k);
      } else if (p.type === "launch") {
        k.press().catch(() => {});
      }
      break;
    }
    default:
      break;
  }
}

function tick(now = Date.now()) {
  for (const k of keys.values()) {
    if (!k.animAt) continue; // idle keys are drawn once, on change
    try { k.render(false, now); } catch (e) { log("render:", e.message); }
  }
}

function connect() {
  if (!args.port || !args.pluginUUID || !args.registerEvent) {
    console.error("applauncher: missing -port / -pluginUUID / -registerEvent");
    process.exit(1);
  }
  ws = new WebSocket(`ws://127.0.0.1:${args.port}`);
  ws.addEventListener("open", () => {
    ws.send(JSON.stringify({ event: args.registerEvent, uuid: args.pluginUUID }));
    log("registered", args.pluginUUID);
    setInterval(tick, TICK_MS);
  });
  ws.addEventListener("message", (e) => {
    let msg;
    try { msg = JSON.parse(e.data); } catch { return; }
    try { handle(msg); } catch (err) { log(err); }
  });
  ws.addEventListener("close", () => process.exit(0)); // OpenDeck owns our lifetime
  ws.addEventListener("error", () => {});
}

if (require.main === module) connect();

module.exports = { Key, buildModel, handle, tick, keys, _setSocket: (s) => { ws = s; } };
