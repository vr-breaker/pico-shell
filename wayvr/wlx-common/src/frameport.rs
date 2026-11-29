//! FramePort games: they are desktop entries that run through `frame-shell-launch`.
//! The FrameBridge `scale` in the game's settings is its render resolution; the
//! launcher menu edits it before starting the game.

use std::{
	fs,
	path::{Path, PathBuf},
};

use anyhow::Context;
use serde_json::{Value, json};

use crate::desktop_finder::DesktopEntry;

pub const MIN_SCALE: f32 = 0.25;
pub const MAX_SCALE: f32 = 2.0;

/// The package of a FramePort desktop entry, if this is one.
pub fn package_from_entry(entry: &DesktopEntry) -> Option<String> {
	if let Some(package) = entry.app_id.strip_prefix("frameport-")
		&& game_dir(package).is_some()
	{
		return Some(package.to_owned());
	}

	if entry.exec_path.ends_with("frame-shell-launch") {
		let package = entry.exec_args.split_whitespace().next()?;
		if game_dir(package).is_some() {
			return Some(package.to_owned());
		}
	}

	None
}

fn game_dir(package: &str) -> Option<PathBuf> {
	let home = std::env::var_os("HOME")?;
	let dir = PathBuf::from(home).join("Applications/quest-frame").join(package);
	dir.is_dir().then_some(dir)
}

/// The render scale currently configured for a game. `None` if this is not an
/// installed FramePort game.
pub fn scale(package: &str) -> Option<f32> {
	let dir = game_dir(package)?;

	if let Ok(text) = fs::read_to_string(dir.join("settings.conf"))
		&& let Some(value) = parse_scale(&text)
	{
		return Some(value);
	}

	if let Ok(text) = fs::read_to_string(dir.join("deployment.json"))
		&& let Ok(json) = serde_json::from_str::<Value>(&text)
		&& let Some(value) = json.pointer("/configuration/settings/scale").and_then(Value::as_f64)
	{
		return Some(value as f32);
	}

	Some(1.0)
}

/// Write the render scale into the game's settings. `settings.conf` is what the
/// FrameBridge adapter reads through `LEPTON_ENV_FRAMEBRIDGE_CONFIG`; the
/// deployment keeps FramePort's own setting in step, and the app's
/// `framebridge.conf` copy is updated when it exists.
pub fn set_scale(package: &str, scale: f32) -> anyhow::Result<()> {
	let dir = game_dir(package).with_context(|| format!("FramePort game {package} is not installed"))?;
	let scale = (scale.clamp(MIN_SCALE, MAX_SCALE) * 20.0).round() / 20.0;
	let value = format!("{scale:.2}");

	let settings_path = dir.join("settings.conf");
	let text = fs::read_to_string(&settings_path).unwrap_or_default();
	write_atomic(&settings_path, &replace_setting(&text, "scale", &value))?;

	let deployment_path = dir.join("deployment.json");
	if let Ok(text) = fs::read_to_string(&deployment_path)
		&& let Ok(mut deployment) = serde_json::from_str::<Value>(&text)
	{
		if let Some(settings) = deployment.pointer_mut("/configuration/settings") {
			settings["scale"] = json!(scale);
			let mut text = serde_json::to_string_pretty(&deployment)?;
			text.push('\n');
			write_atomic(&deployment_path, &text)?;
		}
	}

	let data_dir = dir.join("lepton-data/external/Android/data");
	for entry in walkdir::WalkDir::new(&data_dir)
		.max_depth(4)
		.into_iter()
		.filter_map(Result::ok)
	{
		if entry.file_name() != "framebridge.conf" {
			continue;
		}
		let path = entry.path();
		if let Ok(text) = fs::read_to_string(path) {
			write_atomic(path, &replace_setting(&text, "scale", &value))?;
		}
	}

	Ok(())
}

fn parse_scale(text: &str) -> Option<f32> {
	text.lines().find_map(|line| {
		let value = line.strip_prefix("scale=")?.trim();
		let value = value.parse::<f32>().ok()?;
		(MIN_SCALE..=MAX_SCALE).contains(&value).then_some(value)
	})
}

fn replace_setting(text: &str, key: &str, value: &str) -> String {
	let mut found = false;
	let mut out = String::with_capacity(text.len() + value.len() + 1);
	for line in text.lines() {
		if line.trim_start().starts_with(&format!("{key}=")) {
			out.push_str(key);
			out.push('=');
			out.push_str(value);
			out.push('\n');
			found = true;
		} else {
			out.push_str(line);
			out.push('\n');
		}
	}
	if !found {
		out.push_str(key);
		out.push('=');
		out.push_str(value);
		out.push('\n');
	}
	out
}

fn write_atomic(path: &Path, text: &str) -> anyhow::Result<()> {
	let file_name = path
		.file_name()
		.and_then(|name| name.to_str())
		.context("invalid settings path")?;
	let tmp = path.with_file_name(format!(".{file_name}.frameport-scale.tmp"));
	fs::write(&tmp, text).with_context(|| format!("writing {}", tmp.display()))?;
	fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
	Ok(())
}
