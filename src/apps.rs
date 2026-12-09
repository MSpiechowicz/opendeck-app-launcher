//! Installed applications, their sharpest icon and, for Steam games, their library art.
//!
//! - Apps come from .desktop files (freedesktop Desktop Entry spec) in XDG_DATA_HOME,
//!   XDG_DATA_DIRS, Flatpak and Snap export dirs. The desktop file ID is the stable key.
//! - Icons follow the icon theme spec (simplified): the current theme, its Inherits
//!   chain, hicolor, then /usr/share/pixmaps. Unlike many launchers we never settle for a
//!   small raster: SVG first, otherwise the largest PNG.
//! - Steam games (Exec has steam://rungameid/<id>) use the art Steam keeps locally in
//!   appcache/librarycache: banner (hero), logo and cover. Nothing is downloaded.
//! - The accent is the icon's own dominant colour, used for the key border.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use regex::Regex;

use crate::render::js_round;
use crate::{raster, sys};

#[derive(Clone, Debug, Default)]
pub struct App {
	pub id: String,
	pub file: PathBuf,
	pub name: String,
	pub icon: String,
	pub exec: String,
	/// searched too: the untranslated name, generic name and keywords (lower case)
	pub keywords: String,
	pub terminal: bool,
	pub workdir: String,
	pub steam_id: Option<String>,
	pub wm_class: String,
}

fn read_text(p: &Path) -> Option<String> {
	std::fs::read(p).ok().map(|b| String::from_utf8_lossy(&b).into_owned())
}

fn re(s: &str) -> Regex {
	Regex::new(s).unwrap()
}

pub fn data_dirs() -> Vec<String> {
	let home = sys::home();
	let h = |p: &str| home.join(p).to_string_lossy().into_owned();
	let user = sys::env("XDG_DATA_HOME").unwrap_or_else(|| h(".local/share"));
	let system = sys::env("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
	let extra = [
		"/usr/local/share".into(),
		"/usr/share".into(),
		h(".local/share/flatpak/exports/share"),
		"/var/lib/flatpak/exports/share".into(),
		"/var/lib/snapd/desktop".into(),
	];
	let mut out: Vec<String> = Vec::new();
	for d in std::iter::once(user).chain(system.split(':').filter(|s| !s.is_empty()).map(String::from)).chain(extra) {
		// AppImage builds of OpenDeck prepend their own share dir: never list its apps.
		if !out.contains(&d) && !sys::is_appimage_dir(&d) {
			out.push(d);
		}
	}
	out
}

// ---------- .desktop parsing ----------

pub fn parse_desktop(text: &str) -> HashMap<String, String> {
	let mut out = HashMap::new();
	let mut in_main = false;
	for raw in text.split('\n') {
		let line = raw.trim();
		if line.starts_with('[') {
			in_main = line == "[Desktop Entry]";
			continue;
		}
		if !in_main || line.is_empty() || line.starts_with('#') {
			continue;
		}
		let Some(i) = line.find('=') else { continue };
		out.entry(line[..i].trim().to_string()).or_insert_with(|| line[i + 1..].trim().to_string());
	}
	out
}

fn on_path(bin: &str) -> bool {
	if bin.contains('/') {
		return sys::exists(Path::new(bin));
	}
	let path = std::env::var("PATH").unwrap_or_default();
	let home_bin = sys::home().join(".local/bin");
	path.split(':')
		.filter(|d| !d.is_empty())
		.map(PathBuf::from)
		.chain(["/usr/local/bin", "/usr/bin", "/bin"].map(PathBuf::from))
		.chain([home_bin])
		.any(|d| sys::exists(&d.join(bin)))
}

static LANGS: LazyLock<Vec<String>> = LazyLock::new(|| {
	let l = sys::env("LC_ALL").or_else(|| sys::env("LC_MESSAGES")).or_else(|| sys::env("LANG")).unwrap_or_default();
	let l = l.split('.').next().unwrap_or("").to_string();
	if l.is_empty() { vec![] } else { vec![l.clone(), l.split('_').next().unwrap_or("").to_string()] }
});

fn localized<'a>(e: &'a HashMap<String, String>, key: &str) -> Option<&'a String> {
	LANGS.iter().find_map(|l| e.get(&format!("{key}[{l}]")).filter(|v| !v.is_empty())).or_else(|| e.get(key))
}

/// Sort key that puts names in roughly the order localeCompare does: case and accents
/// only break ties.
fn sort_key(s: &str) -> (String, String) {
	let fold = |c: char| match c {
		'à'..='å' | 'À'..='Å' | 'ą' | 'Ą' => 'a',
		'ç' | 'Ç' | 'ć' | 'Ć' | 'č' | 'Č' => 'c',
		'è'..='ë' | 'È'..='Ë' | 'ę' | 'Ę' | 'ě' => 'e',
		'ì'..='ï' | 'Ì'..='Ï' => 'i',
		'ł' | 'Ł' => 'l',
		'ñ' | 'Ñ' | 'ń' | 'Ń' => 'n',
		'ò'..='ö' | 'Ò'..='Ö' | 'ø' => 'o',
		'ś' | 'Ś' | 'š' | 'Š' => 's',
		'ù'..='ü' | 'Ù'..='Ü' => 'u',
		'ź' | 'Ź' | 'ż' | 'Ż' | 'ž' | 'Ž' => 'z',
		c => c,
	};
	// localeCompare ignores punctuation at first level only loosely; keep it simple.
	let primary: String = s.chars().map(fold).flat_map(char::to_lowercase).collect();
	(primary, s.chars().flat_map(char::to_lowercase).collect())
}

fn scan_apps() -> Vec<App> {
	static STEAM: LazyLock<Regex> = LazyLock::new(|| re(r"steam://rungameid/(\d+)"));
	// id -> app; None masks the id (first data dir wins, like the spec says)
	let mut apps: Vec<(String, Option<App>)> = Vec::new();
	let mut seen: HashMap<String, ()> = HashMap::new();
	fn walk(dir: &Path, prefix: &str, apps: &mut Vec<(String, Option<App>)>, seen: &mut HashMap<String, ()>) {
		let Ok(rd) = std::fs::read_dir(dir) else {
			return;
		};
		let mut ents: Vec<_> = rd.flatten().collect();
		ents.sort_by_key(|e| e.file_name());
		for ent in ents {
			let p = ent.path();
			let name = ent.file_name().to_string_lossy().into_owned();
			if p.is_dir() {
				walk(&p, &format!("{prefix}{name}-"), apps, seen);
				continue;
			}
			let Some(stem) = name.strip_suffix(".desktop") else {
				continue;
			};
			let id = format!("{prefix}{stem}");
			if seen.contains_key(&id) {
				continue;
			}
			let Some(text) = read_text(&p).filter(|t| !t.is_empty()) else {
				continue;
			};
			seen.insert(id.clone(), ());
			let e = parse_desktop(&text);
			let get = |k: &str| e.get(k).map(String::as_str).unwrap_or("");
			// Hidden entries are "deleted": they also mask the same ID further down.
			if get("Hidden") == "true" || get("Type") != "Application" || get("NoDisplay") == "true" || get("Name").is_empty() || (!get("TryExec").is_empty() && !on_path(get("TryExec"))) {
				apps.push((id, None));
				continue;
			}
			let steam = STEAM.captures(&format!("{} {}", get("Exec"), get("URL"))).map(|c| c[1].to_string());
			let keywords = [
				Some(get("Name")),
				localized(&e, "GenericName").map(String::as_str),
				Some(get("GenericName")),
				localized(&e, "Keywords").map(String::as_str),
				Some(get("Keywords")),
			]
			.into_iter()
			.flatten()
			.filter(|s| !s.is_empty())
			.collect::<Vec<_>>()
			.join(" ")
			.to_lowercase();
			apps.push((
				id.clone(),
				Some(App {
					id,
					file: p.clone(),
					name: localized(&e, "Name").cloned().unwrap_or_default(),
					icon: get("Icon").into(),
					exec: get("Exec").into(),
					keywords,
					terminal: get("Terminal") == "true",
					workdir: get("Path").into(),
					steam_id: steam,
					wm_class: get("StartupWMClass").into(),
				}),
			));
		}
	}
	for d in data_dirs() {
		walk(&Path::new(&d).join("applications"), "", &mut apps, &mut seen);
	}
	let mut list: Vec<App> = apps.into_iter().filter_map(|(_, a)| a).collect();
	list.sort_by_cached_key(|a| sort_key(&a.name));
	list
}

// ---------- icon theme lookup ----------

pub fn icon_theme() -> String {
	let home = sys::home();
	let kde = read_text(&home.join(".config/kdeglobals"));
	static KDE: LazyLock<Regex> = LazyLock::new(|| re(r"(?m)\[Icons\][^\[]*?^Theme=(.+)$"));
	if let Some(m) = kde.as_deref().and_then(|k| KDE.captures(k)) {
		return m[1].trim().into();
	}
	static GTK: LazyLock<Regex> = LazyLock::new(|| re(r"(?m)^gtk-icon-theme-name\s*=\s*(.+)$"));
	for v in ["gtk-4.0", "gtk-3.0"] {
		if let Some(m) = read_text(&home.join(".config").join(v).join("settings.ini")).as_deref().and_then(|g| GTK.captures(g)) {
			let n = m[1].trim();
			return n.strip_prefix('"').unwrap_or(n).strip_suffix('"').unwrap_or(n.strip_prefix('"').unwrap_or(n)).into();
		}
	}
	let mut cmd = std::process::Command::new("gsettings");
	sys::clean_env(&mut cmd);
	if let Some(out) = run_with_timeout(cmd.args(["get", "org.gnome.desktop.interface", "icon-theme"]), Duration::from_millis(1500)) {
		let n = out.trim();
		let n = n.strip_prefix('\'').unwrap_or(n);
		let n = n.strip_suffix('\'').unwrap_or(n);
		if !n.is_empty() {
			return n.into();
		}
	}
	let is_kde = sys::env("XDG_CURRENT_DESKTOP").is_some_and(|d| d.to_lowercase().contains("kde"));
	if is_kde || kde.is_some() { "breeze".into() } else { "hicolor".into() }
}

fn run_with_timeout(cmd: &mut std::process::Command, limit: Duration) -> Option<String> {
	let mut child = cmd
		.stdin(std::process::Stdio::null())
		.stdout(std::process::Stdio::piped())
		.stderr(std::process::Stdio::null())
		.spawn()
		.ok()?;
	let start = Instant::now();
	loop {
		match child.try_wait() {
			Ok(Some(_)) => {
				let mut s = String::new();
				child.stdout.take()?.read_to_string(&mut s).ok()?;
				return Some(s);
			}
			Ok(None) if start.elapsed() < limit => std::thread::sleep(Duration::from_millis(20)),
			_ => {
				let _ = child.kill();
				let _ = child.wait();
				return None;
			}
		}
	}
}

fn icon_bases() -> Vec<PathBuf> {
	std::iter::once(sys::home().join(".icons"))
		.chain(data_dirs().into_iter().map(|d| Path::new(&d).join("icons")))
		.collect()
}

pub fn theme_chain(name: &str) -> Vec<String> {
	static INHERITS: LazyLock<Regex> = LazyLock::new(|| re(r"(?m)^Inherits\s*=\s*(.+)$"));
	fn visit(n: &str, out: &mut Vec<String>, bases: &[PathBuf]) {
		if out.iter().any(|o| o == n) {
			return;
		}
		out.push(n.into());
		for b in bases {
			if let Some(t) = read_text(&b.join(n).join("index.theme"))
				&& let Some(m) = INHERITS.captures(&t)
			{
				for p in m[1].split(',') {
					visit(p.trim(), out, bases);
				}
				break;
			}
		}
	}
	let mut out = Vec::new();
	visit(name, &mut out, &icon_bases());
	if !out.iter().any(|o| o == "hicolor") {
		out.push("hicolor".into());
	}
	out
}

#[derive(Clone, Debug)]
pub struct IconFile {
	pub file: PathBuf,
	pub size: u32,
	pub svg: bool,
	pub svgz: bool,
	pub rank: usize,
}

struct IconIndex {
	idx: HashMap<String, Vec<IconFile>>,
	built_at: Instant,
	serial: u64,
}

static INDEX: Mutex<Option<Arc<IconIndex>>> = Mutex::new(None);
static INDEX_SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn build_icon_index() -> Arc<IconIndex> {
	static FILE: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(.+)\.(svgz?|png)$"));
	static SIZE1: LazyLock<Regex> = LazyLock::new(|| re(r"/(\d+)x\d+(?:@(\d+))?/"));
	static SIZE2: LazyLock<Regex> = LazyLock::new(|| re(r"/(\d+)(?:@(\d+))?/"));
	let chain = theme_chain(&icon_theme());
	let bases = icon_bases();
	let mut idx: HashMap<String, Vec<IconFile>> = HashMap::new();
	fn walk(dir: &Path, depth: u32, rank: usize, idx: &mut HashMap<String, Vec<IconFile>>) {
		let Ok(rd) = std::fs::read_dir(dir) else {
			return;
		};
		let mut ents: Vec<_> = rd.flatten().collect();
		ents.sort_by_key(|e| e.file_name());
		for ent in ents {
			let p = ent.path();
			let name = ent.file_name().to_string_lossy().into_owned();
			// follows symlinks, like the JS statSync fallback
			if p.is_dir() {
				if depth < 4 && !name.contains("symbolic") && !name.contains("cursors") {
					walk(&p, depth + 1, rank, idx);
				}
				continue;
			}
			let Some(m) = FILE.captures(&name) else {
				continue;
			};
			if m[1].ends_with("-symbolic") {
				continue;
			}
			let ext = m[2].to_lowercase();
			let svg = ext.starts_with("svg");
			let ps = p.to_string_lossy();
			let sm = SIZE1.captures(&ps).or_else(|| SIZE2.captures(&ps));
			let size = if svg {
				4096
			} else {
				sm.map_or(0, |c| c[1].parse::<u32>().unwrap_or(0) * c.get(2).and_then(|s| s.as_str().parse().ok()).unwrap_or(1))
			};
			idx.entry(m[1].to_string()).or_default().push(IconFile {
				file: p.clone(),
				size,
				svg,
				svgz: ext == "svgz",
				rank,
			});
		}
	}
	for (rank, theme) in chain.iter().enumerate() {
		for b in &bases {
			walk(&b.join(theme), 0, rank, &mut idx);
		}
	}
	// pixmaps: last resort, flat
	static PIX: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(.+)\.(svg|png|xpm)$"));
	if let Ok(rd) = std::fs::read_dir("/usr/share/pixmaps") {
		let mut names: Vec<String> = rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
		names.sort();
		for f in names {
			if let Some(m) = PIX.captures(&f) {
				let ext = m[2].to_lowercase();
				if ext != "xpm" {
					idx.entry(m[1].to_string()).or_default().push(IconFile {
						file: Path::new("/usr/share/pixmaps").join(&f),
						size: 0,
						svg: ext == "svg",
						svgz: false,
						rank: 99,
					});
				}
			}
		}
	}
	let serial = INDEX_SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
	let built = Arc::new(IconIndex {
		idx,
		built_at: Instant::now(),
		serial,
	});
	*INDEX.lock().unwrap() = Some(built.clone());
	built
}

fn icon_index() -> Arc<IconIndex> {
	let cur = INDEX.lock().unwrap().clone();
	cur.unwrap_or_else(build_icon_index)
}

fn png_size(file: &Path) -> u32 {
	let Ok(mut f) = std::fs::File::open(file) else {
		return 0;
	};
	let mut b = [0u8; 24];
	if f.read_exact(&mut b).is_err() || &b[12..16] != b"IHDR" {
		return 0;
	}
	u32::from_be_bytes([b[16], b[17], b[18], b[19]])
}

static EXT: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\.(png|svgz?|xpm)$"));

pub fn candidates(icon: &str) -> Vec<IconFile> {
	let index = icon_index();
	if icon.is_empty() {
		return vec![];
	}
	if icon.starts_with('/') {
		let p = Path::new(icon);
		// A path that no longer exists (e.g. another distro's theme): try its name instead.
		if !sys::exists(p) {
			return if icon.contains('.') {
				let base = icon.rsplit('/').next().unwrap_or(icon);
				candidates(&EXT.replace(base, ""))
			} else {
				vec![]
			};
		}
		let lower = icon.to_lowercase();
		let svg = lower.ends_with(".svg") || lower.ends_with(".svgz");
		return vec![IconFile {
			file: p.into(),
			size: if svg { 4096 } else { png_size(p) },
			svg,
			svgz: lower.ends_with(".svgz"),
			rank: 0,
		}];
	}
	let mut list = index.idx.get(icon).or_else(|| index.idx.get(EXT.replace(icon, "").as_ref())).cloned().unwrap_or_default();
	for c in &mut list {
		if !c.svg && c.size == 0 {
			c.size = png_size(&c.file);
		}
	}
	list
}

fn is_png(c: &IconFile) -> bool {
	c.file.to_string_lossy().to_lowercase().ends_with(".png")
}

/// Best icon for the key: in theme order, the first SVG or >=128 px PNG; if no theme has
/// one, the overall largest. Never a 32/48 px file when something bigger exists.
pub fn best_icon(icon: &str) -> Option<IconFile> {
	let list: Vec<IconFile> = candidates(icon).into_iter().filter(|c| c.svg || is_png(c)).collect();
	let mut good: Vec<&IconFile> = list.iter().filter(|c| c.svg || c.size >= 128).collect();
	good.sort_by(|a, b| a.rank.cmp(&b.rank).then(b.svg.cmp(&a.svg)).then(b.size.cmp(&a.size)));
	if let Some(g) = good.first() {
		return Some((*g).clone());
	}
	let mut all: Vec<&IconFile> = list.iter().collect();
	all.sort_by(|a, b| b.size.cmp(&a.size).then(a.rank.cmp(&b.rank)));
	all.first().map(|c| (*c).clone())
}

/// Small icon for the settings-panel grid (40 px): SVG if light, else a PNG >= 48 px.
fn thumb_icon(icon: &str) -> Option<IconFile> {
	let list: Vec<IconFile> = candidates(icon).into_iter().filter(|c| c.svg || is_png(c)).collect();
	let mut svgs: Vec<&IconFile> = list.iter().filter(|c| c.svg && !c.svgz).collect();
	svgs.sort_by_key(|c| c.rank);
	if let Some(s) = svgs.first()
		&& std::fs::metadata(&s.file).is_ok_and(|m| m.len() < 120_000)
	{
		return Some((*s).clone());
	}
	let mut pngs: Vec<&IconFile> = list.iter().filter(|c| !c.svg).collect();
	pngs.sort_by(|a, b| {
		let (ab, bb) = (a.size >= 48, b.size >= 48);
		if ab == bb {
			if ab { a.size.cmp(&b.size) } else { b.size.cmp(&a.size) }
		} else if ab {
			std::cmp::Ordering::Less
		} else {
			std::cmp::Ordering::Greater
		}
	});
	pngs.first().map(|c| (*c).clone()).or_else(|| best_icon(icon))
}

// ---------- icon data ----------

/// SVGs drawn in currentColor (monochrome app icons) would render black on the dark key:
/// paint them in the key's text colour.
const LIGHT: &str = "#e8eaed";

pub struct IconData {
	pub uri: String,
	pub mono: bool,
	pub svg_text: Option<String>,
}

pub fn icon_data_uri(c: Option<&IconFile>) -> Option<IconData> {
	let c = c?;
	let buf = std::fs::read(&c.file).ok()?;
	if c.svg {
		let buf = if c.svgz {
			let mut out = Vec::new();
			flate2::read::GzDecoder::new(&buf[..]).read_to_end(&mut out).ok()?;
			out
		} else {
			buf
		};
		let mut s = String::from_utf8_lossy(&buf).into_owned();
		let mono = s.contains("currentColor");
		if mono {
			s = s.replace("currentColor", LIGHT);
		}
		return Some(IconData {
			uri: format!("data:image/svg+xml;base64,{}", sys::base64(s.as_bytes())),
			mono,
			svg_text: Some(s),
		});
	}
	Some(IconData {
		uri: format!("data:image/png;base64,{}", sys::base64(&buf)),
		mono: false,
		svg_text: None,
	})
}

// ---------- accent colour ----------

pub struct Png {
	pub w: usize,
	pub h: usize,
	depth: u8,
	kind: u8,
	stride: usize,
	bpp: usize,
	data: Vec<u8>,
	plte: Vec<u8>,
	trns: Option<Vec<u8>>,
}

impl Png {
	pub fn px(&self, x: usize, y: usize) -> [u8; 4] {
		let i = y * self.stride + x * self.bpp;
		let s = (self.depth / 8) as usize; // 16-bit: take the high byte
		let o = &self.data;
		match self.kind {
			3 => {
				let k = o[i] as usize;
				let p = |j: usize| self.plte.get(k * 3 + j).copied().unwrap_or(0);
				let a = self.trns.as_ref().and_then(|t| t.get(k).copied()).unwrap_or(255);
				[p(0), p(1), p(2), a]
			}
			0 => [o[i], o[i], o[i], 255],
			4 => [o[i], o[i], o[i], o[i + s]],
			_ => [o[i], o[i + s], o[i + 2 * s], if self.kind == 6 { o[i + 3 * s] } else { 255 }],
		}
	}
}

/// Minimal PNG decoder (8/16-bit, grey/RGB/palette, with alpha; not interlaced), enough
/// to sample an icon's colours.
pub fn decode_png(buf: &[u8]) -> Option<Png> {
	if buf.len() < 8 || buf[..4] != [0x89, 0x50, 0x4e, 0x47] {
		return None;
	}
	let be = |o: usize| -> Option<u32> { Some(u32::from_be_bytes(buf.get(o..o + 4)?.try_into().ok()?)) };
	let (mut off, mut w, mut h, mut depth, mut kind, mut interlace) = (8usize, 0usize, 0usize, 0u8, 0u8, 0u8);
	let (mut plte, mut trns, mut idat) = (Vec::new(), None, Vec::new());
	while off + 8 <= buf.len() {
		let len = be(off)? as usize;
		let name = &buf[off + 4..off + 8];
		let data = buf.get(off + 8..off + 8 + len)?;
		match name {
			b"IHDR" => {
				w = u32::from_be_bytes(data[0..4].try_into().ok()?) as usize;
				h = u32::from_be_bytes(data[4..8].try_into().ok()?) as usize;
				depth = data[8];
				kind = data[9];
				interlace = data[12];
			}
			b"PLTE" => plte = data.to_vec(),
			b"tRNS" => trns = Some(data.to_vec()),
			b"IDAT" => idat.extend_from_slice(data),
			b"IEND" => break,
			_ => {}
		}
		off += 12 + len;
	}
	if interlace != 0 || ![8, 16].contains(&depth) || ![0, 2, 3, 4, 6].contains(&kind) {
		return None;
	}
	let ch = match kind {
		0 | 3 => 1,
		2 => 3,
		4 => 2,
		_ => 4,
	};
	let bpp = ch * (depth as usize / 8);
	let stride = w * bpp;
	let mut raw = Vec::new();
	flate2::read::ZlibDecoder::new(&idat[..]).read_to_end(&mut raw).ok()?;
	if raw.len() < h * (stride + 1) {
		return None;
	}
	let mut out = vec![0u8; h * stride];
	for y in 0..h {
		let f = raw[y * (stride + 1)];
		let line = &raw[y * (stride + 1) + 1..(y + 1) * (stride + 1)];
		for x in 0..stride {
			let a = if x >= bpp { out[y * stride + x - bpp] as i32 } else { 0 };
			let b = if y > 0 { out[(y - 1) * stride + x] as i32 } else { 0 };
			let c = if x >= bpp && y > 0 { out[(y - 1) * stride + x - bpp] as i32 } else { 0 };
			let mut v = line[x] as i32;
			match f {
				1 => v += a,
				2 => v += b,
				3 => v += (a + b) >> 1,
				4 => {
					let p = a + b - c;
					let (pa, pb, pc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
					v += if pa <= pb && pa <= pc {
						a
					} else if pb <= pc {
						b
					} else {
						c
					};
				}
				_ => {}
			}
			out[y * stride + x] = (v & 255) as u8;
		}
	}
	Some(Png {
		w,
		h,
		depth,
		kind,
		stride,
		bpp,
		data: out,
		plte,
		trns,
	})
}

pub const DEFAULT_ACCENT: &str = "#4cc2ff";

/// Weights saturated, visible colours; buckets them and takes the heaviest bucket's average.
pub fn pick_accent(samples: &[[f64; 5]]) -> Option<String> {
	let mut buckets: Vec<((i64, i64, i64), [f64; 4])> = Vec::new();
	for &[r, g, b, a, wgt] in samples {
		if a < 150.0 {
			continue;
		}
		let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
		let sat = if mx > 0.0 { (mx - mn) / mx } else { 0.0 };
		if sat < 0.35 || mx < 70.0 {
			continue;
		}
		let key = ((r as i64) >> 5, (g as i64) >> 5, (b as i64) >> 5);
		let k = sat * wgt;
		let e = match buckets.iter_mut().find(|(kk, _)| *kk == key) {
			Some((_, e)) => e,
			None => {
				buckets.push((key, [0.0; 4]));
				&mut buckets.last_mut().unwrap().1
			}
		};
		e[0] += k;
		e[1] += r * k;
		e[2] += g * k;
		e[3] += b * k;
	}
	// heaviest bucket; ties go to the first one, like a stable sort
	let mut best: Option<&[f64; 4]> = None;
	for (_, e) in &buckets {
		if best.is_none_or(|b| e[0] > b[0]) {
			best = Some(e);
		}
	}
	let best = best?;
	let c = [best[1] / best[0], best[2] / best[0], best[3] / best[0]];
	let mx = c[0].max(c[1]).max(c[2]);
	let lift = if mx < 170.0 { 170.0 / mx } else { 1.0 }; // dark accents would vanish on the dark key
	Some(format!("#{}", c.iter().map(|v| format!("{:02x}", js_round(v * lift).min(255.0) as u8)).collect::<String>()))
}

pub fn accent_from_png(file: &Path) -> Option<String> {
	let img = decode_png(&std::fs::read(file).ok()?)?;
	let step = (img.w.min(img.h) / 32).max(1);
	let mut s = Vec::new();
	for y in (0..img.h).step_by(step) {
		for x in (0..img.w).step_by(step) {
			let [r, g, b, a] = img.px(x, y);
			s.push([r as f64, g as f64, b as f64, a as f64, 1.0]);
		}
	}
	pick_accent(&s)
}

pub fn accent_from_svg(text: &str) -> Option<String> {
	static HEX: LazyLock<Regex> = LazyLock::new(|| re(r"#([0-9a-fA-F]{6}|[0-9a-fA-F]{3})(?-u:\b)"));
	static RGB: LazyLock<Regex> = LazyLock::new(|| re(r"rgba?\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)"));
	let mut s = Vec::new();
	for m in HEX.captures_iter(text) {
		let h = &m[1];
		let v = |t: &str| i64::from_str_radix(t, 16).unwrap_or(0) as f64;
		let rgb = if h.len() == 3 {
			let c: Vec<String> = h.chars().map(|c| format!("{c}{c}")).collect();
			[v(&c[0]), v(&c[1]), v(&c[2])]
		} else {
			[v(&h[0..2]), v(&h[2..4]), v(&h[4..6])]
		};
		s.push([rgb[0], rgb[1], rgb[2], 255.0, 1.0]);
	}
	for m in RGB.captures_iter(text) {
		let n = |i: usize| m[i].parse::<f64>().unwrap_or(0.0);
		s.push([n(1), n(2), n(3), 255.0, 1.0]);
	}
	pick_accent(&s)
}

// ---------- Steam library art ----------

#[derive(Clone, Debug, Default)]
pub struct SteamArt {
	pub hero: Option<PathBuf>,
	pub logo: Option<PathBuf>,
	pub cover: Option<PathBuf>,
	pub header: Option<PathBuf>,
}

impl SteamArt {
	pub fn kinds(&self) -> Vec<&'static str> {
		[("hero", &self.hero), ("logo", &self.logo), ("cover", &self.cover), ("header", &self.header)]
			.into_iter()
			.filter(|(_, v)| v.is_some())
			.map(|(k, _)| k)
			.collect()
	}
}

fn steam_roots() -> Vec<PathBuf> {
	let home = sys::home();
	[".local/share/Steam", ".steam/steam", ".var/app/com.valvesoftware.Steam/.local/share/Steam"]
		.iter()
		.map(|r| home.join(r).join("appcache/librarycache"))
		.filter(|p| sys::exists(p))
		.collect()
}

/// Newer Steam keeps art in librarycache/<appid>/[<hash>/]<name>; older builds use flat
/// librarycache/<appid>_<name>.
pub fn steam_art(appid: &str) -> SteamArt {
	let want: [(&str, &[&str]); 4] = [
		("hero", &["library_hero.jpg"]),
		("logo", &["logo.png"]),
		("cover", &["library_600x900.jpg", "library_capsule.jpg"]),
		("header", &["library_header.jpg", "header.jpg"]),
	];
	let mut found: HashMap<&str, PathBuf> = HashMap::new();
	fn walk(d: &Path, depth: u32, files: &mut Vec<PathBuf>) {
		let Ok(rd) = std::fs::read_dir(d) else { return };
		let mut ents: Vec<_> = rd.flatten().collect();
		ents.sort_by_key(|e| e.file_name());
		for e in ents {
			let p = e.path();
			if p.is_dir() {
				if depth < 2 {
					walk(&p, depth + 1, files);
				}
			} else {
				files.push(p);
			}
		}
	}
	for root in steam_roots() {
		let mut files = Vec::new();
		walk(&root.join(appid), 0, &mut files);
		for (k, names) in want {
			if found.contains_key(k) {
				continue;
			}
			for n in names {
				let hit = files
					.iter()
					.find(|p| p.file_name().is_some_and(|f| f == *n))
					.cloned()
					.or_else(|| Some(root.join(format!("{appid}_{n}"))).filter(|p| sys::exists(p)));
				if let Some(f) = hit {
					found.insert(k, f);
					break;
				}
			}
		}
		if !found.is_empty() {
			break;
		}
	}
	SteamArt {
		hero: found.remove("hero"),
		logo: found.remove("logo"),
		cover: found.remove("cover"),
		header: found.remove("header"),
	}
}

pub fn file_uri(file: &Path) -> Option<String> {
	let mime = if file.to_string_lossy().to_lowercase().ends_with(".png") { "image/png" } else { "image/jpeg" };
	Some(format!("data:{mime};base64,{}", sys::base64(&std::fs::read(file).ok()?)))
}

// ---------- public API ----------

const CACHE_FOR: Duration = Duration::from_secs(30);
static APPS: Mutex<Option<(Instant, Arc<Vec<App>>)>> = Mutex::new(None);

pub fn list_apps(force: bool) -> Arc<Vec<App>> {
	if !force
		&& let Some((at, apps)) = APPS.lock().unwrap().as_ref()
		&& at.elapsed() < CACHE_FOR
	{
		return apps.clone();
	}
	let stale = INDEX.lock().unwrap().as_ref().is_none_or(|i| i.built_at.elapsed() > CACHE_FOR);
	if force || stale {
		build_icon_index();
	}
	let apps = Arc::new(scan_apps());
	*APPS.lock().unwrap() = Some((Instant::now(), apps.clone()));
	apps
}

pub fn find_app(id: &str) -> Option<App> {
	list_apps(false).iter().find(|a| a.id == id).cloned()
}

/// Everything the key renderer needs for one app.
#[derive(Clone, Debug)]
pub struct Visual {
	pub icon: Option<String>,
	pub mono: bool,
	pub icon_info: String,
	pub accent: String,
	pub art: Option<SteamArt>,
}

static VISUALS: LazyLock<Mutex<HashMap<String, Arc<Visual>>>> = LazyLock::new(Default::default);

pub fn app_visual(app: &App) -> Arc<Visual> {
	let key = format!("{}|{}", app.id, INDEX.lock().unwrap().as_ref().map_or(0, |i| i.serial));
	if let Some(v) = VISUALS.lock().unwrap().get(&key) {
		return v.clone();
	}
	let best = best_icon(&app.icon);
	let icon = icon_data_uri(best.as_ref());
	let mut accent = None;
	if let Some(b) = best.as_ref().filter(|b| !b.svg) {
		accent = accent_from_png(&b.file);
	}
	if let Some(svg) = icon.as_ref().and_then(|i| i.svg_text.as_ref()) {
		accent = if icon.as_ref().is_some_and(|i| i.mono) { Some("#9aa0a6".into()) } else { accent_from_svg(svg) };
	}
	let icon_info = match &best {
		Some(b) if b.svg => "SVG".into(),
		Some(b) => format!("{} px PNG", b.size),
		None => "no icon".into(),
	};
	let mut v = Visual {
		mono: icon.as_ref().is_some_and(|i| i.mono),
		icon: icon.map(|i| i.uri),
		icon_info,
		accent: accent.clone().unwrap_or_else(|| DEFAULT_ACCENT.into()),
		art: None,
	};
	if let Some(id) = &app.steam_id {
		let art = steam_art(id);
		// game accent: its logo, else the (small) game icon
		if (accent.is_none() || accent.as_deref() == Some(DEFAULT_ACCENT))
			&& let Some(a) = art.logo.as_deref().and_then(accent_from_png)
		{
			v.accent = a;
		}
		v.art = Some(art);
	}
	let v = Arc::new(v);
	VISUALS.lock().unwrap().insert(key, v.clone());
	v
}

/// Light list for the settings panel: name, kind and a small icon each.
pub fn apps_for_picker() -> Vec<serde_json::Value> {
	list_apps(false)
		.iter()
		.map(|a| {
			let v = app_visual(a);
			let mut thumb = None;
			// Games: the cover, shrunk to 96 px (the originals are 50-90 KB each).
			if a.steam_id.is_some()
				&& let Some(cover) = v.art.as_ref().and_then(|art| art.cover.as_deref())
			{
				thumb = file_uri(cover).and_then(|u| raster::thumb_uri(&u, 96));
			}
			if thumb.is_none() {
				thumb = icon_data_uri(thumb_icon(&a.icon).as_ref()).map(|t| t.uri);
				// big files (detailed SVGs, 256 px PNGs) are shrunk too
				if let Some(t) = &thumb
					&& t.len() > 24000
				{
					thumb = raster::thumb_uri(t, 96).or(thumb);
				}
			}
			serde_json::json!({
				"id": a.id, "name": a.name, "keywords": a.keywords, "game": a.steam_id.is_some(), "thumb": thumb,
				"art": if a.steam_id.is_some() { v.art.as_ref().map(SteamArt::kinds).unwrap_or_default() } else { vec![] },
			})
		})
		.collect()
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn parses_main_section_first_key_wins() {
		let e = parse_desktop("[Desktop Entry]\nName=Foo\nName=Bar\n# c\nExec=foo %U\n[Desktop Action x]\nName=Other\n");
		assert_eq!((e["Name"].as_str(), e["Exec"].as_str()), ("Foo", "foo %U"));
	}

	#[test]
	fn accent_from_svg_colours() {
		assert_eq!(accent_from_svg(r##"<path fill="#ff0000"/><path fill="#ff0000"/><path fill="#00f"/>"##).as_deref(), Some("#ff0000"));
		// dark colours are lifted, greys ignored
		assert_eq!(accent_from_svg(r##"<path fill="#800000"/><path fill="#777777"/>"##).as_deref(), Some("#aa0000"));
		assert_eq!(accent_from_svg("<path fill=\"#888\"/>"), None);
	}
}
