// Launch an app the way the desktop menu does, from its .desktop entry:
// Exec= is split per the Desktop Entry spec (quoting, escapes, field codes), extra
// arguments are appended, Terminal=true apps open in a terminal, Path= is the working
// directory. The app is started detached with a clean desktop environment.

const fs = require("node:fs");
const path = require("node:path");
const os = require("node:os");
const { spawn } = require("node:child_process");

// Split an Exec value into argv. Double quotes group; inside them \" \` \$ \\ escape.
function splitExec(exec) {
  const out = [];
  let cur = "", quoted = false, has = false;
  for (let i = 0; i < exec.length; i++) {
    const ch = exec[i];
    if (quoted) {
      if (ch === "\\" && i + 1 < exec.length && '"`$\\'.includes(exec[i + 1])) { cur += exec[++i]; continue; }
      if (ch === '"') { quoted = false; continue; }
      cur += ch;
    } else if (ch === '"') { quoted = true; has = true; }
    else if (ch === " " || ch === "\t") { if (cur || has) out.push(cur); cur = ""; has = false; }
    else if (ch === "\\" && i + 1 < exec.length) { cur += exec[++i]; }
    else cur += ch;
  }
  if (cur || has) out.push(cur);
  return out;
}

// Expand field codes: no files/URLs are passed, so %f %F %u %U drop out. out.slot is
// where they were: the place for extra arguments (before a "--" that precedes them).
function expandFieldCodes(argv, app) {
  const out = [];
  for (const a of argv) {
    if (/^%[fFuUdDnNvm]$/.test(a)) {
      if (out.slot === undefined) out.slot = out[out.length - 1] === "--" ? out.length - 1 : out.length;
      continue;
    }
    if (a === "%i") { if (app.icon) out.push("--icon", app.icon); continue; }
    out.push(a.replace(/%(.)/g, (m, c) => (c === "%" ? "%" : c === "c" ? app.name : c === "k" ? app.file : "")));
  }
  return out;
}

// Extra arguments typed in the settings panel: split like a simple shell would.
function splitArgs(s) {
  const out = [];
  const re = /"((?:\\.|[^"\\])*)"|'([^']*)'|(\S+)/g;
  let m;
  while ((m = re.exec(s || ""))) out.push(m[1] !== undefined ? m[1].replace(/\\(.)/g, "$1") : m[2] !== undefined ? m[2] : m[3]);
  return out;
}

// PATH for launched apps: the user's own PATH (passed through by run.sh) minus any
// AppImage mount, plus the usual user and Flatpak/Snap bin dirs.
function desktopEnv() {
  const env = { ...process.env };
  const user = (process.env.APPLAUNCHER_USER_PATH || "").split(":").filter((d) => d && !/\/tmp\/\.mount_|squashfs-root/.test(d));
  const extra = [path.join(os.homedir(), ".local/bin"), "/usr/local/bin", "/usr/bin", "/bin", "/var/lib/flatpak/exports/bin", path.join(os.homedir(), ".local/share/flatpak/exports/bin"), "/snap/bin"];
  env.PATH = [...new Set([...user, ...extra])].join(":");
  delete env.APPLAUNCHER_USER_PATH;
  return env;
}

function findOnPath(bin, env) {
  if (bin.includes("/")) return fs.existsSync(bin) ? bin : null;
  for (const d of env.PATH.split(":")) { const p = path.join(d, bin); try { fs.accessSync(p, fs.constants.X_OK); return p; } catch {} }
  return null;
}

function terminalCommand(argv, env) {
  const prefs = [process.env.TERMINAL, "x-terminal-emulator", "konsole", "gnome-terminal", "kgx", "ptyxis", "xfce4-terminal", "alacritty", "kitty", "foot", "wezterm", "xterm"].filter(Boolean);
  for (const t of prefs) {
    const bin = findOnPath(t, env);
    if (!bin) continue;
    const name = path.basename(bin);
    if (/gnome-terminal|kgx|ptyxis/.test(name)) return [bin, "--", ...argv];
    if (name === "wezterm") return [bin, "start", "--", ...argv];
    return [bin, "-e", ...argv];
  }
  return null;
}

// Build the command for an app (exported for tests). Returns { argv, cwd } or null.
function command(app, extraArgs = "") {
  const env = desktopEnv();
  let argv = expandFieldCodes(splitExec(app.exec || ""), app);
  if (!argv.length) {
    // No Exec (DBus-activated apps): let the desktop launch the entry.
    for (const [t, ...a] of [["gio", "launch", app.file], ["gtk-launch", app.id], ["kioclient", "exec", app.file]]) {
      const bin = findOnPath(t, env);
      if (bin) return { argv: [bin, ...a], cwd: os.homedir(), env };
    }
    return null;
  }
  const slot = argv.slot === undefined ? argv.length : argv.slot;
  argv = [...argv.slice(0, slot), ...splitArgs(extraArgs), ...argv.slice(slot)];
  if (app.terminal) { const t = terminalCommand(argv, env); if (t) argv = t; }
  const cwd = app.workdir && fs.existsSync(app.workdir) ? app.workdir : os.homedir();
  return { argv, cwd, env };
}

// Start it; resolves true when the process spawned, false when it could not.
function launch(app, extraArgs = "") {
  return new Promise((resolve) => {
    const cmd = command(app, extraArgs);
    if (!cmd) return resolve(false);
    let done = false;
    try {
      const child = spawn(cmd.argv[0], cmd.argv.slice(1), { cwd: cmd.cwd, env: cmd.env, detached: true, stdio: "ignore" });
      child.once("error", () => { if (!done) { done = true; resolve(false); } });
      child.once("spawn", () => { if (!done) { done = true; child.unref(); resolve(true); } });
    } catch { resolve(false); }
  });
}

module.exports = { launch, command, splitExec, splitArgs, expandFieldCodes };
