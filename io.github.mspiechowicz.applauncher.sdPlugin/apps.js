// Installed applications, their sharpest icon and, for Steam games, their library art.
//
// - Apps come from .desktop files (freedesktop Desktop Entry spec) in XDG_DATA_HOME,
//   XDG_DATA_DIRS, Flatpak and Snap export dirs. The desktop file ID is the stable key.
// - Icons follow the icon theme spec (simplified): the current theme, its Inherits
//   chain, hicolor, then /usr/share/pixmaps. Unlike many launchers we never settle for a
//   small raster: SVG first, otherwise the largest PNG.
// - Steam games (Exec has steam://rungameid/<id>) use the art Steam keeps locally in
//   appcache/librarycache: banner (hero), logo and cover. Nothing is downloaded.
// - accent(): the icon's own dominant colour, used for the key border.

const fs = require("node:fs");
const path = require("node:path");
const os = require("node:os");
const zlib = require("node:zlib");
const { spawnSync } = require("node:child_process");
const raster = require("./raster.js");

const HOME = os.homedir();
const exists = (p) => { try { fs.accessSync(p); return true; } catch { return false; } };
const readText = (p) => { try { return fs.readFileSync(p, "utf8"); } catch { return null; } };

function dataDirs() {
  const home = process.env.XDG_DATA_HOME || path.join(HOME, ".local/share");
  const sys = (process.env.XDG_DATA_DIRS || "/usr/local/share:/usr/share").split(":").filter(Boolean);
  const extra = [
    "/usr/local/share", "/usr/share",
    path.join(HOME, ".local/share/flatpak/exports/share"), "/var/lib/flatpak/exports/share",
    "/var/lib/snapd/desktop",
  ];
  // AppImage builds of OpenDeck prepend their own share dir: never list its apps.
  const skip = (d) => /\/tmp\/\.mount_|\/squashfs-root\//.test(d) || (process.env.APPDIR && d.startsWith(process.env.APPDIR));
  return [...new Set([home, ...sys, ...extra])].filter((d) => !skip(d));
}

// ---------- .desktop parsing ----------
function parseDesktop(text) {
  const out = {};
  let inMain = false;
  for (const raw of text.split("\n")) {
    const line = raw.trim();
    if (line.startsWith("[")) { inMain = line === "[Desktop Entry]"; continue; }
    if (!inMain || !line || line.startsWith("#")) continue;
    const i = line.indexOf("=");
    if (i < 0) continue;
    const key = line.slice(0, i).trim();
    if (!(key in out)) out[key] = line.slice(i + 1).trim();
  }
  return out;
}

function onPath(bin) {
  if (bin.includes("/")) return exists(bin);
  const dirs = [...(process.env.PATH || "").split(":"), "/usr/local/bin", "/usr/bin", "/bin", path.join(HOME, ".local/bin")];
  return dirs.some((d) => d && exists(path.join(d, bin)));
}

const langs = (() => {
  const l = (process.env.LC_ALL || process.env.LC_MESSAGES || process.env.LANG || "").split(".")[0];
  return l ? [l, l.split("_")[0]] : [];
})();
const localized = (e, key) => { for (const l of langs) if (e[`${key}[${l}]`]) return e[`${key}[${l}]`]; return e[key]; };

function scanApps() {
  const apps = new Map(); // id -> app (first data dir wins, like the spec says)
  for (const d of dataDirs()) {
    const root = path.join(d, "applications");
    const walk = (dir, prefix) => {
      let ents;
      try { ents = fs.readdirSync(dir, { withFileTypes: true }); } catch { return; }
      for (const ent of ents) {
        const p = path.join(dir, ent.name);
        if (ent.isDirectory()) { walk(p, prefix + ent.name + "-"); continue; }
        if (!ent.name.endsWith(".desktop")) continue;
        const id = prefix + ent.name.slice(0, -8);
        if (apps.has(id)) continue;
        const text = readText(p);
        if (!text) continue;
        const e = parseDesktop(text);
        // Hidden entries are "deleted": they also mask the same ID further down.
        if (e.Hidden === "true") { apps.set(id, null); continue; }
        if (e.Type !== "Application" || e.NoDisplay === "true" || !e.Name) { apps.set(id, null); continue; }
        if (e.TryExec && !onPath(e.TryExec)) { apps.set(id, null); continue; }
        const steam = ((e.Exec || "") + " " + (e.URL || "")).match(/steam:\/\/rungameid\/(\d+)/);
        apps.set(id, {
          id, file: p, name: localized(e, "Name"), icon: e.Icon || "", exec: e.Exec || "",
          // searched too: the untranslated name, generic name and keywords
          keywords: [e.Name, localized(e, "GenericName"), e.GenericName, localized(e, "Keywords"), e.Keywords].filter(Boolean).join(" ").toLowerCase(),
          terminal: e.Terminal === "true", workdir: e.Path || "", categories: e.Categories || "",
          steamId: steam ? steam[1] : null, wmClass: e.StartupWMClass || "",
        });
      }
    };
    walk(root, "");
  }
  return [...apps.values()].filter(Boolean).sort((a, b) => a.name.localeCompare(b.name));
}

// ---------- icon theme lookup ----------
function iconTheme() {
  const kde = readText(path.join(HOME, ".config/kdeglobals"));
  const m = kde && kde.match(/\[Icons\][^[]*?^Theme=(.+)$/m);
  if (m) return m[1].trim();
  for (const v of ["gtk-4.0", "gtk-3.0"]) {
    const g = readText(path.join(HOME, ".config", v, "settings.ini"));
    const n = g && g.match(/^gtk-icon-theme-name\s*=\s*(.+)$/m);
    if (n) return n[1].trim().replace(/^"|"$/g, "");
  }
  try {
    const r = spawnSync("gsettings", ["get", "org.gnome.desktop.interface", "icon-theme"], { encoding: "utf8", timeout: 1500 });
    const n = (r.stdout || "").trim().replace(/^'|'$/g, "");
    if (n) return n;
  } catch { /* no gsettings */ }
  return /KDE/i.test(process.env.XDG_CURRENT_DESKTOP || "") || kde ? "breeze" : "hicolor";
}

function iconBases() {
  return [path.join(HOME, ".icons"), ...dataDirs().map((d) => path.join(d, "icons"))];
}

function themeChain(name) {
  const out = [];
  const visit = (n) => {
    if (out.includes(n)) return;
    out.push(n);
    for (const b of iconBases()) {
      const t = readText(path.join(b, n, "index.theme"));
      const m = t && t.match(/^Inherits\s*=\s*(.+)$/m);
      if (m) { for (const p of m[1].split(",")) visit(p.trim()); break; }
    }
  };
  visit(name);
  if (!out.includes("hicolor")) out.push("hicolor");
  return out;
}

let iconIndex = null; // name -> [{ file, size, svg, rank }]
function buildIconIndex() {
  const chain = themeChain(iconTheme());
  const idx = new Map();
  const add = (name, entry) => { if (!idx.has(name)) idx.set(name, []); idx.get(name).push(entry); };
  chain.forEach((theme, rank) => {
    for (const b of iconBases()) {
      const walk = (dir, depth) => {
        let ents;
        try { ents = fs.readdirSync(dir, { withFileTypes: true }); } catch { return; }
        for (const ent of ents) {
          const p = path.join(dir, ent.name);
          let isDir = ent.isDirectory();
          if (ent.isSymbolicLink()) { try { isDir = fs.statSync(p).isDirectory(); } catch { continue; } }
          if (isDir) { if (depth < 4 && !/symbolic|cursors/.test(ent.name)) walk(p, depth + 1); continue; }
          const m = ent.name.match(/^(.+)\.(svgz?|png)$/i);
          if (!m || /-symbolic$/.test(m[1])) continue;
          const sm = p.match(/\/(\d+)x\d+(?:@(\d+))?\//) || p.match(/\/(\d+)(?:@(\d+))?\//);
          const svg = /^svg/i.test(m[2]);
          add(m[1], { file: p, size: svg ? 4096 : sm ? Number(sm[1]) * (Number(sm[2]) || 1) : 0, svg, svgz: /svgz/i.test(m[2]), rank });
        }
      };
      walk(path.join(b, theme), 0);
    }
  });
  // pixmaps: last resort, flat
  try {
    for (const f of fs.readdirSync("/usr/share/pixmaps")) {
      const m = f.match(/^(.+)\.(svg|png|xpm)$/i);
      if (m && !/xpm/i.test(m[2])) add(m[1], { file: path.join("/usr/share/pixmaps", f), size: 0, svg: /svg/i.test(m[2]), rank: 99 });
    }
  } catch { /* no pixmaps */ }
  iconIndex = { idx, chain, builtAt: Date.now() };
  return iconIndex;
}

function pngSize(file) {
  try {
    const fd = fs.openSync(file, "r");
    const b = Buffer.alloc(24);
    fs.readSync(fd, b, 0, 24, 0);
    fs.closeSync(fd);
    return b.toString("ascii", 12, 16) === "IHDR" ? b.readUInt32BE(16) : 0;
  } catch { return 0; }
}

function candidates(icon) {
  if (!iconIndex) buildIconIndex();
  if (!icon) return [];
  if (icon.startsWith("/")) {
    // A path that no longer exists (e.g. another distro's theme): try its name instead.
    if (!exists(icon)) return icon.includes(".") ? candidates(path.basename(icon).replace(/\.(png|svgz?|xpm)$/i, "")) : [];
    const svg = /\.svgz?$/i.test(icon);
    return [{ file: icon, size: svg ? 4096 : pngSize(icon), svg, svgz: /\.svgz$/i.test(icon), rank: 0 }];
  }
  const list = iconIndex.idx.get(icon) || iconIndex.idx.get(icon.replace(/\.(png|svgz?|xpm)$/i, "")) || [];
  for (const c of list) if (!c.svg && !c.size) c.size = pngSize(c.file);
  return list;
}

// Best icon for the key: in theme order, the first SVG or >=128 px PNG; if no theme has
// one, the overall largest. Never a 32/48 px file when something bigger exists.
function bestIcon(icon) {
  const list = candidates(icon).filter((c) => c.svg || /\.png$/i.test(c.file));
  if (!list.length) return null;
  const good = list.filter((c) => c.svg || c.size >= 128).sort((a, b) => a.rank - b.rank || b.svg - a.svg || b.size - a.size);
  if (good.length) return good[0];
  return [...list].sort((a, b) => b.size - a.size || a.rank - b.rank)[0];
}

// Small icon for the settings-panel grid (40 px): SVG if light, else a PNG >= 48 px.
function thumbIcon(icon) {
  const list = candidates(icon).filter((c) => c.svg || /\.png$/i.test(c.file));
  const svg = list.filter((c) => c.svg && !c.svgz).sort((a, b) => a.rank - b.rank)[0];
  if (svg) { try { if (fs.statSync(svg.file).size < 120000) return svg; } catch {} }
  const png = list.filter((c) => !c.svg).sort((a, b) => (a.size >= 48) === (b.size >= 48) ? (a.size >= 48 ? a.size - b.size : b.size - a.size) : (a.size >= 48 ? -1 : 1))[0];
  return png || bestIcon(icon);
}

// ---------- icon data ----------
// SVGs drawn in currentColor (monochrome app icons) would render black on the dark key:
// paint them in the key's text colour.
const LIGHT = "#e8eaed";
function iconDataUri(c) {
  if (!c) return null;
  try {
    if (c.svg) {
      let buf = fs.readFileSync(c.file);
      if (c.svgz) buf = zlib.gunzipSync(buf);
      let s = buf.toString("utf8");
      let mono = false;
      if (/currentColor/.test(s)) { s = s.replace(/currentColor/g, LIGHT); mono = true; }
      return { uri: "data:image/svg+xml;base64," + Buffer.from(s).toString("base64"), mono, svgText: s };
    }
    return { uri: "data:image/png;base64," + fs.readFileSync(c.file).toString("base64"), mono: false };
  } catch { return null; }
}

// ---------- accent colour ----------
// Minimal PNG decoder (8/16-bit, grey/RGB/palette, with alpha; not interlaced), enough
// to sample an icon's colours without any dependency.
function decodePng(buf) {
  if (buf.readUInt32BE(0) !== 0x89504e47) return null;
  let off = 8, w = 0, h = 0, depth = 0, type = 0, interlace = 0, plte = null, trns = null;
  const idat = [];
  while (off < buf.length) {
    const len = buf.readUInt32BE(off), kind = buf.toString("ascii", off + 4, off + 8), data = buf.subarray(off + 8, off + 8 + len);
    if (kind === "IHDR") { w = data.readUInt32BE(0); h = data.readUInt32BE(4); depth = data[8]; type = data[9]; interlace = data[12]; }
    else if (kind === "PLTE") plte = data;
    else if (kind === "tRNS") trns = data;
    else if (kind === "IDAT") idat.push(data);
    else if (kind === "IEND") break;
    off += 12 + len;
  }
  if (interlace || ![8, 16].includes(depth) || ![0, 2, 3, 4, 6].includes(type)) return null;
  const ch = { 0: 1, 2: 3, 3: 1, 4: 2, 6: 4 }[type], bpp = ch * (depth / 8), stride = w * bpp;
  const raw = zlib.inflateSync(Buffer.concat(idat));
  const out = Buffer.alloc(h * stride);
  for (let y = 0; y < h; y++) {
    const f = raw[y * (stride + 1)], line = raw.subarray(y * (stride + 1) + 1, (y + 1) * (stride + 1));
    for (let x = 0; x < stride; x++) {
      const a = x >= bpp ? out[y * stride + x - bpp] : 0, b = y ? out[(y - 1) * stride + x] : 0, c = x >= bpp && y ? out[(y - 1) * stride + x - bpp] : 0;
      let v = line[x];
      if (f === 1) v += a; else if (f === 2) v += b; else if (f === 3) v += (a + b) >> 1;
      else if (f === 4) { const p = a + b - c, pa = Math.abs(p - a), pb = Math.abs(p - b), pc = Math.abs(p - c); v += pa <= pb && pa <= pc ? a : pb <= pc ? b : c; }
      out[y * stride + x] = v & 255;
    }
  }
  const px = (x, y) => {
    const i = y * stride + x * bpp, s = depth / 8; // 16-bit: take the high byte
    if (type === 3) { const k = out[i]; return [plte[k * 3], plte[k * 3 + 1], plte[k * 3 + 2], trns && k < trns.length ? trns[k] : 255]; }
    if (type === 0) return [out[i], out[i], out[i], 255];
    if (type === 4) return [out[i], out[i], out[i], out[i + s]];
    return [out[i], out[i + s], out[i + 2 * s], type === 6 ? out[i + 3 * s] : 255];
  };
  return { w, h, px };
}

const DEFAULT_ACCENT = "#4cc2ff";
function pickAccent(samples) {
  // weight saturated, visible colours; bucket and take the heaviest bucket's average
  const buckets = new Map();
  for (const [r, g, b, a = 255, wgt = 1] of samples) {
    if (a < 150) continue;
    const mx = Math.max(r, g, b), mn = Math.min(r, g, b), sat = mx ? (mx - mn) / mx : 0;
    if (sat < 0.35 || mx < 70) continue;
    const key = [r, g, b].map((v) => v >> 5).join(",");
    const e = buckets.get(key) || { n: 0, r: 0, g: 0, b: 0 };
    const k = sat * wgt;
    e.n += k; e.r += r * k; e.g += g * k; e.b += b * k;
    buckets.set(key, e);
  }
  const best = [...buckets.values()].sort((a, b) => b.n - a.n)[0];
  if (!best) return null;
  const c = [best.r / best.n, best.g / best.n, best.b / best.n];
  const mx = Math.max(...c), lift = mx < 170 ? 170 / mx : 1; // dark accents would vanish on the dark key
  return "#" + c.map((v) => Math.min(255, Math.round(v * lift)).toString(16).padStart(2, "0")).join("");
}

function accentFromPng(file) {
  try {
    const img = decodePng(fs.readFileSync(file));
    if (!img) return null;
    const step = Math.max(1, Math.floor(Math.min(img.w, img.h) / 32)), s = [];
    for (let y = 0; y < img.h; y += step) for (let x = 0; x < img.w; x += step) s.push(img.px(x, y));
    return pickAccent(s);
  } catch { return null; }
}

function accentFromSvg(text) {
  const s = [];
  const hex = (h) => (h.length === 3 ? h.split("").map((c) => parseInt(c + c, 16)) : [0, 2, 4].map((i) => parseInt(h.slice(i, i + 2), 16)));
  for (const m of text.matchAll(/#([0-9a-fA-F]{6}|[0-9a-fA-F]{3})\b/g)) s.push([...hex(m[1]), 255, 1]);
  for (const m of text.matchAll(/rgba?\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)/g)) s.push([+m[1], +m[2], +m[3], 255, 1]);
  return pickAccent(s);
}

// ---------- Steam library art ----------
function steamRoots() {
  return [path.join(HOME, ".local/share/Steam"), path.join(HOME, ".steam/steam"), path.join(HOME, ".var/app/com.valvesoftware.Steam/.local/share/Steam")]
    .map((r) => path.join(r, "appcache/librarycache")).filter(exists);
}

// Newer Steam keeps art in librarycache/<appid>/[<hash>/]<name>; older builds use flat
// librarycache/<appid>_<name>. Returns { hero, logo, cover, header } file paths.
function steamArt(appid) {
  const want = { hero: ["library_hero.jpg"], logo: ["logo.png"], cover: ["library_600x900.jpg", "library_capsule.jpg"], header: ["library_header.jpg", "header.jpg"] };
  const found = {};
  for (const root of steamRoots()) {
    const files = [];
    const walk = (d, depth) => {
      let ents;
      try { ents = fs.readdirSync(d, { withFileTypes: true }); } catch { return; }
      for (const e of ents) { const p = path.join(d, e.name); if (e.isDirectory()) { if (depth < 2) walk(p, depth + 1); } else files.push(p); }
    };
    walk(path.join(root, String(appid)), 0);
    for (const [k, names] of Object.entries(want)) {
      if (found[k]) continue;
      for (const n of names) {
        const f = files.find((p) => p.endsWith("/" + n)) || [path.join(root, `${appid}_${n}`)].find(exists);
        if (f) { found[k] = f; break; }
      }
    }
    if (Object.keys(found).length) break;
  }
  return found;
}

const fileUri = (file) => {
  try {
    const mime = /\.png$/i.test(file) ? "image/png" : "image/jpeg";
    return `data:${mime};base64,${fs.readFileSync(file).toString("base64")}`;
  } catch { return null; }
};

// ---------- public API ----------
let appsCache = null;
function listApps(force = false) {
  if (force || !appsCache || Date.now() - appsCache.at > 30000) {
    if (force || !iconIndex || Date.now() - iconIndex.builtAt > 30000) buildIconIndex();
    appsCache = { at: Date.now(), apps: scanApps() };
  }
  return appsCache.apps;
}
const findApp = (id) => listApps().find((a) => a.id === id) || null;

// Everything the key renderer needs for one app (cached per app id).
const visualCache = new Map();
function appVisual(app) {
  const key = app.id + "|" + (iconIndex ? iconIndex.builtAt : 0);
  if (visualCache.has(key)) return visualCache.get(key);
  const best = bestIcon(app.icon);
  const icon = iconDataUri(best);
  let accent = null;
  if (best && !best.svg) accent = accentFromPng(best.file);
  if (icon && icon.svgText) accent = icon.mono ? "#9aa0a6" : accentFromSvg(icon.svgText);
  const v = { icon: icon && icon.uri, mono: !!(icon && icon.mono), iconInfo: best ? (best.svg ? "SVG" : `${best.size} px PNG`) : "no icon", accent: accent || DEFAULT_ACCENT };
  if (app.steamId) {
    const art = steamArt(app.steamId);
    v.art = art;
    // game accent: its logo, else the (small) game icon
    if (!accent || accent === DEFAULT_ACCENT) v.accent = (art.logo && accentFromPng(art.logo)) || v.accent;
  }
  visualCache.set(key, v);
  return v;
}

// Light list for the settings panel: name, kind and a small icon each.
function appsForPicker() {
  return listApps().map((a) => {
    const v = appVisual(a);
    let thumb = null;
    // Games: the cover, shrunk to 96 px (the originals are 50-90 KB each).
    if (a.steamId && v.art && v.art.cover) { const u = fileUri(v.art.cover); thumb = (u && raster.thumbUri(u, 96)) || null; }
    if (!thumb) {
      const t = iconDataUri(thumbIcon(a.icon));
      thumb = t && t.uri;
      // big files (detailed SVGs, 256 px PNGs) are shrunk too
      if (thumb && thumb.length > 24000) thumb = raster.thumbUri(thumb, 96) || thumb;
    }
    return { id: a.id, name: a.name, keywords: a.keywords, game: !!a.steamId, thumb, art: a.steamId ? Object.keys(v.art || {}) : [] };
  });
}

module.exports = {
  listApps, findApp, appVisual, appsForPicker, fileUri, steamArt,
  _test: { parseDesktop, decodePng, accentFromPng, accentFromSvg, bestIcon, iconTheme, themeChain, buildIconIndex },
};
