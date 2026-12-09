//! App Launcher key renderer: pure functions from a key model to a 144x144 SVG frame.
//!   app   the app's sharp icon on the family tile, border in the icon's own colour,
//!         optional name below
//!   game  Steam games: library art full-bleed (banner + logo, or the cover)
//! Pressing a key plays the launch feedback: the content squishes and a white spark
//! runs round the border twice. Images are embedded as data URIs; OpenDeck renders
//! them with resvg.

use std::f64::consts::PI;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
	Empty,
	App,
	Game,
	Missing,
}

/// Steam art layers (data URIs), or one pre-composed square `image`.
#[derive(Clone, Debug, Default)]
pub struct Art {
	pub image: Option<String>,
	pub hero: Option<String>,
	pub logo: Option<String>,
	pub cover: Option<String>,
	pub cover_mode: bool,
}

#[derive(Clone, Debug)]
pub struct Model {
	pub kind: Kind,
	pub name: String,
	pub show_name: bool,
	pub icon: Option<String>,
	pub accent: Option<String>,
	pub art: Art,
}

impl Model {
	pub fn empty() -> Model {
		Model {
			kind: Kind::Empty,
			name: String::new(),
			show_name: true,
			icon: None,
			accent: None,
			art: Art::default(),
		}
	}
}

/// Launch progress k (0..1, 1 = idle) and whether the launch failed.
#[derive(Clone, Copy, Debug)]
pub struct Anim {
	pub k: f64,
	pub failed: bool,
}

pub const IDLE: Anim = Anim { k: 1.0, failed: false };
pub const LAUNCH_MS: f64 = 1500.0;

const BG: &str = "#0d1117";
const TEXT: &str = "#e8eaed";
const MUTED: &str = "#9aa0a6";
const RED: &str = "#ff5252";
pub const TILE: &str = r#"x="9" y="9" width="126" height="126" rx="14""#;

/// Rounds half up (towards +inf), like JavaScript's Math.round.
pub fn js_round(x: f64) -> f64 {
	let f = x.floor();
	if x - f >= 0.5 { f + 1.0 } else { f }
}

/// Formats a number the way JavaScript prints it (shortest form, no "-0").
fn num(n: f64) -> String {
	if n == 0.0 { "0".into() } else { format!("{n}") }
}

fn r1(n: f64) -> f64 {
	js_round(n * 10.0) / 10.0
}

fn f1(n: f64) -> String {
	num(r1(n))
}

pub fn esc(s: &str) -> String {
	s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn mix(hex: &str, k: f64) -> String {
	let p = |h: &str, i: usize| h.get(i..i + 2).and_then(|x| u8::from_str_radix(x, 16).ok()).unwrap_or(0) as f64;
	let c = |i: usize| js_round(p(hex, i) * k + p(BG, i) * (1.0 - k)) as u8;
	format!("#{:02x}{:02x}{:02x}", c(1), c(3), c(5))
}

fn svg_open(defs: &str) -> String {
	format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 144 144"><defs>{defs}</defs><rect width="144" height="144" rx="10" fill="{BG}"/>"#)
}

fn img(href: &str, x: i32, y: i32, w: i32, h: i32, par: &str) -> String {
	format!(r#"<image href="{href}" x="{x}" y="{y}" width="{w}" height="{h}" preserveAspectRatio="{par}"/>"#)
}

const MEET: &str = "xMidYMid meet";
const SLICE: &str = "xMidYMid slice";

/// Label shrinks to fit (down to 9 px), then gets an ellipsis.
fn fit_label(text: &str, max_w: f64, max_size: f64) -> (String, f64) {
	let chars: Vec<char> = text.chars().collect();
	let mut n = chars.len();
	let mut size = max_size.min((max_w / (n as f64 * 0.6)).floor());
	while size < 9.0 && n > 1 {
		n -= 1;
		size = max_size.min((max_w / ((n + 1) as f64 * 0.6)).floor());
	}
	let txt: String = chars[..n].iter().collect();
	let txt = if n == chars.len() { txt } else { txt.trim_end().to_string() + "…" };
	(txt, size.max(9.0))
}

fn label(name: &str, y: i32, color: &str) -> String {
	let (txt, size) = fit_label(name, 112.0, 13.0);
	format!(
		r#"<text x="72" y="{y}" text-anchor="middle" font-family="sans-serif" font-weight="700" font-size="{}" fill="{color}">{}</text>"#,
		num(size),
		esc(&txt)
	)
}

// ---- family pieces ----
const RR: (f64, f64, f64, f64, f64) = (9.0, 9.0, 126.0, 126.0, 14.0);

fn perim() -> f64 {
	let (_, _, w, h, r) = RR;
	2.0 * (w + h - 4.0 * r) + 2.0 * PI * r
}

fn rr_path() -> String {
	let (x, y, w, h, r) = RR;
	let n = num;
	format!(
		"M{},{} L{},{} A{},{} 0 0 1 {},{} L{},{} A{},{} 0 0 1 {},{} L{},{} A{},{} 0 0 1 {},{} L{},{} A{},{} 0 0 1 {},{} Z",
		n(x + w / 2.0),
		n(y),
		n(x + w - r),
		n(y),
		n(r),
		n(r),
		n(x + w),
		n(y + r),
		n(x + w),
		n(y + h - r),
		n(r),
		n(r),
		n(x + w - r),
		n(y + h),
		n(x + r),
		n(y + h),
		n(r),
		n(r),
		n(x),
		n(y + h - r),
		n(x),
		n(y + r),
		n(r),
		n(r),
		n(x + r),
		n(y)
	)
}

/// A spark laps the border twice over the launch, fading in and out.
fn runner(c: &str, k: f64) -> String {
	let p = perim();
	let head = (k * 2.0 * p) % p;
	let seg = 46.0;
	let fade = 1f64.min(k * 6.0).min((1.0 - k) * 5.0);
	let dash = format!(r#"stroke-dasharray="{} {}" stroke-dashoffset="{}""#, num(seg), f1(p - seg), f1(seg - head)); // period = PERIM, so it wraps
	let path = rr_path();
	format!(
		r##"<path d="{path}" fill="none" stroke="{c}" stroke-opacity="{}" stroke-width="10" stroke-linecap="round" {dash}/><path d="{path}" fill="none" stroke="#ffffff" stroke-opacity="{}" stroke-width="3.5" stroke-linecap="round" {dash}/>"##,
		f1(0.3 * fade),
		f1(fade)
	)
}

/// Press "squish": down to 90 % in 0.08 s, then springs back by 0.4 s (of a 1.5 s launch).
fn squish(k: f64) -> f64 {
	let t = (k * LAUNCH_MS) / 1000.0;
	if t < 0.08 {
		1.0 - (t / 0.08) * 0.1
	} else if t < 0.4 {
		0.9 + 0.1 * (1.0 - (((t - 0.08) / 0.32) * PI).cos()) / 2.0
	} else {
		1.0
	}
}

fn scaled(s: f64, inner: &str) -> String {
	if s >= 0.999 {
		inner.to_string()
	} else {
		format!(r#"<g transform="translate(72 72) scale({}) translate(-72 -72)">{inner}</g>"#, num(r1(s * 1000.0) / 1000.0))
	}
}

fn glyph(name: &str, big: bool) -> String {
	let first = name.trim().chars().next().map(String::from).unwrap_or_else(|| "?".into());
	let ch = esc(&first).to_uppercase();
	let (cy, r) = if big { (72.0, 40.0) } else { (59.0, 34.0) };
	format!(
		r##"<circle cx="72" cy="{}" r="{}" fill="#2a2e36"/><text x="72" y="{}" text-anchor="middle" font-family="sans-serif" font-weight="800" font-size="{}" fill="{TEXT}">{ch}</text>"##,
		num(cy),
		num(r),
		num(cy + r * 0.36),
		num(r)
	)
}

/// Red border flash when a launch could not start (or the app is gone).
fn fail_flash(a: Anim) -> String {
	if !a.failed || a.k >= 1.0 {
		return String::new();
	}
	let o = (1.0 - a.k * 1.6).max(0.0);
	format!(
		r#"<rect {TILE} fill="{RED}" fill-opacity="{}" stroke="{RED}" stroke-opacity="{}" stroke-width="4"/>"#,
		f1(o * 0.18),
		f1(o)
	)
}

// ---- A · app ----
fn render_app(m: &Model, a: Anim) -> String {
	let c = m.accent.as_deref().unwrap_or("#4cc2ff");
	let big = !m.show_name;
	let launching = a.k < 1.0;
	let icon = match &m.icon {
		Some(i) if big => img(i, 22, 22, 100, 100, MEET),
		Some(i) => img(i, 30, 17, 84, 84, MEET),
		None => glyph(&m.name, big),
	};
	let mut s = svg_open("");
	s += &format!(r#"<rect {TILE} fill="{c}" fill-opacity="0.07" stroke="{}" stroke-width="2"/>"#, mix(c, 0.45));
	s += &scaled(if launching { squish(a.k) } else { 1.0 }, &icon);
	if !big {
		s += &label(&m.name, 124, MUTED);
	}
	if launching {
		s += &runner(c, a.k);
	}
	s + &fail_flash(a) + "</svg>"
}

// ---- C · game ----
pub const GAME_DEFS: &str = concat!(
	r#"<clipPath id="cv"><rect x="9" y="9" width="126" height="126" rx="14"/></clipPath>"#,
	r##"<linearGradient id="fd" x1="0" y1="0" x2="0" y2="1"><stop offset="0.35" stop-color="#000" stop-opacity="0"/><stop offset="1" stop-color="#000" stop-opacity="0.85"/></linearGradient>"##,
	r#"<filter id="bl" x="-10%" y="-10%" width="120%" height="120%"><feGaussianBlur stdDeviation="8"/></filter>"#
);

/// The art layer (static): banner + logo, or the cover over a blurred copy of itself.
pub fn game_art(art: &Art, name: &str, show_name: bool) -> String {
	if let Some(image) = &art.image {
		return img(image, 9, 9, 126, 126, SLICE);
	}
	if art.cover_mode
		&& let Some(cover) = &art.cover
	{
		return format!(
			r#"<image href="{cover}" x="-20" y="-20" width="184" height="184" preserveAspectRatio="xMidYMid slice" opacity="0.55" filter="url(#bl)"/>{}"#,
			img(cover, 30, 9, 84, 126, MEET)
		);
	}
	let mut s = match art.hero.as_ref().or(art.cover.as_ref()) {
		Some(bg) => img(bg, 9, 9, 126, 126, SLICE),
		None => format!(r##"<rect {TILE} fill="#1b1d22"/>"##),
	};
	s += &format!(r#"<rect {TILE} fill="url(#fd)"/>"#);
	if let Some(logo) = &art.logo {
		s += &img(logo, 16, 78, 112, 48, "xMidYMax meet");
	} else if show_name {
		s += &label(name, 124, TEXT);
	}
	s
}

fn render_game(m: &Model, a: Anim) -> String {
	let c = m.accent.as_deref().unwrap_or("#4cc2ff");
	let launching = a.k < 1.0;
	let mut art = format!(r#"<g clip-path="url(#cv)">{}"#, game_art(&m.art, &m.name, m.show_name));
	if launching {
		art += &format!(r##"<rect {TILE} fill="#000" fill-opacity="{}"/>"##, f1(0.25 * (a.k * PI).sin()));
	}
	art += "</g>";
	let mut s = svg_open(GAME_DEFS);
	s += &scaled(if launching { squish(a.k) } else { 1.0 }, &art);
	s += &format!(r#"<rect {TILE} fill="none" stroke="{}" stroke-width="2"/>"#, mix(c, 0.6));
	if launching {
		s += &runner(c, a.k);
	}
	s + &fail_flash(a) + "</svg>"
}

// ---- empty / missing ----
fn render_empty() -> String {
	svg_open("")
		+ &format!(
			concat!(
				r##"<rect {tile} fill="#ffffff" fill-opacity="0.03" stroke="{m}" stroke-opacity="0.5" stroke-width="2" stroke-dasharray="7 6"/>"##,
				r#"<path d="M72,44 L72,80 M54,62 L90,62" stroke="{m}" stroke-width="6" stroke-linecap="round"/>"#,
				r#"<text x="72" y="112" text-anchor="middle" font-family="sans-serif" font-weight="700" font-size="13" fill="{m}">Choose app</text></svg>"#
			),
			tile = TILE,
			m = MUTED
		)
}

fn render_missing(m: &Model, a: Anim) -> String {
	let inner = match &m.icon {
		Some(i) => img(i, 30, 17, 84, 84, MEET),
		None => glyph(&m.name, false),
	};
	svg_open("")
		+ &format!(r##"<rect {TILE} fill="#ffffff" fill-opacity="0.03" stroke="{}" stroke-width="2"/>"##, mix(MUTED, 0.5))
		+ &format!(r#"<g opacity="0.45">{inner}</g>"#)
		+ &label("Not installed", 124, MUTED)
		+ &fail_flash(a)
		+ "</svg>"
}

pub fn render_key(m: &Model, a: Anim) -> String {
	match m.kind {
		Kind::Empty => render_empty(),
		Kind::Missing => render_missing(m, a),
		Kind::Game => render_game(m, a),
		Kind::App => render_app(m, a),
	}
}
