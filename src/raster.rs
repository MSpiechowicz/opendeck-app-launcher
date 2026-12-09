//! Optional rasteriser with a disk cache. Shrinks large inputs (Steam art, big icons) to
//! key or thumbnail size once, so animation frames and the settings-panel list stay
//! small. Uses rsvg-convert (librsvg) when present; without it callers fall back to
//! embedding the originals.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::sys;

pub fn cache_dir() -> PathBuf {
	sys::cache_home().join("opendeck-applauncher")
}

fn rsvg() -> Option<&'static Path> {
	static BIN: OnceLock<Option<PathBuf>> = OnceLock::new();
	BIN.get_or_init(|| ["/usr/bin/rsvg-convert", "/usr/local/bin/rsvg-convert"].iter().map(PathBuf::from).find(|p| p.exists()))
		.as_deref()
}

pub fn available() -> bool {
	rsvg().is_some()
}

/// Renders an SVG string to a PNG of size x size, cached by content. Returns a data URI,
/// or None when no rasteriser is available or it fails.
pub fn svg_to_png_uri(svg: &str, size: u32) -> Option<String> {
	let bin = rsvg()?;
	let key = sha1_smol::Sha1::from(format!("{size}|{svg}")).digest().to_string();
	let dir = cache_dir();
	let file = dir.join(format!("{key}.png"));
	if !file.exists() {
		std::fs::create_dir_all(&dir).ok()?;
		let tmp = dir.join(format!("{key}.png.tmp"));
		let mut cmd = Command::new(bin);
		sys::clean_env(&mut cmd);
		let mut child = cmd
			.args(["-w", &size.to_string(), "-h", &size.to_string(), "-o"])
			.arg(&tmp)
			.stdin(Stdio::piped())
			.stdout(Stdio::null())
			.stderr(Stdio::null())
			.spawn()
			.ok()?;
		let mut stdin = child.stdin.take()?;
		let input = svg.to_string();
		let writer = std::thread::spawn(move || {
			let _ = stdin.write_all(input.as_bytes());
		});
		let deadline = Instant::now() + Duration::from_secs(10);
		let status = loop {
			match child.try_wait() {
				Ok(Some(s)) => break Some(s),
				Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
				_ => {
					let _ = child.kill();
					let _ = child.wait();
					break None;
				}
			}
		};
		let _ = writer.join();
		if !status?.success() {
			return None;
		}
		std::fs::rename(&tmp, &file).ok()?;
	}
	let png = std::fs::read(&file).ok()?;
	Some(format!("data:image/png;base64,{}", sys::base64(&png)))
}

/// Downscales an image (data URI) into a square thumbnail, contained (whole image visible).
pub fn thumb_uri(uri: &str, size: u32) -> Option<String> {
	let svg = format!(
		r#"<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="0 0 {size} {size}"><image href="{uri}" x="0" y="0" width="{size}" height="{size}" preserveAspectRatio="xMidYMid meet"/></svg>"#
	);
	svg_to_png_uri(&svg, size)
}
