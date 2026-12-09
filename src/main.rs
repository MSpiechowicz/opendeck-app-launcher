//! App Launcher for OpenDeck: a key that starts an installed app, showing the app's own
//! sharp icon (SVG or the largest PNG of your icon theme) or, for Steam games, the
//! game's library art. Press = launch, with a short spark animation round the border.
//!
//! Built on the OpenAction API crate. Frames are SVGs pushed with setImage.

mod apps;
mod focus;
mod launch;
mod raster;
mod render;
mod sys;

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use openaction::{Action, Instance, OpenActionResult, async_trait, run, send_arbitrary_json};
use serde_json::{Map, Value, json};

use apps::App;
use render::{Anim, Art, Kind, Model};

const TICK: Duration = Duration::from_millis(66); // ~15 fps while a launch animation runs
const DEBOUNCE_MS: f64 = 700.0; // a second press this soon is ignored (no double launch)
const MAX_ICON: usize = 400 * 1024; // custom icon upload limit (stored in the key's settings)

fn defaults() -> Map<String, Value> {
	let Value::Object(m) = json!({ "app": "", "appName": "", "showName": true, "name": "", "art": "banner", "args": "", "customIcon": "", "newInstance": false }) else {
		unreachable!()
	};
	m
}

fn now_ms() -> f64 {
	SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_millis() as f64)
}

fn s_str<'a>(s: &'a Map<String, Value>, k: &str) -> &'a str {
	s.get(k).and_then(Value::as_str).unwrap_or("")
}

/// The key model plus what the plugin needs beside the renderer.
#[derive(Clone)]
struct Built {
	model: Model,
	app: Option<App>,
	/// false: big art embedded as is (no rasteriser), so the key skips the animation
	light: bool,
}

/// Big inputs are pre-rendered at key size once (raster.rs, cached on disk), so the
/// animation frames stay small. Without rsvg-convert the originals are embedded and the
/// key skips the animation.
fn build_model(s: &Map<String, Value>) -> Built {
	let id = s_str(s, "app");
	if id.is_empty() {
		return Built {
			model: Model::empty(),
			app: None,
			light: true,
		};
	}
	let app = apps::find_app(id);
	let custom = s_str(s, "customIcon");
	let name = match (s_str(s, "name"), &app) {
		(n, _) if !n.is_empty() => n.to_string(),
		(_, Some(a)) => a.name.clone(),
		_ if !s_str(s, "appName").is_empty() => s_str(s, "appName").into(),
		_ => id.into(),
	};
	let show_name = s.get("showName") != Some(&Value::Bool(false));
	let Some(app) = app else {
		let model = Model {
			kind: Kind::Missing,
			name,
			icon: (!custom.is_empty()).then(|| custom.into()),
			..Model::empty()
		};
		return Built { model, app: None, light: true };
	};
	let v = apps::app_visual(&app);
	let base = Model {
		kind: Kind::App,
		name: name.clone(),
		show_name,
		icon: None,
		accent: Some(v.accent.clone()),
		art: Art::default(),
	};
	if !custom.is_empty() {
		return Built {
			model: Model { icon: Some(custom.into()), ..base },
			app: Some(app),
			light: custom.len() < 120_000,
		};
	}
	if app.steam_id.is_some()
		&& let Some(art) = v.art.as_ref().filter(|a| a.hero.is_some() || a.cover.is_some())
	{
		let cover_mode = s_str(s, "art") == "cover" && art.cover.is_some();
		let uri = |p: &Option<std::path::PathBuf>| p.as_deref().and_then(apps::file_uri);
		let layers = Art {
			image: None,
			hero: uri(&art.hero),
			logo: uri(&art.logo),
			cover: uri(&art.cover),
			cover_mode,
		};
		let drawn = render::game_art(&layers, &name, show_name);
		let flat = raster::svg_to_png_uri(
			&format!(
				r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="9 9 126 126" width="144" height="144"><defs>{}</defs><g clip-path="url(#cv)">{drawn}</g></svg>"#,
				render::GAME_DEFS
			),
			144,
		);
		return match flat {
			Some(image) => Built {
				model: Model {
					kind: Kind::Game,
					art: Art { image: Some(image), ..Art::default() },
					..base
				},
				app: Some(app),
				light: true,
			},
			None => Built {
				model: Model {
					kind: Kind::Game,
					art: layers,
					..base
				},
				app: Some(app),
				light: false,
			},
		};
	}
	let mut icon = v.icon.clone();
	if let Some(i) = &icon
		&& i.len() > 90_000
	{
		icon = raster::thumb_uri(i, 288).or(icon); // huge SVGs / PNGs
	}
	let light = icon.as_ref().is_none_or(|i| i.len() < 160_000);
	Built {
		model: Model { icon, ..base },
		app: Some(app),
		light,
	}
}

struct Key {
	context: String,
	action: String,
	settings: Map<String, Value>,
	built: Built,
	anim_at: f64, // ms the launch animation started (0 = idle)
	failed: bool,
	last_press: f64,
	last_svg: String,
}

impl Key {
	fn new(context: &str, action: &str, settings: &Value) -> (Key, Vec<Value>) {
		let mut s = defaults();
		if let Some(o) = settings.as_object() {
			s.extend(o.clone());
		}
		let mut k = Key {
			context: context.into(),
			action: action.into(),
			settings: s,
			built: build_model(&Map::new()),
			anim_at: 0.0,
			failed: false,
			last_press: 0.0,
			last_svg: String::new(),
		};
		let mut out = Vec::new();
		k.rebuild(&mut out);
		(k, out)
	}

	fn rebuild(&mut self, out: &mut Vec<Value>) {
		self.built = build_model(&self.settings);
		// remember the name, so a later uninstall still shows which app this key was
		if let Some(app) = &self.built.app
			&& s_str(&self.settings, "appName") != app.name
		{
			self.settings.insert("appName".into(), app.name.clone().into());
			out.push(self.save());
		}
		self.last_svg.clear();
	}

	fn save(&self) -> Value {
		json!({ "event": "setSettings", "context": self.context, "payload": self.settings })
	}

	fn to_inspector(&self, payload: Value) -> Value {
		json!({ "event": "sendToPropertyInspector", "action": self.action, "context": self.context, "payload": payload })
	}

	fn anim(&mut self, now: f64) -> Anim {
		if self.anim_at == 0.0 {
			return render::IDLE;
		}
		let k = ((now - self.anim_at) / render::LAUNCH_MS).min(1.0);
		if k >= 1.0 {
			self.anim_at = 0.0;
			self.failed = false;
			return render::IDLE;
		}
		Anim { k, failed: self.failed }
	}

	fn svg(&mut self, now: f64) -> String {
		let a = self.anim(now);
		render::render_key(&self.built.model, a)
	}

	fn render(&mut self, force: bool, now: f64, out: &mut Vec<Value>) {
		let a = self.anim(now);
		// Heavy keys (no rasteriser for big art) only get the start and end frames.
		if !force && a.k < 1.0 && !self.built.light && now - self.anim_at > 120.0 {
			return;
		}
		let svg = render::render_key(&self.built.model, a);
		if !force && svg == self.last_svg {
			return;
		}
		out.push(json!({ "event": "setImage", "context": self.context,
			"payload": { "image": format!("data:image/svg+xml;base64,{}", sys::base64(svg.as_bytes())), "target": 0, "state": 0 } }));
		self.last_svg = svg;
	}

	fn describe(&self) -> String {
		let m = &self.built.model;
		match m.kind {
			Kind::Empty => String::new(),
			Kind::Missing => "This app is no longer installed.".into(),
			Kind::Game => format!("Steam game · library art{}", if self.built.light { "" } else { " (install librsvg for the launch animation)" }),
			Kind::App if !s_str(&self.settings, "customIcon").is_empty() => "Custom icon".into(),
			Kind::App => match &self.built.app {
				Some(app) => {
					let v = apps::app_visual(app);
					format!("{}{}", v.icon_info, if v.mono { " · monochrome, painted light" } else { "" })
				}
				None => String::new(),
			},
		}
	}

	fn preview(&mut self, now: f64) -> Value {
		let svg = self.svg(now);
		let info = self.describe();
		self.to_inspector(json!({ "type": "preview", "svg": svg, "info": info }))
	}

	fn apply_config(&mut self, p: &Value) {
		let s = &mut self.settings;
		if let Some(app) = p["app"].as_str() {
			if app != s_str(s, "app") {
				s.insert("customIcon".into(), "".into());
			}
			s.insert("app".into(), app.into());
		}
		if let Some(b) = p["showName"].as_bool() {
			s.insert("showName".into(), b.into());
		}
		if let Some(n) = p["name"].as_str() {
			s.insert("name".into(), n.trim().chars().take(40).collect::<String>().into());
		}
		if let Some(a) = p["art"].as_str().filter(|a| *a == "banner" || *a == "cover") {
			s.insert("art".into(), a.into());
		}
		if let Some(a) = p["args"].as_str() {
			s.insert("args".into(), a.chars().take(500).collect::<String>().into());
		}
		if let Some(b) = p["newInstance"].as_bool() {
			s.insert("newInstance".into(), b.into());
		}
		if let Some(c) = p["customIcon"].as_str() {
			static OK: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^data:image/(png|jpeg|svg\+xml);base64,").unwrap());
			let keep = OK.is_match(c) && c.len() as f64 <= MAX_ICON as f64 * 1.4;
			s.insert("customIcon".into(), if keep { c } else { "" }.into());
		}
	}
}

/// context -> Key. Locked only briefly, never across an await.
static KEYS: LazyLock<Mutex<HashMap<String, Key>>> = LazyLock::new(Default::default);

fn keys() -> std::sync::MutexGuard<'static, HashMap<String, Key>> {
	KEYS.lock().unwrap_or_else(|e| e.into_inner())
}

async fn send(out: Vec<Value>) {
	for v in out {
		if let Err(e) = send_arbitrary_json(v).await {
			log::error!("send: {e}");
		}
	}
}

/// What a press does, worked out under the lock; the launching happens after it.
enum Press {
	Nothing,
	Launch(Box<App>, String, bool),
}

/// Press: launch the app (or switch to it), with the spark animation. Runs as its own
/// task so a slow KWin query never holds up other keys.
async fn press(context: String) {
	let now = now_ms();
	let what = {
		let mut map = keys();
		let Some(k) = map.get_mut(&context) else {
			return;
		};
		if now - k.last_press < DEBOUNCE_MS {
			return;
		}
		k.last_press = now;
		match k.built.model.kind {
			Kind::Empty => Press::Nothing,
			Kind::Missing => {
				k.anim_at = now;
				k.failed = true;
				Press::Nothing
			}
			_ => {
				k.anim_at = now;
				k.failed = false;
				match &k.built.app {
					Some(app) => Press::Launch(Box::new(app.clone()), s_str(&k.settings, "args").into(), k.settings.get("newInstance") == Some(&Value::Bool(true))),
					None => Press::Nothing,
				}
			}
		}
	};
	let Press::Launch(app, args, new_instance) = what else {
		return;
	};
	// Already open? Switch to it instead of starting another copy: apps like Chrome web
	// apps (PWAs) or Firefox open a new window on every launch. KDE only; elsewhere we
	// can't see other apps' windows and always launch.
	if !new_instance && focus::is_running(&app).await {
		let a = app.clone();
		tokio::spawn(async move { focus::raise(&a).await });
		return;
	}
	// KDE: bring its window up (Wayland won't let the app raise itself); runs alongside the launch
	let a = app.clone();
	tokio::spawn(async move { focus::raise(&a).await });
	if !launch::launch(&app, &args) {
		log::warn!("could not start {}", app.id);
		if let Some(k) = keys().get_mut(&context) {
			k.failed = true;
		}
	}
}

struct LaunchApp;

#[async_trait]
impl Action for LaunchApp {
	const UUID: &'static str = "io.github.mspiechowicz.applauncher.launch";
	type Settings = Value;

	async fn will_appear(&self, instance: &Instance, settings: &Value) -> OpenActionResult<()> {
		let mut out = {
			let (mut k, out) = Key::new(&instance.instance_id, &instance.action_uuid, settings);
			let mut out = out;
			k.render(true, now_ms(), &mut out);
			keys().insert(instance.instance_id.clone(), k);
			out
		};
		// Text lives in the image; keep the OpenDeck title empty so nothing overlaps it.
		instance.set_title(Some(""), Some(0)).await?;
		send(std::mem::take(&mut out)).await;
		Ok(())
	}

	async fn will_disappear(&self, instance: &Instance, _: &Value) -> OpenActionResult<()> {
		keys().remove(&instance.instance_id);
		Ok(())
	}

	async fn key_up(&self, instance: &Instance, _: &Value) -> OpenActionResult<()> {
		tokio::spawn(press(instance.instance_id.clone()));
		Ok(())
	}

	async fn did_receive_settings(&self, instance: &Instance, settings: &Value) -> OpenActionResult<()> {
		let mut out = Vec::new();
		if let Some(k) = keys().get_mut(&instance.instance_id)
			&& let Some(o) = settings.as_object()
		{
			let mut s = defaults();
			s.extend(o.clone());
			if s != k.settings {
				k.settings = s;
				k.rebuild(&mut out);
				k.render(true, now_ms(), &mut out);
			}
		}
		send(out).await;
		Ok(())
	}

	// The panel asks for the app list itself (getApps) once its socket is open.

	async fn send_to_plugin(&self, instance: &Instance, _: &Value, payload: &Value) -> OpenActionResult<()> {
		let ctx = instance.instance_id.clone();
		if !keys().contains_key(&ctx) {
			return Ok(());
		}
		let mut out = Vec::new();
		match payload["type"].as_str() {
			Some("getApps") => {
				// Scanning and icon work happens outside the lock.
				apps::list_apps(true); // pick up apps installed since the last look
				let list = apps::apps_for_picker();
				let settings = keys().get(&ctx).map(|k| k.settings.clone());
				let built = settings.as_ref().map(build_model);
				if let (Some(k), Some(b)) = (keys().get_mut(&ctx), built) {
					k.built = b;
					k.last_svg.clear();
					let now = now_ms();
					k.render(true, now, &mut out);
					out.push(k.to_inspector(json!({ "type": "apps", "apps": list, "settings": k.settings, "rsvg": raster::available() })));
					out.push(k.preview(now));
				}
			}
			Some("config") => {
				let settings = keys().get_mut(&ctx).map(|k| {
					k.apply_config(payload);
					k.settings.clone()
				});
				let built = settings.as_ref().map(build_model);
				if let (Some(k), Some(b)) = (keys().get_mut(&ctx), built) {
					out.push(k.save());
					k.built = b;
					if let Some(app) = k.built.app.clone()
						&& s_str(&k.settings, "appName") != app.name
					{
						k.settings.insert("appName".into(), app.name.into());
						out.push(k.save());
					}
					k.last_svg.clear();
					let now = now_ms();
					k.render(true, now, &mut out);
					out.push(k.preview(now));
				}
			}
			Some("launch") => {
				tokio::spawn(press(ctx));
			}
			_ => {}
		}
		send(out).await;
		Ok(())
	}
}

/// Idle keys are drawn once, on change; animating ones every tick.
async fn tick_loop() {
	let mut timer = tokio::time::interval(TICK);
	timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
	loop {
		timer.tick().await;
		let now = now_ms();
		let mut out = Vec::new();
		for k in keys().values_mut() {
			if k.anim_at != 0.0 {
				k.render(false, now, &mut out);
			}
		}
		send(out).await;
	}
}

struct StderrLog;
impl log::Log for StderrLog {
	fn enabled(&self, m: &log::Metadata) -> bool {
		m.level() <= log::Level::Warn
	}
	fn log(&self, r: &log::Record) {
		if self.enabled(r.metadata()) {
			eprintln!("[applauncher] {}: {}", r.level(), r.args());
		}
	}
	fn flush(&self) {}
}

/// Developer commands, used by tools/; OpenDeck never passes these.
fn dev_command(args: &[String]) -> Option<i32> {
	use std::io::{BufRead, Write};
	let out = &mut std::io::stdout().lock();
	match args.get(1).map(String::as_str)? {
		// Reads JSON lines {"settings": {...}, "k": 0..1, "failed": bool} and prints the key SVG.
		"--render-key" => {
			for line in std::io::stdin().lock().lines().map_while(Result::ok) {
				let v: Value = serde_json::from_str(&line).unwrap_or_default();
				let mut s = defaults();
				if let Some(o) = v["settings"].as_object() {
					s.extend(o.clone());
				}
				let b = build_model(&s);
				let a = Anim {
					k: v["k"].as_f64().unwrap_or(1.0),
					failed: v["failed"].as_bool().unwrap_or(false),
				};
				let _ = writeln!(out, "{}", render::render_key(&b.model, a));
			}
		}
		// The installed apps as the settings panel gets them (one JSON line per app).
		"--apps" => {
			for a in apps::list_apps(true).iter() {
				let v = apps::app_visual(a);
				let _ = writeln!(
					out,
					"{}",
					json!({ "id": a.id, "name": a.name, "icon": v.icon_info, "accent": v.accent, "steam": a.steam_id, "keywords": a.keywords })
				);
			}
		}
		// The command line an app would be started with.
		"--command" => {
			let app = apps::find_app(args.get(2).map_or("", String::as_str));
			let cmd = app.and_then(|app| launch::command(&app, args.get(3).map_or("", String::as_str)));
			let _ = writeln!(out, "{}", json!(cmd.map(|(argv, cwd)| json!({ "argv": argv, "cwd": cwd }))));
		}
		_ => return None,
	}
	Some(0)
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
	let args: Vec<String> = std::env::args().collect();
	if let Some(code) = dev_command(&args) {
		std::process::exit(code);
	}
	let _ = log::set_logger(&StderrLog).map(|()| log::set_max_level(log::LevelFilter::Warn));
	openaction::register_action(LaunchApp).await;
	tokio::spawn(tick_loop());
	// OpenDeck owns our lifetime: run() returns when it closes the connection.
	if let Err(e) = run(args).await {
		log::error!("{e}");
		std::process::exit(1);
	}
}
