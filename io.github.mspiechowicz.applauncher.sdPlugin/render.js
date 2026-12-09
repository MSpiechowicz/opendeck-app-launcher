// App Launcher key renderer: pure functions from a key model to a 144x144 SVG frame.
//   app  - the app's sharp icon on the family tile, border in the icon's own colour,
//          optional name below ("A · Clean icon")
//   game - Steam games: library art full-bleed (banner + logo, or the cover) ("C")
// Pressing a key plays the launch feedback: the content squishes and a white spark
// runs round the border twice (the CountdownTimer "border" runner).
// Images are embedded as data URIs; OpenDeck renders them with resvg.
//
// model = { kind: "empty"|"app"|"game"|"missing", name, showName, icon, accent, art }
//   art (games) = { image } one pre-composed square image, or { hero, logo, cover, mode }
// anim  = { k: 0..1 launch progress (1 = idle), failed: bool }

const BG = "#0d1117", TEXT = "#e8eaed", MUTED = "#9aa0a6", RED = "#ff5252";
const f1 = (n) => Math.round(n * 10) / 10;
const clamp = (v, a, b) => Math.max(a, Math.min(b, v));
const esc = (s) => String(s).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
function mix(hex, k, bg = BG) {
  const p = (h) => [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16));
  const a = p(hex), b = p(bg);
  return "#" + a.map((v, i) => Math.round(v * k + b[i] * (1 - k)).toString(16).padStart(2, "0")).join("");
}
const TILE = `x="9" y="9" width="126" height="126" rx="14"`;
const svgOpen = (defs = "") => `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 144 144"><defs>${defs}</defs><rect width="144" height="144" rx="10" fill="${BG}"/>`;
const img = (href, x, y, w, h, par = "xMidYMid meet") => `<image href="${href}" x="${x}" y="${y}" width="${w}" height="${h}" preserveAspectRatio="${par}"/>`;

// Label shrinks to fit (down to 9 px), then gets an ellipsis.
function fitLabel(text, maxW, maxSize) {
  let txt = text, size = Math.min(maxSize, Math.floor(maxW / (txt.length * 0.6)));
  while (size < 9 && txt.length > 1) { txt = txt.slice(0, -1); size = Math.min(maxSize, Math.floor(maxW / ((txt.length + 1) * 0.6))); }
  return { txt: txt === text ? txt : txt.trimEnd() + "…", size: Math.max(9, size) };
}
function label(name, y, color = MUTED) {
  const { txt, size } = fitLabel(name, 112, 13);
  return `<text x="72" y="${y}" text-anchor="middle" font-family="sans-serif" font-weight="700" font-size="${size}" fill="${color}">${esc(txt)}</text>`;
}

// ---- family pieces ----
const RR = { x: 9, y: 9, w: 126, h: 126, r: 14 };
const PERIM = 2 * (RR.w + RR.h - 4 * RR.r) + 2 * Math.PI * RR.r;
function rrPath() { const { x, y, w, h, r } = RR; return `M${x + w / 2},${y} L${x + w - r},${y} A${r},${r} 0 0 1 ${x + w},${y + r} L${x + w},${y + h - r} A${r},${r} 0 0 1 ${x + w - r},${y + h} L${x + r},${y + h} A${r},${r} 0 0 1 ${x},${y + h - r} L${x},${y + r} A${r},${r} 0 0 1 ${x + r},${y} Z`; }
// A spark laps the border twice over the launch, fading in and out.
function runner(c, k) {
  const head = (k * 2 * PERIM) % PERIM, seg = 46;
  const fade = Math.min(1, k * 6, (1 - k) * 5);
  const dash = `stroke-dasharray="${seg} ${f1(PERIM - seg)}" stroke-dashoffset="${f1(seg - head)}"`; // period = PERIM, so it wraps
  return `<path d="${rrPath()}" fill="none" stroke="${c}" stroke-opacity="${f1(0.3 * fade)}" stroke-width="10" stroke-linecap="round" ${dash}/>` +
    `<path d="${rrPath()}" fill="none" stroke="#ffffff" stroke-opacity="${f1(fade)}" stroke-width="3.5" stroke-linecap="round" ${dash}/>`;
}
// Press "squish": down to 90 % in 0.1 s, then springs back by ~0.4 s (of a 1.5 s launch).
const LAUNCH_MS = 1500;
function squish(k) {
  const t = (k * LAUNCH_MS) / 1000;
  if (t < 0.08) return 1 - (t / 0.08) * 0.1;
  if (t < 0.4) return 0.9 + 0.1 * (1 - Math.cos(((t - 0.08) / 0.32) * Math.PI)) / 2;
  return 1;
}
const scaled = (s, inner) => (s >= 0.999 ? inner : `<g transform="translate(72 72) scale(${f1(s * 1000) / 1000}) translate(-72 -72)">${inner}</g>`);

function glyph(name, big) {
  const ch = esc((name || "?").trim()[0] || "?").toUpperCase();
  const cy = big ? 72 : 59, r = big ? 40 : 34;
  return `<circle cx="72" cy="${cy}" r="${r}" fill="#2a2e36"/><text x="72" y="${cy + r * 0.36}" text-anchor="middle" font-family="sans-serif" font-weight="800" font-size="${r}" fill="${TEXT}">${ch}</text>`;
}

// ---- A · app ----
function renderApp(m, a) {
  const c = m.accent || "#4cc2ff";
  const big = !m.showName;
  const launching = a.k < 1;
  const icon = m.icon ? (big ? img(m.icon, 22, 22, 100, 100) : img(m.icon, 30, 17, 84, 84)) : glyph(m.name, big);
  return svgOpen() +
    `<rect ${TILE} fill="${c}" fill-opacity="0.07" stroke="${mix(c, 0.45)}" stroke-width="2"/>` +
    scaled(launching ? squish(a.k) : 1, icon) +
    (big ? "" : label(m.name, 124)) +
    (launching ? runner(c, a.k) : "") +
    failFlash(a) + `</svg>`;
}

// ---- C · game ----
// The art layer (static): banner + logo, or the cover over a blurred copy of itself.
function gameArt(art, name, showName) {
  if (art.image) return img(art.image, 9, 9, 126, 126, "xMidYMid slice");
  const fade = `<rect ${TILE} fill="url(#fd)"/>`;
  if (art.mode === "cover" && art.cover) {
    return `<image href="${art.cover}" x="-20" y="-20" width="184" height="184" preserveAspectRatio="xMidYMid slice" opacity="0.55" filter="url(#bl)"/>` +
      img(art.cover, 30, 9, 84, 126);
  }
  const bg = art.hero || art.cover;
  return (bg ? img(bg, 9, 9, 126, 126, "xMidYMid slice") : `<rect ${TILE} fill="#1b1d22"/>`) + fade +
    (art.logo ? img(art.logo, 16, 78, 112, 48, "xMidYMax meet") : showName !== false ? label(name, 124, TEXT) : "");
}
const GAME_DEFS = `<clipPath id="cv"><rect ${TILE}/></clipPath>` +
  `<linearGradient id="fd" x1="0" y1="0" x2="0" y2="1"><stop offset="0.35" stop-color="#000" stop-opacity="0"/><stop offset="1" stop-color="#000" stop-opacity="0.85"/></linearGradient>` +
  `<filter id="bl" x="-10%" y="-10%" width="120%" height="120%"><feGaussianBlur stdDeviation="8"/></filter>`;

function renderGame(m, a) {
  const c = m.accent || "#4cc2ff";
  const launching = a.k < 1;
  const art = `<g clip-path="url(#cv)">${gameArt(m.art, m.name, m.showName)}` +
    (launching ? `<rect ${TILE} fill="#000" fill-opacity="${f1(0.25 * Math.sin(a.k * Math.PI))}"/>` : "") + `</g>`;
  return svgOpen(GAME_DEFS) + scaled(launching ? squish(a.k) : 1, art) +
    `<rect ${TILE} fill="none" stroke="${mix(c, 0.6)}" stroke-width="2"/>` +
    (launching ? runner(c, a.k) : "") + failFlash(a) + `</svg>`;
}

// ---- empty / missing ----
function renderEmpty() {
  return svgOpen() +
    `<rect ${TILE} fill="#ffffff" fill-opacity="0.03" stroke="${MUTED}" stroke-opacity="0.5" stroke-width="2" stroke-dasharray="7 6"/>` +
    `<path d="M72,44 L72,80 M54,62 L90,62" stroke="${MUTED}" stroke-width="6" stroke-linecap="round"/>` +
    `<text x="72" y="112" text-anchor="middle" font-family="sans-serif" font-weight="700" font-size="13" fill="${MUTED}">Choose app</text></svg>`;
}
function renderMissing(m, a) {
  return svgOpen() +
    `<rect ${TILE} fill="#ffffff" fill-opacity="0.03" stroke="${mix(MUTED, 0.5)}" stroke-width="2"/>` +
    `<g opacity="0.45">${m.icon ? img(m.icon, 30, 17, 84, 84) : glyph(m.name, false)}</g>` +
    label("Not installed", 124, MUTED) + failFlash(a) + `</svg>`;
}
// Red border flash when a launch could not start (or the app is gone).
function failFlash(a) {
  if (!a.failed || a.k >= 1) return "";
  const o = Math.max(0, 1 - a.k * 1.6);
  return `<rect ${TILE} fill="${RED}" fill-opacity="${f1(o * 0.18)}" stroke="${RED}" stroke-opacity="${f1(o)}" stroke-width="4"/>`;
}

function renderKey(m, a = { k: 1 }) {
  if (!m || m.kind === "empty") return renderEmpty();
  if (m.kind === "missing") return renderMissing(m, a);
  if (m.kind === "game") return renderGame(m, a);
  return renderApp(m, a);
}

const api = { renderKey, gameArt, GAME_DEFS, LAUNCH_MS, TILE };
if (typeof module !== "undefined" && module.exports) module.exports = api;
else globalThis.LauncherRender = api;
