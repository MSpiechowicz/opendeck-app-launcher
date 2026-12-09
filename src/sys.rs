//! Small helpers shared by the modules: environment, paths, base64.

use std::path::{Path, PathBuf};
use std::process::Command;

/// An environment variable, treating an empty value as unset (as `process.env.X || ...`).
pub fn env(name: &str) -> Option<String> {
	std::env::var(name).ok().filter(|v| !v.is_empty())
}

pub fn home() -> PathBuf {
	env("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

pub fn cache_home() -> PathBuf {
	env("XDG_CACHE_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".cache"))
}

pub fn exists(p: &Path) -> bool {
	p.exists() || p.symlink_metadata().is_ok() && p.metadata().is_ok()
}

/// OpenDeck may run plugins from inside an AppImage or Flatpak environment whose library
/// and path overrides break host programs (and the apps we start).
pub const SCRUB: [&str; 13] = [
	"LD_LIBRARY_PATH",
	"LD_PRELOAD",
	"GIO_EXTRA_MODULES",
	"GSETTINGS_SCHEMA_DIR",
	"GDK_PIXBUF_MODULE_FILE",
	"APPDIR",
	"APPIMAGE",
	"ARGV0",
	"NODE_OPTIONS",
	"QT_PLUGIN_PATH",
	"PYTHONHOME",
	"PYTHONPATH",
	"GTK_PATH",
];

/// A path entry that belongs to a mounted AppImage, not to the system.
pub fn is_appimage_dir(d: &str) -> bool {
	d.contains("/tmp/.mount_") || d.contains("squashfs-root")
}

/// PATH for programs we start: the user's PATH minus any AppImage mount, plus the usual
/// system, user and Flatpak/Snap bin dirs.
pub fn desktop_path() -> String {
	let h = home();
	let mut dirs: Vec<String> = env("PATH").unwrap_or_default().split(':').filter(|d| !d.is_empty() && !is_appimage_dir(d)).map(String::from).collect();
	for d in [
		h.join(".local/bin").to_string_lossy().into_owned(),
		"/usr/local/bin".into(),
		"/usr/bin".into(),
		"/bin".into(),
		"/var/lib/flatpak/exports/bin".into(),
		h.join(".local/share/flatpak/exports/bin").to_string_lossy().into_owned(),
		"/snap/bin".into(),
	] {
		dirs.push(d);
	}
	let mut seen = std::collections::HashSet::new();
	dirs.retain(|d| seen.insert(d.clone()));
	dirs.join(":")
}

pub fn clean_env(cmd: &mut Command) {
	for v in SCRUB {
		cmd.env_remove(v);
	}
	cmd.env("PATH", desktop_path());
}

pub fn clean_env_tokio(cmd: &mut tokio::process::Command) {
	for v in SCRUB {
		cmd.env_remove(v);
	}
	cmd.env("PATH", desktop_path());
}

pub fn base64(data: &[u8]) -> String {
	const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
	let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
	for c in data.chunks(3) {
		let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
		out.push(T[(n >> 18) as usize & 63] as char);
		out.push(T[(n >> 12) as usize & 63] as char);
		out.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
		out.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
	}
	out
}

#[cfg(test)]
mod tests {
	#[test]
	fn base64_matches_reference() {
		assert_eq!(super::base64(b"fo"), "Zm8=");
		assert_eq!(super::base64("↺".as_bytes()), "4oa6");
	}
}
