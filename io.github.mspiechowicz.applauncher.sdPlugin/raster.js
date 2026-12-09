// Optional rasteriser with a disk cache. Used to shrink large inputs (Steam art, big
// icons) to key or thumbnail size once, so animation frames and the settings-panel
// list stay small. Uses rsvg-convert (librsvg) when present; without it callers fall
// back to embedding the originals.

const fs = require("node:fs");
const path = require("node:path");
const os = require("node:os");
const crypto = require("node:crypto");
const { spawnSync } = require("node:child_process");

const CACHE = path.join(process.env.XDG_CACHE_HOME || path.join(os.homedir(), ".cache"), "opendeck-applauncher");
let bin;
function rsvg() {
  if (bin !== undefined) return bin;
  bin = ["/usr/bin/rsvg-convert", "/usr/local/bin/rsvg-convert"].find((p) => fs.existsSync(p)) || null;
  return bin;
}
const available = () => !!rsvg();

// Render an SVG string to a PNG of size x size; cached by content. Returns a data URI
// or null when no rasteriser is available or it fails.
function svgToPngUri(svg, size) {
  if (!rsvg()) return null;
  const key = crypto.createHash("sha1").update(size + "|" + svg).digest("hex");
  const file = path.join(CACHE, key + ".png");
  try {
    if (!fs.existsSync(file)) {
      fs.mkdirSync(CACHE, { recursive: true });
      const r = spawnSync(rsvg(), ["-w", String(size), "-h", String(size), "-o", file + ".tmp"], { input: svg, timeout: 10000 });
      if (r.status !== 0) return null;
      fs.renameSync(file + ".tmp", file);
    }
    return "data:image/png;base64," + fs.readFileSync(file).toString("base64");
  } catch { return null; }
}

// Downscale an image (data URI) into a square thumbnail, contained (whole image visible).
function thumbUri(uri, size) {
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${size}" height="${size}" viewBox="0 0 ${size} ${size}"><image href="${uri}" x="0" y="0" width="${size}" height="${size}" preserveAspectRatio="xMidYMid meet"/></svg>`;
  return svgToPngUri(svg, size);
}

module.exports = { available, svgToPngUri, thumbUri, CACHE };
