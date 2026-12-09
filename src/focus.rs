//! Brings the launched app to the front on KDE Plasma (KWin).
//!
//! On Wayland a window may not raise itself without an activation token from a focused
//! app, and the plugin runs in the background. So a single-instance app that is already
//! running (Discord in the tray, a minimised Steam) receives the launch but stays hidden.
//! KWin scripts may activate windows, so on launch we load a tiny script that restores
//! and focuses the app's existing window right away, then switches to a NEW window of
//! the app if one opens within WAIT_MS (Firefox, a game). Other desktops: no-op.

use std::path::Path;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use regex::Regex;

use crate::apps::App;
use crate::{raster, sys};

const WAIT_MS: u64 = 1500;

fn is_kde() -> bool {
	sys::env("XDG_CURRENT_DESKTOP").is_some_and(|d| d.to_lowercase().contains("kde")) && sys::env("DBUS_SESSION_BUS_ADDRESS").is_some()
}

fn gdbus_bin() -> Option<&'static str> {
	["/usr/bin/gdbus", "/bin/gdbus"].into_iter().find(|p| Path::new(p).exists())
}

/// `gdbus call` on KWin; its output, or None when it fails or takes over 3 s.
async fn gdbus(args: &[&str]) -> Option<String> {
	let mut cmd = tokio::process::Command::new(gdbus_bin()?);
	sys::clean_env_tokio(&mut cmd);
	cmd.args(["call", "--session", "--dest", "org.kde.KWin"]).args(args).kill_on_drop(true);
	let out = tokio::time::timeout(Duration::from_secs(3), cmd.output()).await.ok()?.ok()?;
	out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn basename(p: &str) -> &str {
	p.rsplit('/').next().unwrap_or(p)
}

/// Names KWin may know the app's windows by: desktop file id, StartupWMClass, binary
/// name, and Steam's per-game class.
pub fn matchers(app: &App) -> Vec<String> {
	let mut ids: Vec<String> = Vec::new();
	let mut add = |v: &str| {
		let v = v.to_lowercase();
		if !v.is_empty() && !ids.contains(&v) {
			ids.push(v);
		}
	};
	add(&app.id);
	add(app.id.rsplit('.').next().unwrap_or(""));
	add(&app.wm_class);
	// The program name helps for apps whose window class is just the binary, but not for
	// browser web apps (PWAs): there it would match the browser's own windows.
	static WEB_APP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s--app(-id)?[= ]").unwrap());
	let bin = app.exec.split_whitespace().next().unwrap_or("");
	let web_app = WEB_APP.is_match(&format!(" {}", app.exec));
	if !bin.is_empty() && !web_app && app.wm_class.is_empty() && !["env", "flatpak", "sh", "bash", "steam"].contains(&basename(bin)) {
		add(basename(bin));
	}
	if let Some(id) = &app.steam_id {
		add(&format!("steam_app_{id}"));
	}
	ids
}

pub fn script(ids: &[String]) -> String {
	let ids = serde_json::to_string(ids).unwrap_or_else(|_| "[]".into());
	format!(
		r#"
const ids = {ids};
const ws = workspace;
const list = () => (ws.windowList ? ws.windowList() : ws.clientList());
const ours = (w) => w && w.normalWindow !== false && [w.resourceClass, w.resourceName, w.desktopFileName]
  .some((v) => v && ids.includes(String(v).toLowerCase().replace(/\.desktop$/, "")));
const focus = (w) => {{ w.minimized = false; if ("activeWindow" in ws) ws.activeWindow = w; else ws.activeClient = w; }};
// An existing window comes up at once (Discord in the tray, a minimised Steam)...
const found = list().filter(ours);
const exact = found.filter((w) => w.desktopFileName && String(w.desktopFileName).toLowerCase().replace(/.desktop$/, "") === ids[0]);
const pick = (exact.length ? exact : found);
if (pick.length) focus(pick[pick.length - 1]);
// ...and a window that opens in the next moment (new Firefox window, a game) wins.
let done = false;
const sig = ws.windowAdded || ws.clientAdded;
sig.connect((w) => {{ if (!done && ours(w)) {{ done = true; focus(w); }} }});
const t = new QTimer(); t.singleShot = true; t.interval = {WAIT_MS};
t.timeout.connect(() => {{ done = true; }});
t.start();
"#
	)
}

/// Is a window of this app open right now? Asks KWin's window search (the krunner
/// "Windows" runner) for each name, then confirms every hit with getWindowInfo, since the
/// search is fuzzy (it also matches captions, e.g. a browser tab titled "Discord").
pub async fn is_running(app: &App) -> bool {
	if !is_kde() || gdbus_bin().is_none() {
		return false;
	}
	static HIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"'\d+_(\{[0-9a-fA-F-]+\})'").unwrap());
	let ids = matchers(app);
	let mut seen = std::collections::HashSet::new();
	for q in &ids {
		let out = gdbus(&["--object-path", "/WindowsRunner", "--method", "org.kde.krunner1.Match", q]).await.unwrap_or_default();
		for m in HIT.captures_iter(&out) {
			let uuid = m[1].to_string();
			if !seen.insert(uuid.clone()) {
				continue;
			}
			let Some(info) = gdbus(&["--object-path", "/KWin", "--method", "org.kde.KWin.getWindowInfo", &uuid]).await else {
				continue;
			};
			let field = |k: &str| -> String {
				let re = Regex::new(&format!(r"'{k}': <'([^']*)'>")).unwrap();
				let v = re.captures(&info).map(|c| c[1].to_lowercase()).unwrap_or_default();
				v.strip_suffix(".desktop").map(String::from).unwrap_or(v)
			};
			if ["resourceClass", "resourceName", "desktopFile"].iter().any(|k| ids.contains(&field(k))) {
				return true;
			}
		}
	}
	false
}

static SEQ: AtomicU32 = AtomicU32::new(0);

/// Loads and runs the focus script for this app, and unloads it once it has had its
/// chance. True when KWin took the script.
pub async fn raise(app: &App) -> bool {
	if !is_kde() || gdbus_bin().is_none() {
		return false;
	}
	let ids = matchers(app);
	if ids.is_empty() {
		return false;
	}
	let name = format!("applauncher-raise-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed) + 1);
	let dir = raster::cache_dir();
	let file = dir.join(format!("{name}.js"));
	if std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&file, script(&ids))).is_err() {
		return false;
	}
	let file_s = file.to_string_lossy().into_owned();
	let out = gdbus(&["--object-path", "/Scripting", "--method", "org.kde.kwin.Scripting.loadScript", &file_s, &name]).await;
	static NUM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(-?\d+)").unwrap());
	let id = out.as_deref().and_then(|o| NUM.captures(o)).and_then(|c| c[1].parse::<i64>().ok());
	if let Some(n) = id.filter(|n| *n >= 0) {
		gdbus(&["--object-path", &format!("/Scripting/Script{n}"), "--method", "org.kde.kwin.Script.run"]).await;
	}
	tokio::spawn(async move {
		tokio::time::sleep(Duration::from_millis(WAIT_MS + 1500)).await;
		gdbus(&["--object-path", "/Scripting", "--method", "org.kde.kwin.Scripting.unloadScript", &name]).await;
		let _ = std::fs::remove_file(&file);
	});
	id.is_some()
}
