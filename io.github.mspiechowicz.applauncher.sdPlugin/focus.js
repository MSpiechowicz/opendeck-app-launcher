// Bring the launched app to the front on KDE Plasma (KWin).
//
// On Wayland a window may not raise itself without an activation token from a focused
// app, and the plugin runs in the background. So a single-instance app that is already
// running (Discord in the tray, a minimised Steam) receives the launch but stays hidden.
// KWin scripts may activate windows, so on launch we load a tiny script that restores
// and focuses the app's existing window right away, then switches to a NEW window of
// the app if one opens within WAIT_MS (Firefox, a game). Other desktops: no-op.

const fs = require("node:fs");
const path = require("node:path");
const os = require("node:os");
const { execFile } = require("node:child_process");

const WAIT_MS = 1500;
const CACHE = path.join(process.env.XDG_CACHE_HOME || path.join(os.homedir(), ".cache"), "opendeck-applauncher");
const isKde = () => /KDE/i.test(process.env.XDG_CURRENT_DESKTOP || "") && !!process.env.DBUS_SESSION_BUS_ADDRESS;
const GDBUS = ["/usr/bin/gdbus", "/bin/gdbus"].find((p) => fs.existsSync(p)) || null;

function gdbus(args) {
  return new Promise((resolve) => {
    execFile(GDBUS, ["call", "--session", "--dest", "org.kde.KWin", ...args], { timeout: 3000 }, (err, out) => resolve(err ? null : String(out)));
  });
}

// Names KWin may know the app's windows by: desktop file id, StartupWMClass, binary name,
// and Steam's per-game class.
function matchers(app) {
  const ids = new Set();
  const add = (v) => { if (v) ids.add(String(v).toLowerCase()); };
  add(app.id); add(app.id.split(".").pop()); add(app.wmClass);
  // The program name helps for apps whose window class is just the binary, but not for
  // browser web apps (PWAs): there it would match the browser's own windows.
  const bin = (app.exec || "").trim().split(/\s+/)[0];
  const webApp = /\s--app(-id)?[= ]/.test(" " + (app.exec || ""));
  if (bin && !webApp && !app.wmClass && !["env", "flatpak", "sh", "bash", "steam"].includes(path.basename(bin))) add(path.basename(bin));
  if (app.steamId) add("steam_app_" + app.steamId);
  return [...ids];
}

function script(ids, name) {
  return `
const ids = ${JSON.stringify(ids)};
const ws = workspace;
const list = () => (ws.windowList ? ws.windowList() : ws.clientList());
const ours = (w) => w && w.normalWindow !== false && [w.resourceClass, w.resourceName, w.desktopFileName]
  .some((v) => v && ids.includes(String(v).toLowerCase().replace(/\\.desktop$/, "")));
const focus = (w) => { w.minimized = false; if ("activeWindow" in ws) ws.activeWindow = w; else ws.activeClient = w; };
// An existing window comes up at once (Discord in the tray, a minimised Steam)...
const found = list().filter(ours);
const exact = found.filter((w) => w.desktopFileName && String(w.desktopFileName).toLowerCase().replace(/\.desktop$/, "") === ids[0]);
const pick = (exact.length ? exact : found);
if (pick.length) focus(pick[pick.length - 1]);
// ...and a window that opens in the next moment (new Firefox window, a game) wins.
let done = false;
const sig = ws.windowAdded || ws.clientAdded;
sig.connect((w) => { if (!done && ours(w)) { done = true; focus(w); } });
const t = new QTimer(); t.singleShot = true; t.interval = ${WAIT_MS};
t.timeout.connect(() => { done = true; });
t.start();
`;
}

// Is a window of this app open right now? Asks KWin's window search (the krunner
// "Windows" runner) for each name, then confirms every hit with getWindowInfo, since the
// search is fuzzy (it also matches captions, e.g. a browser tab titled "Discord").
async function isRunning(app) {
  if (!isKde() || !GDBUS) return false;
  const ids = matchers(app);
  const seen = new Set();
  for (const q of ids) {
    const out = await gdbus(["--object-path", "/WindowsRunner", "--method", "org.kde.krunner1.Match", q]);
    for (const m of (out || "").matchAll(/'\d+_(\{[0-9a-fA-F-]+\})'/g)) {
      if (seen.has(m[1])) continue;
      seen.add(m[1]);
      const info = await gdbus(["--object-path", "/KWin", "--method", "org.kde.KWin.getWindowInfo", m[1]]);
      if (!info) continue;
      const field = (k) => ((info.match(new RegExp(`'${k}': <'([^']*)'>`)) || [])[1] || "").toLowerCase().replace(/\.desktop$/, "");
      if (["resourceClass", "resourceName", "desktopFile"].some((k) => ids.includes(field(k)))) return true;
    }
  }
  return false;
}

let seq = 0;
async function raise(app) {
  if (!isKde() || !GDBUS) return false;
  const ids = matchers(app);
  if (!ids.length) return false;
  const name = `applauncher-raise-${process.pid}-${++seq}`;
  const file = path.join(CACHE, name + ".js");
  try { fs.mkdirSync(CACHE, { recursive: true }); fs.writeFileSync(file, script(ids, name)); } catch { return false; }
  const out = await gdbus(["--object-path", "/Scripting", "--method", "org.kde.kwin.Scripting.loadScript", file, name]);
  const m = out && out.match(/(-?\d+)/);
  if (m && Number(m[1]) >= 0) await gdbus(["--object-path", `/Scripting/Script${m[1]}`, "--method", "org.kde.kwin.Script.run"]);
  // unload once it has had its chance
  setTimeout(() => {
    gdbus(["--object-path", "/Scripting", "--method", "org.kde.kwin.Scripting.unloadScript", name]).finally(() => fs.rm(file, { force: true }, () => {}));
  }, WAIT_MS + 1500).unref?.();
  return !!m;
}

module.exports = { raise, isRunning, matchers, _script: script };
