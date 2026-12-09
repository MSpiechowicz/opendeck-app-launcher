//! Plays OpenDeck: a local WebSocket server starts the real plugin binary with the
//! usual CLI flags and checks what it sends back for each event of the OpenAction API.
//! The plugin sees one fake app, installed in a temporary XDG data dir.

use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::{WebSocketStream, accept_async, tungstenite::Message};

type Ws = WebSocketStream<tokio::net::TcpStream>;
const ACTION: &str = "io.github.mspiechowicz.applauncher.launch";
const CTX: &str = "key1";

async fn recv(ws: &mut Ws) -> Value {
	loop {
		let msg = tokio::time::timeout(Duration::from_secs(5), ws.next()).await.expect("plugin went quiet").unwrap().unwrap();
		if let Message::Text(t) = msg {
			let v: Value = serde_json::from_str(&t).unwrap();
			if std::env::var_os("TRACE").is_some() && v["event"] != "setImage" {
				eprintln!("<- {}", v.to_string().chars().take(300).collect::<String>());
			}
			return v;
		}
	}
}

/// The next message with this event, skipping everything else.
async fn expect(ws: &mut Ws, event: &str) -> Value {
	loop {
		let m = recv(ws).await;
		if m["event"] == event {
			return m;
		}
	}
}

/// The next message to the settings panel of this type.
async fn expect_pi(ws: &mut Ws, kind: &str) -> Value {
	loop {
		let m = expect(ws, "sendToPropertyInspector").await;
		if m["payload"]["type"] == kind {
			return m["payload"].clone();
		}
	}
}

async fn send(ws: &mut Ws, v: Value) {
	ws.send(Message::Text(v.to_string().into())).await.unwrap();
}

fn ev(event: &str, settings: Value) -> Value {
	json!({ "event": event, "action": ACTION, "context": CTX, "device": "dev",
		"payload": { "settings": settings, "controller": "Keypad", "state": 0, "isInMultiAction": false } })
}

fn to_plugin(payload: Value) -> Value {
	json!({ "event": "sendToPlugin", "action": ACTION, "context": CTX, "payload": payload })
}

fn decode_svg(img: &Value) -> String {
	let uri = img["payload"]["image"].as_str().unwrap();
	let b64 = uri.strip_prefix("data:image/svg+xml;base64,").unwrap();
	let mut out = Vec::new();
	let val = |c: u8| match c {
		b'A'..=b'Z' => c - b'A',
		b'a'..=b'z' => c - b'a' + 26,
		b'0'..=b'9' => c - b'0' + 52,
		b'+' => 62,
		_ => 63,
	} as u32;
	for chunk in b64.as_bytes().chunks(4) {
		let n = chunk.iter().filter(|&&c| c != b'=').count();
		let v = chunk.iter().take(n).enumerate().fold(0u32, |acc, (i, &c)| acc | val(c) << (18 - 6 * i));
		out.extend_from_slice(&[(v >> 16) as u8, (v >> 8) as u8, v as u8][..n - 1]);
	}
	String::from_utf8(out).unwrap()
}

/// A temporary home with one app, "Test Red", whose launch touches a marker file.
fn fake_home() -> PathBuf {
	let dir = std::env::temp_dir().join(format!("applauncher-test-{}", std::process::id()));
	let _ = std::fs::remove_dir_all(&dir);
	let apps = dir.join("data/applications");
	std::fs::create_dir_all(&apps).unwrap();
	std::fs::write(
		dir.join("red.svg"),
		r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect width="10" height="10" fill="#ff2020"/></svg>"##,
	)
	.unwrap();
	std::fs::write(
		apps.join("test-red.desktop"),
		format!(
			"[Desktop Entry]\nType=Application\nName=Test Red\nIcon={}\nExec=sh -c \"touch {}\"\n",
			dir.join("red.svg").display(),
			dir.join("launched").display()
		),
	)
	.unwrap();
	std::fs::write(apps.join("hidden.desktop"), "[Desktop Entry]\nType=Application\nName=Hidden\nExec=true\nNoDisplay=true\n").unwrap();
	dir
}

async fn wait_for(file: &Path) -> bool {
	for _ in 0..50 {
		if file.exists() {
			return true;
		}
		tokio::time::sleep(Duration::from_millis(50)).await;
	}
	false
}

#[tokio::test]
async fn talks_openaction() {
	let home = fake_home();
	let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
	let port = listener.local_addr().unwrap().port().to_string();
	let info = json!({ "application": { "platform": "linux", "version": "test" }, "plugin": { "uuid": "x", "version": "0" }, "devices": [] });
	let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_applauncher"))
		.args(["-port", &port, "-pluginUUID", "io.github.mspiechowicz.applauncher", "-registerEvent", "registerPlugin", "-info"])
		.arg(info.to_string())
		.env("XDG_DATA_HOME", home.join("data"))
		.env("XDG_DATA_DIRS", home.join("none"))
		.env("XDG_CACHE_HOME", home.join("cache"))
		.env_remove("XDG_CURRENT_DESKTOP") // no KWin calls
		.kill_on_drop(true)
		.spawn()
		.unwrap();
	let (stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept()).await.unwrap().unwrap();
	let mut ws = accept_async(stream).await.unwrap();
	assert_eq!(recv(&mut ws).await, json!({ "event": "registerPlugin", "uuid": "io.github.mspiechowicz.applauncher" }));

	// A new key: empty title, the "pick an app" face.
	send(&mut ws, ev("willAppear", json!({}))).await;
	assert_eq!(expect(&mut ws, "setTitle").await["payload"]["title"], "");
	let empty = decode_svg(&expect(&mut ws, "setImage").await);
	assert!(empty.starts_with("<svg"), "{empty}");

	// The panel asks for the apps: the visible one is listed, NoDisplay ones are not.
	send(&mut ws, to_plugin(json!({ "type": "getApps" }))).await;
	let list = expect_pi(&mut ws, "apps").await;
	let ids: Vec<&str> = list["apps"].as_array().unwrap().iter().map(|a| a["id"].as_str().unwrap()).collect();
	assert!(ids.contains(&"test-red") && !ids.contains(&"hidden"), "{ids:?}");
	let red = list["apps"].as_array().unwrap().iter().find(|a| a["id"] == "test-red").unwrap();
	assert_eq!(red["name"], "Test Red");
	assert!(red["thumb"].as_str().unwrap().starts_with("data:image/svg+xml;base64,"));
	expect_pi(&mut ws, "preview").await;

	// Picking it: saved with its name, the key takes the icon's red as its border.
	send(&mut ws, to_plugin(json!({ "type": "config", "app": "test-red", "args": "" }))).await;
	// In any order: settings saved with the app's name, the key, the panel preview.
	let (mut saved, mut key, mut preview) = (false, false, false);
	while !(saved && key && preview) {
		let m = recv(&mut ws).await;
		match m["event"].as_str() {
			Some("setSettings") if m["payload"]["app"] == "test-red" && m["payload"]["appName"] == "Test Red" => saved = true,
			Some("setImage") => {
				let svg = decode_svg(&m);
				assert!(svg.contains("#ff2020") && svg.contains("Test Red"), "{svg}");
				key = true;
			}
			Some("sendToPropertyInspector") if m["payload"]["type"] == "preview" => {
				assert_eq!(m["payload"]["info"], "SVG");
				assert!(m["payload"]["svg"].as_str().unwrap().contains("#ff2020"));
				preview = true;
			}
			_ => {}
		}
	}

	// Pressing the key starts the app and plays the launch animation.
	send(&mut ws, ev("keyDown", json!({}))).await;
	send(&mut ws, ev("keyUp", json!({}))).await;
	assert!(wait_for(&home.join("launched")).await, "the app did not start");
	let mut frames = 0;
	while frames < 3 {
		expect(&mut ws, "setImage").await;
		frames += 1;
	}

	// An uninstalled app: the key says so, and the panel too.
	send(&mut ws, to_plugin(json!({ "type": "config", "app": "gone" }))).await;
	let preview = expect_pi(&mut ws, "preview").await;
	assert_eq!(preview["info"], "This app is no longer installed.");

	// Closing the connection ends the plugin.
	ws.close(None).await.unwrap();
	while let Ok(Some(_)) = tokio::time::timeout(Duration::from_secs(3), ws.next()).await {}
	drop(ws);
	let status = tokio::time::timeout(Duration::from_secs(3), child.wait()).await.expect("plugin did not exit").unwrap();
	assert!(status.success());
	let _ = std::fs::remove_dir_all(&home);
}
