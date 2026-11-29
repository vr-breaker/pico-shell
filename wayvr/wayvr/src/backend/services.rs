//! Background services for the Monado tab.
//!
//! A worker thread runs `systemctl --user`, so starting or stopping a service
//! never blocks a frame. The UI reads a cached snapshot and posts commands;
//! like the network worker, refreshing stops while nothing shows the tab.

use std::{
    collections::HashMap,
    process::Command,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use wlx_common::dash_interface::{ServiceCommand, ServiceStatus};

struct ServiceDef {
    id: &'static str,
    unit: &'static str,
    /// TCP port its web interface listens on, or 0 for a service without one.
    port: u16,
}

/// The services the Monado tab manages. Add a unit here to make it manageable;
/// its name and description come from `SERVICES.<ID>` and `SERVICES.<ID>_DESC`.
const SERVICES: &[ServiceDef] = &[
    ServiceDef {
        id: "beat_saber_songs",
        unit: "beat-saber-songs.service",
        port: 8099,
    },
    ServiceDef {
        id: "floor_estimate",
        unit: "frame-floor-estimate.service",
        port: 0,
    },
];

const REFRESH: Duration = Duration::from_secs(2);
const ACTIVE_FOR: u64 = 10_000; // ms after the last read

static STATE: OnceLock<Mutex<Vec<ServiceStatus>>> = OnceLock::new();
static SENDER: OnceLock<Mutex<mpsc::Sender<ServiceCommand>>> = OnceLock::new();
static LAST_ACCESS: AtomicU64 = AtomicU64::new(0);

pub fn state() -> Vec<ServiceStatus> {
    LAST_ACCESS.store(now_ms(), Ordering::Relaxed);
    ensure_worker();
    STATE
        .get()
        .and_then(|state| state.lock().ok().map(|state| state.clone()))
        .unwrap_or_default()
}

pub fn command(command: ServiceCommand) -> anyhow::Result<()> {
    let id = match &command {
        ServiceCommand::Start(id) | ServiceCommand::Stop(id) => id,
        ServiceCommand::SetAutostart(id, _) => id,
    };
    if !SERVICES.iter().any(|service| service.id == id.as_str()) {
        anyhow::bail!("Unknown service: {id}");
    }

    ensure_worker();
    let sender = SENDER
        .get()
        .ok_or_else(|| anyhow::anyhow!("the service worker is gone"))?;
    sender
        .lock()
        .map_err(|_| anyhow::anyhow!("the service worker is gone"))?
        .send(command)
        .map_err(|_| anyhow::anyhow!("the service worker is gone"))
}

/// Whether Frame Shell asks the WiVRn client to connect to a PC on startup.
/// `None` when this is not the headset shell (no Frame Shell install under HOME).
pub fn wivrn_autostart() -> Option<bool> {
    let path = wivrn_autostart_path()?;
    Some(
        std::fs::read_to_string(path)
            .map(|value| value.trim() != "0")
            .unwrap_or(true),
    )
}

/// Write the startup choice. Frame Shell and WayVR still start; only the WiVRn
/// client's automatic connection to a PC is skipped on the next start.
pub fn set_wivrn_autostart(enabled: bool) -> anyhow::Result<()> {
    let path =
        wivrn_autostart_path().ok_or_else(|| anyhow::anyhow!("Frame Shell is not installed"))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&path, if enabled { "1\n" } else { "0\n" })?;
    Ok(())
}

fn wivrn_autostart_path() -> Option<std::path::PathBuf> {
    let home = std::path::PathBuf::from(std::env::var_os("HOME")?);
    if !home.join(".local/share/frame-shell").is_dir() {
        return None;
    }
    Some(home.join(".config/frame-shell/wivrn-autostart"))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

fn ensure_worker() {
    if SENDER.get().is_some() {
        return;
    }

    // The first read happens while the tab mounts: fill the list once so it does
    // not appear empty for a poll interval.
    let first = refresh(&HashMap::new());
    let state = STATE.get_or_init(|| Mutex::new(Vec::new()));
    if let Ok(mut state) = state.lock() {
        *state = first;
    }

    SENDER.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("frame services".into())
            .spawn(move || worker(rx))
            .expect("spawn the services worker");
        Mutex::new(tx)
    });
}

fn worker(rx: mpsc::Receiver<ServiceCommand>) {
    let mut errors: HashMap<String, String> = HashMap::new();

    loop {
        let command = match rx.recv_timeout(REFRESH) {
            Ok(command) => Some(command),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };

        // Nothing is showing the list: leave systemd alone.
        if command.is_none()
            && now_ms().saturating_sub(LAST_ACCESS.load(Ordering::Relaxed)) > ACTIVE_FOR
        {
            continue;
        }

        if let Some(command) = command {
            let id = match &command {
                ServiceCommand::Start(id) | ServiceCommand::Stop(id) => id.clone(),
                ServiceCommand::SetAutostart(id, _) => id.clone(),
            };
            log::info!("Services worker: {command:?}");
            match run_command(&command) {
                Ok(()) => {
                    errors.remove(&id);
                }
                Err(error) => {
                    log::warn!("Services worker: {command:?} failed: {error}");
                    errors.insert(id, error);
                }
            }
        }

        let snapshot = refresh(&errors);
        if let Some(state) = STATE.get()
            && let Ok(mut state) = state.lock()
        {
            *state = snapshot;
        }
    }
}

fn run_command(command: &ServiceCommand) -> Result<(), String> {
    let (id, action) = match command {
        ServiceCommand::Start(id) => (id, "start"),
        ServiceCommand::Stop(id) => (id, "stop"),
        ServiceCommand::SetAutostart(id, true) => (id, "enable"),
        ServiceCommand::SetAutostart(id, false) => (id, "disable"),
    };
    let Some(service) = SERVICES.iter().find(|service| service.id == id.as_str()) else {
        return Err(format!("Unknown service: {id}"));
    };

    let output = Command::new("systemctl")
        .args(["--user", "--no-pager", action, service.unit])
        .output()
        .map_err(|error| format!("systemctl: {error}"))?;
    if output.status.success() {
        return Ok(());
    }

    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    Err(format!(
        "systemctl {action} {}: {}{}",
        service.unit,
        stdout.trim(),
        stderr.trim()
    ))
}

fn refresh(errors: &HashMap<String, String>) -> Vec<ServiceStatus> {
    let address = local_address();
    SERVICES
        .iter()
        .map(|service| {
            let (load_state, state, unit_file_state) = show_unit(service.unit);
            let installed = load_state != "not-found";
            ServiceStatus {
                id: service.id,
                unit: service.unit.to_owned(),
                active: matches!(state.as_str(), "active" | "activating" | "reloading"),
                state,
                enabled: unit_file_state.starts_with("enabled"),
                installed,
                port: service.port,
                address: address.clone(),
                error: errors.get(service.id).cloned(),
            }
        })
        .collect()
}

/// `systemctl show` for one user unit: (LoadState, ActiveState, UnitFileState).
fn show_unit(unit: &str) -> (String, String, String) {
    let output = Command::new("systemctl")
        .args([
            "--user",
            "--no-pager",
            "show",
            unit,
            "--property=LoadState,ActiveState,UnitFileState",
        ])
        .output();

    let mut load = String::new();
    let mut active = String::new();
    let mut file = String::new();

    if let Ok(output) = output {
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            match key {
                "LoadState" => load = value.trim().to_owned(),
                "ActiveState" => active = value.trim().to_owned(),
                "UnitFileState" => file = value.trim().to_owned(),
                _ => {}
            }
        }
    }

    if load.is_empty() {
        load = "not-found".into();
    }
    if active.is_empty() {
        active = "inactive".into();
    }
    (load, active, file)
}

/// The headset's LAN address; the first wireless or wired global address, not a
/// container or virtual interface.
fn local_address() -> String {
    let Ok(output) = Command::new("ip")
        .args(["-o", "-4", "addr", "show", "scope", "global"])
        .output()
    else {
        return "127.0.0.1".into();
    };

    let text = String::from_utf8_lossy(&output.stdout);
    let mut fallback = None;
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let _index = fields.next();
        let Some(iface) = fields.next() else { continue };
        let Some(pos) = line.find("inet ") else {
            continue;
        };
        let Some(address) = line[pos + 5..].split_whitespace().next() else {
            continue;
        };
        let address = address.split('/').next().unwrap_or(address).to_owned();
        if address.starts_with("169.254.") {
            continue;
        }
        if ["wl", "wlan", "en", "eth"]
            .iter()
            .any(|prefix| iface.starts_with(prefix))
        {
            return address;
        }
        fallback.get_or_insert(address);
    }
    fallback.unwrap_or_else(|| "127.0.0.1".into())
}
