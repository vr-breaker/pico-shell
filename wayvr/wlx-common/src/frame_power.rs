//! The Steam Frame's battery, as SteamVR reads it (Valve's charger service in /run/deckardcharger), its power draw
//! from the board's power monitors, and the frame shell's performance modes: steamos-manager's performance profiles,
//! which the shell keeps applied (frame-shell.service goes back to Performance when the shell stops).

use std::path::PathBuf;

const CHARGER: &str = "/run/deckardcharger";

pub struct Battery {
	pub percent: f32,
	/// On the charger (not necessarily charging, it may be full)
	pub external_power: bool,
	pub full: bool,
	/// Into the battery in watts, negative while it drains
	pub charge_watts: Option<f32>,
	/// Battery terminal voltage, volts
	pub voltage: Option<f32>,
	/// Current into the battery, amperes, positive while charging
	pub current: Option<f32>,
	/// Battery temperature, degrees Celsius
	pub temperature: Option<f32>,
	/// The gauge's health: Good, Warm, Cool, Overheat, Cold
	pub health: Option<String>,
	/// Until empty (on battery) or full (charging), from the charger service
	pub seconds_left: Option<u32>,
}

fn read(name: &str) -> Option<String> {
	std::fs::read_to_string(format!("{CHARGER}/{name}"))
		.ok()
		.map(|text| text.trim().to_owned())
}

fn read_number(name: &str) -> Option<f64> {
	read(name)?.parse().ok()
}

pub fn battery() -> Option<Battery> {
	let percent = read_number("battery_percent")? as f32;
	// "Connected" or "Connected slow", as Monado reads it for the watch
	let external_power = read("ac_status").is_some_and(|status| status.starts_with("Connected"));
	let full = read("battery_status").is_some_and(|status| status == "Full");
	// The fuel gauge (BAT0 links to it): microvolts and microamperes, positive charging
	let voltage = read_number("BAT0/voltage_now").map(|uv| (uv * 1e-6) as f32);
	let current = read_number("BAT0/current_avg").map(|ua| (ua * 1e-6) as f32);
	let charge_watts = voltage.zip(current).map(|(volts, amps)| volts * amps);
	let temperature = std::fs::read_to_string("/sys/class/power_supply/battery/temp")
		.ok()
		.and_then(|text| text.trim().parse::<f32>().ok())
		.map(|tenths| tenths / 10.);
	let health = std::fs::read_to_string("/sys/class/power_supply/battery/health")
		.ok()
		.map(|text| text.trim().to_owned());
	let seconds_left = if full {
		None
	} else if external_power {
		read_number("secs_until_battery_full")
	} else {
		read_number("secs_until_shutdown_request")
	}
	.filter(|seconds| *seconds > 0.0 && *seconds < 48.0 * 3600.0)
	.map(|seconds| seconds as u32);
	Some(Battery {
		percent,
		external_power,
		full,
		charge_watts,
		voltage,
		current,
		temperature,
		health,
		seconds_left,
	})
}

/// The percentage as the watch and the battery menu show it: rounded, as truncating shows 0.29 as 28
pub fn shown_percent(fraction: f32) -> u32 {
	(fraction * 100.).round().min(99.) as u32
}

/// The PICO 4's pack: 5300 mAh, the profile the stock kernel picks by the battery ID.
const PICO4_BATTERY_MAH: f32 = 5300.;

/// Seconds of runtime left at the current system draw. The charger service's own
/// estimate wins when it has one; the PICO 4 does not provide one, so it is
/// estimated from the charge level, the measured pack voltage and the system
/// draw (the charger input minus what goes into the battery).
pub fn runtime_seconds(battery: &Battery) -> Option<u32> {
	if let Some(seconds) = battery.seconds_left {
		return Some(seconds);
	}
	let voltage = battery.voltage.unwrap_or(3.85);
	let watts = system_draw_watts(battery)?;
	estimated_runtime_seconds(battery.percent, voltage, watts, PICO4_BATTERY_MAH)
}

/// The headset's draw: the battery current while discharging, or the charger
/// input minus the battery's share while charging.
fn system_draw_watts(battery: &Battery) -> Option<f32> {
	if let Some(power) = power() {
		if let Some(system) = power.system {
			return Some(system);
		}
		if let Some(charger) = power.charger {
			return Some(charger - battery.charge_watts.unwrap_or(0.0));
		}
	}
	battery.charge_watts.map(|charge| -charge)
}

fn estimated_runtime_seconds(percent: f32, voltage: f32, watts: f32, full_mah: f32) -> Option<u32> {
	if !(percent.is_finite() && voltage.is_finite() && watts.is_finite())
		|| percent <= 0.0
		|| voltage <= 0.0
		|| watts <= 0.1
	{
		return None;
	}
	let amps = watts / voltage;
	let seconds = full_mah * (percent / 100.) / 1000. / amps * 3600.;
	(seconds.is_finite() && seconds < 48. * 3600.).then_some(seconds as u32)
}

/// Power draw in watts. Steam Frame: MAX34417 rails. PICO 4: the Type-C
/// source's measured input power; the system draw is the input minus what
/// the fuel gauge says goes into the battery.
pub struct Power {
	/// The system rail (VPH), everything the battery or charger feeds
	pub system: Option<f32>,
	pub cpu: Option<f32>,
	pub gpu: Option<f32>,
	/// The charger's measured input power when the platform exposes no system rail
	pub charger: Option<f32>,
}

fn read_path_number(path: &std::path::Path) -> Option<f64> {
	std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// The PM8150B's USB input sense: 0.2 V/A in buck mode, in microvolts.
fn usb_input_power() -> Option<f32> {
	for entry in std::fs::read_dir("/sys/bus/iio/devices").ok()?.flatten() {
		let dir = entry.path();
		if !std::fs::read_to_string(dir.join("name")).is_ok_and(|name| name.trim().ends_with("pmic@2:adc@3100")) {
			continue;
		}
		let Some(volts) = read_path_number(&dir.join("in_voltage_usb_in_v_div_16_input")) else {
			continue;
		};
		let Some(sense) = read_path_number(&dir.join("in_voltage_usb_in_i_uv_input")) else {
			continue;
		};
		let watts = (volts * 1e-6 * sense * 5e-6) as f32;
		if watts > 0.0 {
			return Some(watts);
		}
	}
	None
}

/// The Type-C input power. The PM8150B's ADC measures the real draw; the
/// TCPM's voltage/current are the PD contract's limits, so they are only
/// the fallback when the ADC is unavailable.
fn power_supply_input() -> Option<f32> {
	if let Some(watts) = usb_input_power() {
		return Some(watts);
	}
	for entry in std::fs::read_dir("/sys/class/power_supply").ok()?.flatten() {
		if !entry.file_name().to_string_lossy().starts_with("tcpm-source-psy") {
			continue;
		}
		let path = entry.path();
		if read_path_number(&path.join("online")).unwrap_or(0.0) < 0.5 {
			continue;
		}
		let volts = read_path_number(&path.join("voltage_now"))?;
		let amps = read_path_number(&path.join("current_now"))?;
		let watts = (volts * amps) as f32 * 1e-12;
		if watts > 0.0 {
			return Some(watts);
		}
	}
	None
}

/// The hottest thermal zone whose hwmon name starts with `prefix`.
fn hwmon_temperature(prefix: &str) -> Option<f32> {
	let mut hottest = None::<f32>;
	for entry in std::fs::read_dir("/sys/class/hwmon").ok()?.flatten() {
		let dir = entry.path();
		let Ok(name) = std::fs::read_to_string(dir.join("name")) else {
			continue;
		};
		let name = name.trim();
		if !name.starts_with(prefix) || !name.ends_with("_thermal") {
			continue;
		}
		if let Some(millidegrees) = read_path_number(&dir.join("temp1_input")) {
			let celsius = (millidegrees / 1000.) as f32;
			hottest = Some(hottest.map_or(celsius, |hottest: f32| hottest.max(celsius)));
		}
	}
	hottest
}

/// The PICO 4 has no CPU or GPU power rails; show their hottest sensors.
pub fn cpu_temperature() -> Option<f32> {
	match (hwmon_temperature("cpu"), hwmon_temperature("cluster")) {
		(Some(cpu), Some(cluster)) => Some(cpu.max(cluster)),
		(cpu, cluster) => cpu.or(cluster),
	}
}

pub fn gpu_temperature() -> Option<f32> {
	hwmon_temperature("gpu")
}

pub fn power() -> Option<Power> {
	let mut rails = std::collections::HashMap::<String, f32>::new();
	if let Ok(entries) = std::fs::read_dir("/sys/class/hwmon") {
		for entry in entries.flatten() {
			let dir = entry.path();
			if !std::fs::read_to_string(dir.join("name")).is_ok_and(|name| name.starts_with("max34417")) {
				continue;
			}
			for channel in 1..=4 {
				let label = std::fs::read_to_string(dir.join(format!("power{channel}_label")));
				let microwatts = std::fs::read_to_string(dir.join(format!("power{channel}_input")));
				if let (Ok(label), Some(microwatts)) = (label, microwatts.ok().and_then(|text| text.trim().parse::<f32>().ok()))
				{
					rails.insert(label.trim().to_owned(), microwatts * 1e-6);
				}
			}
		}
	}
	let rail = |name: &str| rails.get(name).copied().unwrap_or_default();
	if let Some(system) = rails.get("vph").copied() {
		return Some(Power {
			system: Some(system),
			cpu: Some(rail("apc0") + rail("apc1") + rail("apc2")),
			gpu: Some(rail("gfx")),
			charger: None,
		});
	}
	power_supply_input().map(|charger| Power {
		system: None,
		cpu: None,
		gpu: None,
		charger: Some(charger),
	})
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PerformanceMode {
	/// PC streaming: steamos-manager's Powersave profile (GPU capped at 629 MHz, CPUs at 2.04 GHz)
	StreamingOptimized,
	/// Native games: the Performance profile (uncapped GPU)
	Standard,
}

impl PerformanceMode {
	const fn profile(self) -> &'static str {
		match self {
			Self::StreamingOptimized => "Powersave",
			Self::Standard => "Performance",
		}
	}

	/// The GPU clock limit the profile sets, to notice when something else changed it
	const fn gpu_max_mhz(self) -> u32 {
		match self {
			Self::StreamingOptimized => 629,
			Self::Standard => 903,
		}
	}
}

fn home() -> PathBuf {
	PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

fn mode_path() -> PathBuf {
	home().join(".config/frame-shell/performance-mode")
}

/// "streaming" or "standard" in the mode file, streaming without one
pub fn performance_mode() -> PerformanceMode {
	match std::fs::read_to_string(mode_path()).as_deref().map(str::trim) {
		Ok("standard") => PerformanceMode::Standard,
		_ => PerformanceMode::StreamingOptimized,
	}
}

const GPU: &str = "/sys/class/devfreq/3d00000.gpu";

/// The GPU's clock limit (Hz) for a cap: the highest available one within it
fn gpu_limit(mhz: u32) -> Option<u64> {
	let cap = u64::from(mhz) * 1_000_000;
	std::fs::read_to_string(format!("{GPU}/available_frequencies"))
		.ok()?
		.split_whitespace()
		.filter_map(|hz| hz.parse::<u64>().ok())
		.filter(|hz| *hz <= cap)
		.max()
}

fn set_profile(profile: &str) -> anyhow::Result<()> {
	let status = std::process::Command::new("steamosctl")
		.args(["set-performance-profile", profile])
		.stdout(std::process::Stdio::null())
		.status()?;
	anyhow::ensure!(
		status.success(),
		"steamosctl set-performance-profile {profile} failed: {status}"
	);
	Ok(())
}

/// The GPU limit a profile left in place for a mode: when it differs from `gpu_max_mhz`, it's not applied again
static SETTLED: std::sync::Mutex<Option<(PerformanceMode, u64)>> = std::sync::Mutex::new(None);

fn gpu_max_freq() -> anyhow::Result<u64> {
	Ok(
		std::fs::read_to_string(format!("{GPU}/max_freq"))?
			.trim()
			.parse::<u64>()?,
	)
}

/// Applies the mode's profile when the GPU's limit differs: at the shell's start, and when something else changed it
/// (Steam sets its GPU performance level to auto, which lifts the cap). steamosctl runs on its own thread, one at a
/// time, since the caller is the render loop.
pub fn enforce_performance_mode() -> anyhow::Result<()> {
	static RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
	let mode = performance_mode();
	let Some(limit) = gpu_limit(mode.gpu_max_mhz()) else {
		return Ok(());
	};
	let current = gpu_max_freq()?;
	let settled = *SETTLED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
	if current == limit || settled == Some((mode, current)) || RUNNING.swap(true, std::sync::atomic::Ordering::AcqRel) {
		return Ok(());
	}
	log::info!(
		"GPU limit {current} Hz instead of {limit} Hz: applying the {} profile",
		mode.profile()
	);
	std::thread::spawn(move || {
		match set_profile(mode.profile()).and_then(|()| gpu_max_freq()) {
			Ok(after) => {
				if after != limit {
					log::warn!(
						"The {} profile left the GPU limit at {after} Hz, not {limit} Hz",
						mode.profile()
					);
				}
				*SETTLED.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some((mode, after));
			}
			Err(error) => log::warn!("Performance mode: {error:?}"),
		}
		RUNNING.store(false, std::sync::atomic::Ordering::Release);
	});
	Ok(())
}

/// Stores the mode (so the next session starts with it) and applies it now
pub fn set_performance_mode(mode: PerformanceMode) -> anyhow::Result<()> {
	let path = mode_path();
	std::fs::create_dir_all(path.parent().unwrap())?;
	let name = match mode {
		PerformanceMode::StreamingOptimized => "streaming",
		PerformanceMode::Standard => "standard",
	};
	std::fs::write(path, name)?;
	enforce_performance_mode()
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn estimates_runtime_from_charge_voltage_and_draw() {
		// 2650 mAh at 4 V and 8 W is 2 A, so 1.325 h
		let seconds = estimated_runtime_seconds(50., 4., 8., 5300.).unwrap();
		assert!((i64::from(seconds) - 4770).abs() <= 1);
	}

	#[test]
	fn no_runtime_without_charge_or_draw() {
		assert!(estimated_runtime_seconds(0., 4., 8., 5300.).is_none());
		assert!(estimated_runtime_seconds(50., 4., 0., 5300.).is_none());
		assert!(estimated_runtime_seconds(50., 0., 8., 5300.).is_none());
	}
}
