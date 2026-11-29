//! The headset's buttons (power, volume), power actions and battery warnings

use super::*;
use crate::backend::input::TrackedDeviceRole;

/// Last battery check, and the lowest warning level shown since the headset was last on the charger
pub(crate) static BATTERY_WARNING: Mutex<(Option<std::time::Instant>, Option<u32>)> =
    Mutex::new((None, None));

/// The controllers' last charge sent to the client, in percent (-1 unknown).
static CONTROLLER_BATTERY: Mutex<(i32, i32)> = Mutex::new((-2, -2));

/// Whether the one startup check for missing controllers has run.
static CONTROLLER_PAIRING_STARTUP_CHECKED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Counts the controllers the tracking driver reports, for the startup pairing prompt.
fn controller_connected(app: &AppState) -> (bool, bool) {
    let mut left = false;
    let mut right = false;
    for device in &app.input_state.devices {
        match device.role {
            TrackedDeviceRole::LeftHand => left = true,
            TrackedDeviceRole::RightHand => right = true,
            _ => {}
        }
    }
    (left, right)
}

/// At startup, a headset with no controller cannot be pointed at with a laser: bring up the
/// pairing window once, which starts scanning by itself. One connected controller is enough
/// to point at the Pair button, so the window is not shown then.
fn check_startup_controller_pairing(app: &AppState) {
    if CONTROLLER_PAIRING_STARTUP_CHECKED.swap(true, Ordering::Relaxed) {
        return;
    }
    // Give controllers that were on when the headset started time to reconnect first
    // (the first-run setup waits the same 20 s).
    if START.elapsed() < std::time::Duration::from_secs(20) {
        CONTROLLER_PAIRING_STARTUP_CHECKED.store(false, Ordering::Relaxed);
        return;
    }
    if !crate::backend::controller_pairing::is_pico4() {
        return;
    }
    let (left, right) = controller_connected(app);
    if left || right {
        log::info!("Controller pairing: a controller is connected, not showing the pairing window");
        return;
    }
    log::info!("Controller pairing: no controller connected, showing the pairing window");
    CONTROLLER_PAIRING_REQUEST.store(true, Ordering::Relaxed);
    SHOW_DASHBOARD.store(true, Ordering::Relaxed);
}

/// Tells the WiVRn client the controllers' charge: it draws the strips on their models.
fn sync_controller_battery(app: &AppState) {    let level = |role: TrackedDeviceRole| {
        app.input_state
            .devices
            .iter()
            .find(|device| device.role == role)
            .and_then(|device| device.soc)
            .map_or(-1, |soc| (soc * 100.0).round().clamp(0.0, 100.0) as i32)
    };
    let left = level(TrackedDeviceRole::LeftHand);
    let right = level(TrackedDeviceRole::RightHand);
    let mut sent = CONTROLLER_BATTERY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if *sent == (left, right) {
        return;
    }
    *sent = (left, right);
    drop(sent);
    log::info!("Controller battery: left {left}%, right {right}%");
    super::pcs::send_command(&format!("controller_battery {left} {right}"));
}

/// Every 5 s: keeps the performance mode applied, and warns once each at 10, 5 and 1 % on battery (only the lowest
/// level crossed since the last check)
pub fn check_battery(app: &mut AppState) {
    let mut state = BATTERY_WARNING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (checked, warned) = &mut *state;
    if checked.is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(5)) {
        return;
    }
    *checked = Some(std::time::Instant::now());
    sync_controller_battery(app);
    check_startup_controller_pairing(app);
    if let Err(error) = wlx_common::frame_power::enforce_performance_mode() {
        log::warn!("Performance mode: {error:?}");
    }
    let Some(battery) = wlx_common::frame_power::battery() else {
        return;
    };
    if battery.external_power {
        *warned = None;
        return;
    }
    let Some(level) = [1, 5, 10].into_iter().find(|level| {
        battery.percent <= *level as f32 && warned.is_none_or(|warned| *level < warned)
    }) else {
        return;
    };
    *warned = Some(level);
    drop(state);
    crate::overlays::toast::Toast::new(
        wlx_common::overlays::ToastTopic::Priority,
        Some(wgui::i18n::Translation::from_raw_text("Battery low")),
        wgui::i18n::Translation::from_raw_text_string(format!("{level} % left")),
    )
    .with_timeout(6.0)
    .with_sound(true)
    .submit(app);
}

pub fn power_action(action: &str) {
    // frame-sleep stops the VR stack around the suspend (and so this process): run it as its own unit
    let (program, args): (&str, &[&str]) = match action {
        "sleep" => (
            "systemd-run",
            &[
                "--user",
                "--collect",
                "--unit=frame-sleep",
                "--",
                "/bin/sh",
                "-c",
                "exec \"$HOME/.local/share/frame-shell/bin/frame-sleep\"",
            ],
        ),
        "restart_stack" => (
            "systemctl",
            &[
                "--user",
                "--no-block",
                "restart",
                "monado.service",
                "frame-shell.service",
            ],
        ),
        "restart" => ("systemctl", &["reboot"]),
        "poweroff" => ("systemctl", &["poweroff"]),
        "steamvr" => ("steamosctl", &["switch-to-game-mode"]),
        _ => return,
    };
    if let Err(error) = std::process::Command::new(program).args(args).spawn() {
        log::error!("{program} {args:?}: {error}");
    }
}

/// The next thing the dashboard should show for the shell
pub fn take_shell_request() -> Option<wlx_common::dash_interface::ShellRequest> {
    use wlx_common::dash_interface::ShellRequest;
    if POWER_MENU_REQUEST.swap(false, Ordering::Relaxed) {
        Some(ShellRequest::PowerMenu)
    } else if PAIRING_REQUEST.swap(false, Ordering::Relaxed) {
        Some(ShellRequest::Pairing)
    } else if CONTROLLER_PAIRING_REQUEST.swap(false, Ordering::Relaxed) {
        Some(ShellRequest::ControllerPairing)
    } else {
        None
    }
}

/// Steps the headset output volume and queues the toast showing it
pub(crate) fn step_volume(up: bool) {
    crate::headset_audio::step_output(up);
}

pub(crate) fn volume_feedback(percent: u32) {
    VOLUME_TOAST.store(percent + 1, Ordering::Relaxed);
}

/// Reads the headset's buttons: power (`pmic_pwrkey` on the Frame; the PICO 4's
/// `pm8941_pwrkey` is left to `powerkey`, which suspends and powers off) and volume
/// (`pmic_resin` on the Frame / `pm8941_resin` on the PICO 4 for up, `gpio-keys`
/// for down; repeats while held)
pub(crate) fn watch_keys() {
    let Ok(entries) = std::fs::read_dir("/sys/class/input") else {
        return;
    };
    for entry in entries.flatten() {
        let file = entry.file_name().to_string_lossy().into_owned();
        let Ok(name) = std::fs::read_to_string(entry.path().join("device/name")) else {
            continue;
        };
        if file.starts_with("event")
            && matches!(
                name.trim(),
                "pmic_pwrkey" | "pmic_resin" | "pm8941_resin" | "gpio-keys"
            )
        {
            watch_key_device(format!("/dev/input/{file}"));
        }
    }
}

pub(crate) fn watch_key_device(path: String) {
    std::thread::spawn(move || {
        use std::io::Read;
        let mut device = match std::fs::File::open(&path) {
            Ok(device) => device,
            Err(error) => {
                log::warn!("Power key {path}: {error}");
                return;
            }
        };
        // struct input_event on 64-bit: timeval (16), type (2), code (2), value (4)
        let mut event = [0u8; 24];
        while device.read_exact(&mut event).is_ok() {
            let kind = u16::from_ne_bytes([event[16], event[17]]);
            let code = u16::from_ne_bytes([event[18], event[19]]);
            let value = i32::from_ne_bytes([event[20], event[21], event[22], event[23]]);
            const EV_KEY: u16 = 1;
            const KEY_VOLUMEDOWN: u16 = 114;
            const KEY_VOLUMEUP: u16 = 115;
            const KEY_POWER: u16 = 116;
            if kind != EV_KEY {
                continue;
            }
            if matches!(code, KEY_VOLUMEDOWN | KEY_VOLUMEUP) {
                // Press and auto-repeat
                if value != 0 {
                    step_volume(code == KEY_VOLUMEUP);
                }
                continue;
            }
            if code != KEY_POWER {
                continue;
            }
            if value == 1 {
                POWER_KEY_HELD.store(false, Ordering::Relaxed);
                POWER_KEY_DOWN_MS
                    .store(START.elapsed().as_millis().max(1) as u64, Ordering::Relaxed);
            } else if value == 0 {
                // A release without a press seen here (the shell started while the key was down) does nothing
                let pressed = POWER_KEY_DOWN_MS.swap(0, Ordering::Relaxed) != 0;
                if !POWER_KEY_HELD.swap(false, Ordering::Relaxed) && pressed {
                    power_action("sleep");
                }
            }
        }
    });
}
