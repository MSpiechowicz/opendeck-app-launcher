//! Launch an app the way the desktop menu does, from its .desktop entry: Exec= is split
//! per the Desktop Entry spec (quoting, escapes, field codes), extra arguments are
//! appended, Terminal=true apps open in a terminal, Path= is the working directory. The
//! app is started detached, with a clean desktop environment.

use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;

use regex::Regex;

use crate::apps::App;
use crate::sys;

/// Splits an Exec value into argv. Double quotes group; inside them \" \` \$ \\ escape.
pub fn split_exec(exec: &str) -> Vec<String> {
	let ch: Vec<char> = exec.chars().collect();
	let (mut out, mut cur, mut quoted, mut has) = (Vec::new(), String::new(), false, false);
	let mut i = 0;
	while i < ch.len() {
		let c = ch[i];
		if quoted {
			if c == '\\' && i + 1 < ch.len() && "\"`$\\".contains(ch[i + 1]) {
				i += 1;
				cur.push(ch[i]);
			} else if c == '"' {
				quoted = false;
			} else {
				cur.push(c);
			}
		} else if c == '"' {
			quoted = true;
			has = true;
		} else if c == ' ' || c == '\t' {
			if !cur.is_empty() || has {
				out.push(std::mem::take(&mut cur));
			}
			has = false;
		} else if c == '\\' && i + 1 < ch.len() {
			i += 1;
			cur.push(ch[i]);
		} else {
			cur.push(c);
		}
		i += 1;
	}
	if !cur.is_empty() || has {
		out.push(cur);
	}
	out
}

/// Expands field codes. No files or URLs are passed, so %f %F %u %U drop out; the
/// returned slot is where they were, the place for extra arguments (before a "--" that
/// precedes them).
pub fn expand_field_codes(argv: &[String], app: &App) -> (Vec<String>, Option<usize>) {
	let (mut out, mut slot): (Vec<String>, Option<usize>) = (Vec::new(), None);
	for a in argv {
		if a.len() == 2 && a.starts_with('%') && "fFuUdDnNvm".contains(&a[1..]) {
			if slot.is_none() {
				slot = Some(if out.last().map(String::as_str) == Some("--") { out.len() - 1 } else { out.len() });
			}
			continue;
		}
		if a == "%i" {
			if !app.icon.is_empty() {
				out.push("--icon".into());
				out.push(app.icon.clone());
			}
			continue;
		}
		let mut s = String::new();
		let mut it = a.chars().peekable();
		while let Some(c) = it.next() {
			match (c, it.peek().copied()) {
				('%', Some(n)) if n != '\n' => {
					it.next();
					match n {
						'%' => s.push('%'),
						'c' => s.push_str(&app.name),
						'k' => s.push_str(&app.file.to_string_lossy()),
						_ => {}
					}
				}
				_ => s.push(c),
			}
		}
		out.push(s);
	}
	(out, slot)
}

/// Extra arguments typed in the settings panel, split like a simple shell would.
pub fn split_args(s: &str) -> Vec<String> {
	static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""((?:\\.|[^"\\])*)"|'([^']*)'|(\S+)"#).unwrap());
	static ESC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\(.)").unwrap());
	RE.captures_iter(s)
		.map(|m| match (m.get(1), m.get(2), m.get(3)) {
			(Some(d), _, _) => ESC.replace_all(d.as_str(), "$1").into_owned(),
			(_, Some(q), _) => q.as_str().into(),
			(_, _, w) => w.map_or("", |w| w.as_str()).into(),
		})
		.collect()
}

fn find_on_path(bin: &str, path: &str) -> Option<PathBuf> {
	if bin.contains('/') {
		return Path::new(bin).exists().then(|| bin.into());
	}
	path.split(':')
		.map(|d| Path::new(d).join(bin))
		.find(|p| p.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0))
}

fn terminal_command(argv: &[String], path: &str) -> Option<Vec<String>> {
	let prefs = sys::env("TERMINAL").into_iter().chain(
		[
			"x-terminal-emulator",
			"konsole",
			"gnome-terminal",
			"kgx",
			"ptyxis",
			"xfce4-terminal",
			"alacritty",
			"kitty",
			"foot",
			"wezterm",
			"xterm",
		]
		.map(String::from),
	);
	for t in prefs {
		let Some(bin) = find_on_path(&t, path) else {
			continue;
		};
		let name = bin.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
		let bin = bin.to_string_lossy().into_owned();
		let mut v = vec![bin];
		if ["gnome-terminal", "kgx", "ptyxis"].iter().any(|t| name.contains(t)) {
			v.push("--".into());
		} else if name == "wezterm" {
			v.extend(["start".into(), "--".into()]);
		} else {
			v.push("-e".into());
		}
		v.extend_from_slice(argv);
		return Some(v);
	}
	None
}

/// The command for an app: argv and working directory, or None when it cannot start.
pub fn command(app: &App, extra_args: &str) -> Option<(Vec<String>, PathBuf)> {
	let path = sys::desktop_path();
	let home = sys::home();
	let (argv, slot) = expand_field_codes(&split_exec(&app.exec), app);
	if argv.is_empty() {
		// No Exec (DBus-activated apps): let the desktop launch the entry.
		let file = app.file.to_string_lossy().into_owned();
		for (t, a) in [
			("gio", vec!["launch".to_string(), file.clone()]),
			("gtk-launch", vec![app.id.clone()]),
			("kioclient", vec!["exec".to_string(), file.clone()]),
		] {
			if let Some(bin) = find_on_path(t, &path) {
				let mut v = vec![bin.to_string_lossy().into_owned()];
				v.extend(a);
				return Some((v, home));
			}
		}
		return None;
	}
	let slot = slot.unwrap_or(argv.len());
	let mut argv: Vec<String> = argv[..slot].iter().cloned().chain(split_args(extra_args)).chain(argv[slot..].iter().cloned()).collect();
	if app.terminal
		&& let Some(t) = terminal_command(&argv, &path)
	{
		argv = t;
	}
	let cwd = if !app.workdir.is_empty() && Path::new(&app.workdir).exists() {
		PathBuf::from(&app.workdir)
	} else {
		home
	};
	Some((argv, cwd))
}

/// Starts the app, detached in its own session. True when the process started.
pub fn launch(app: &App, extra_args: &str) -> bool {
	let Some((argv, cwd)) = command(app, extra_args) else {
		return false;
	};
	let mut cmd = Command::new(&argv[0]);
	sys::clean_env(&mut cmd);
	cmd.args(&argv[1..]).current_dir(cwd).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0);
	match cmd.spawn() {
		Ok(mut child) => {
			// Reap it when it exits, so no zombie is left behind while the plugin runs.
			std::thread::spawn(move || child.wait());
			true
		}
		Err(e) => {
			log::warn!("{}: {e}", argv[0]);
			false
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn app(exec: &str) -> App {
		App {
			id: "x".into(),
			name: "My App".into(),
			icon: "myicon".into(),
			exec: exec.into(),
			file: "/a/x.desktop".into(),
			..App::default()
		}
	}

	#[test]
	fn splits_exec_like_the_spec() {
		assert_eq!(split_exec(r#"foo "a b" c\ d "q\"x" """#), ["foo", "a b", "c d", "q\"x", ""]);
	}

	#[test]
	fn field_codes_and_extra_args() {
		let (argv, slot) = expand_field_codes(&split_exec("run %i --name=%c -- %U"), &app(""));
		assert_eq!(argv, ["run", "--icon", "myicon", "--name=My App", "--"]);
		assert_eq!(slot, Some(4)); // before the "--"
		assert_eq!(split_args(r#"-a "b c" 'd e' f\"g"#), ["-a", "b c", "d e", "f\\\"g"]);
		let (argv, cwd) = command(&app("/bin/sh -c 'x' %u"), "--x 1").unwrap();
		assert_eq!(argv, ["/bin/sh", "-c", "'x'", "--x", "1"]);
		assert_eq!(cwd, sys::home());
	}
}
