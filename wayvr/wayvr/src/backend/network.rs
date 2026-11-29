//! Wi-Fi and Bluetooth through NetworkManager and BlueZ.
//!
//! A worker thread runs `nmcli` and `bluetoothctl`; the UI only reads a cached
//! snapshot (`state`) and posts commands, so a scan or a connect never blocks a
//! frame. The polkit rule in `/etc/polkit-1/rules.d/50-pico4-network.rules`
//! lets the session user manage both.

use std::{
    collections::{HashMap, HashSet},
    process::Command,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc, Mutex, OnceLock,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use wlx_common::connections::{
    BluetoothDevice, BluetoothState, ConnectionsCommand, ConnectionsState, WifiNetwork, WifiState,
};

static STATE: OnceLock<Mutex<ConnectionsState>> = OnceLock::new();
static SENDER: OnceLock<Mutex<mpsc::Sender<ConnectionsCommand>>> = OnceLock::new();
/// When the tab last read the state; the worker stops refreshing once it is closed.
static LAST_ACCESS: AtomicU64 = AtomicU64::new(0);

const REFRESH: Duration = Duration::from_secs(3);
const ACTIVE_FOR: u64 = 10_000; // ms after the last read

pub fn state() -> ConnectionsState {
    LAST_ACCESS.store(now_ms(), Ordering::Relaxed);
    ensure_worker();
    STATE
        .get()
        .map(|state| state.lock().map(|state| state.clone()).unwrap_or_default())
        .unwrap_or_default()
}

pub fn command(command: ConnectionsCommand) -> anyhow::Result<()> {
    ensure_worker();
    let sender = SENDER
        .get()
        .ok_or_else(|| anyhow::anyhow!("the network worker is gone"))?;
    sender
        .lock()
        .map_err(|_| anyhow::anyhow!("the network worker is gone"))?
        .send(command)
        .map_err(|_| anyhow::anyhow!("the network worker is gone"))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

fn ensure_worker() {
    STATE.get_or_init(|| Mutex::new(ConnectionsState::default()));
    SENDER.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("PICO 4 network".into())
            .spawn(move || worker(rx))
            .expect("spawn the network worker");
        Mutex::new(tx)
    });
}

fn worker(rx: mpsc::Receiver<ConnectionsCommand>) {
    let mut wifi_error = None;
    let mut bt_error = None;

    publish(&mut wifi_error, &mut bt_error);

    loop {
        let command = match rx.recv_timeout(REFRESH) {
            Ok(command) => Some(command),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };

        // Nothing is showing the state: leave nmcli and bluetoothctl alone.
        if command.is_none() && now_ms().saturating_sub(LAST_ACCESS.load(Ordering::Relaxed)) > ACTIVE_FOR {
            continue;
        }

        if let Some(command) = command {
            log::info!("Connections worker: {command:?}");
            let bluetooth = matches!(
                command,
                ConnectionsCommand::BluetoothSetPowered(_)
                    | ConnectionsCommand::BluetoothScan
                    | ConnectionsCommand::BluetoothPair(_)
                    | ConnectionsCommand::BluetoothConnect(_)
                    | ConnectionsCommand::BluetoothDisconnect(_)
                    | ConnectionsCommand::BluetoothForget(_)
            );
            let result = run_command(&command);
            if let Err(error) = &result {
                log::warn!("Connections worker: {command:?} failed: {error}");
            }
            let slot = if bluetooth { &mut bt_error } else { &mut wifi_error };
            *slot = result.err();
        }

        publish(&mut wifi_error, &mut bt_error);
    }
}

fn publish(wifi_error: &mut Option<String>, bt_error: &mut Option<String>) {
    let mut state = refresh();
    if let Some(error) = wifi_error {
        state.wifi.error = Some(error.clone());
    }
    if let Some(error) = bt_error {
        state.bluetooth.error = Some(error.clone());
    }
    if let Some(cached) = STATE.get() {
        if let Ok(mut cached) = cached.lock() {
            *cached = state;
        }
    }
}

fn run_command(command: &ConnectionsCommand) -> Result<(), String> {
    match command {
        ConnectionsCommand::WifiScan => {
            run_for("nmcli", &["device", "wifi", "rescan"], 15)?;
            // The scan takes a moment; the next refresh sees its results.
            std::thread::sleep(Duration::from_secs(2));
            Ok(())
        }
        ConnectionsCommand::WifiSetEnabled(enabled) => {
            run_for("nmcli", &["radio", "wifi", if *enabled { "on" } else { "off" }], 15)?;
            Ok(())
        }
        ConnectionsCommand::WifiConnect { ssid, password } => {
            if let Some(password) = password {
                run_for(
                    "nmcli",
                    &["device", "wifi", "connect", ssid, "password", password],
                    60,
                )?;
            } else if run_for("nmcli", &["connection", "up", "id", ssid], 60).is_err() {
                // Not saved (or the saved profile is gone): an open network.
                run_for("nmcli", &["device", "wifi", "connect", ssid], 60)?;
            }
            Ok(())
        }
        ConnectionsCommand::WifiDisconnect => {
            let device = wifi_device().ok_or_else(|| "no Wi-Fi device".to_owned())?;
            run_for("nmcli", &["device", "disconnect", &device], 20)?;
            Ok(())
        }
        ConnectionsCommand::WifiForget(name) => {
            run_for("nmcli", &["connection", "delete", name], 20)?;
            Ok(())
        }
        ConnectionsCommand::BluetoothSetPowered(enabled) => {
            run_for("bluetoothctl", &["power", if *enabled { "on" } else { "off" }], 10)?;
            Ok(())
        }
        ConnectionsCommand::BluetoothScan => {
            set_scanning(true);
            // bluetoothctl's own --timeout bounds the scan; `timeout` is a safety net.
            let result = run_for("bluetoothctl", &["--timeout", "8", "scan", "on"], 12);
            set_scanning(false);
            result?;
            Ok(())
        }
        ConnectionsCommand::BluetoothPair(address) => {
            run_for(
                "bluetoothctl",
                &["--timeout", "20", "--agent", "NoInputNoOutput", "pair", address],
                25,
            )?;
            let _ = run_for("bluetoothctl", &["--timeout", "5", "trust", address], 10);
            // Do not connect here: some devices wait in connect for minutes, which
            // would block every later command. The row's Connect button does that.
            Ok(())
        }
        ConnectionsCommand::BluetoothConnect(address) => {
            run_for("bluetoothctl", &["--timeout", "10", "connect", address], 12)?;
            Ok(())
        }
        ConnectionsCommand::BluetoothDisconnect(address) => {
            run_for("bluetoothctl", &["--timeout", "5", "disconnect", address], 10)?;
            Ok(())
        }
        ConnectionsCommand::BluetoothForget(address) => {
            run_for("bluetoothctl", &["--timeout", "5", "remove", address], 10)?;
            Ok(())
        }
    }
}

fn set_scanning(scanning: bool) {
    if let Some(state) = STATE.get()
        && let Ok(mut state) = state.lock()
    {
        state.bluetooth.scanning = scanning;
    }
}

fn wifi_device() -> Option<String> {
    let out = run("nmcli", &["-t", "-f", "DEVICE,TYPE", "device", "status"]).ok()?;
    out.lines().find_map(|line| {
        let fields = split_terse(line);
        (fields.len() >= 2 && fields[1] == "wifi").then(|| fields[0].clone())
    })
}

fn refresh() -> ConnectionsState {
    ConnectionsState {
        wifi: refresh_wifi(),
        bluetooth: refresh_bluetooth(),
    }
}

fn refresh_wifi() -> WifiState {
    let mut state = WifiState::default();

    let device_status = match run("nmcli", &["-t", "-f", "DEVICE,TYPE,STATE", "device", "status"]) {
        Ok(out) => out,
        Err(e) => {
            state.error = Some(e);
            return state;
        }
    };

    for line in device_status.lines() {
        let fields = split_terse(line);
        if fields.len() >= 3 && fields[1] == "wifi" {
            state.available = true;
            state.device = fields[0].clone();
            break;
        }
    }
    if !state.available {
        return state;
    }

    state.enabled = run("nmcli", &["radio", "wifi"])
        .map(|out| out.trim() == "enabled")
        .unwrap_or(false);

    let saved: HashSet<String> = run("nmcli", &["-t", "-f", "NAME,TYPE", "connection", "show"])
        .map(|out| {
            out.lines()
                .filter_map(|line| {
                    let fields = split_terse(line);
                    (fields.len() >= 2 && fields[1] == "802-11-wireless")
                        .then(|| fields[0].clone())
                })
                .collect()
        })
        .unwrap_or_default();

    let list = match run(
        "nmcli",
        &[
            "-t",
            "-f",
            "IN-USE,SSID,SIGNAL,SECURITY",
            "device",
            "wifi",
            "list",
            "--rescan",
            "no",
        ],
    ) {
        Ok(list) => list,
        Err(e) => {
            if state.enabled {
                state.error = Some(e);
            }
            return state;
        }
    };

    let mut by_ssid: HashMap<String, WifiNetwork> = HashMap::new();
    for line in list.lines() {
        let fields = split_terse(line);
        if fields.len() < 4 {
            continue;
        }
        let ssid = fields[1].trim();
        if ssid.is_empty() {
            continue; // hidden network
        }
        let network = WifiNetwork {
            ssid: ssid.to_owned(),
            signal: fields[2].trim().parse().unwrap_or(0),
            security: fields[3].clone(),
            connected: fields[0].trim() == "*",
            saved: saved.contains(ssid),
        };
        by_ssid
            .entry(network.ssid.clone())
            .and_modify(|old| {
                old.connected |= network.connected;
                if network.signal > old.signal {
                    old.signal = network.signal;
                    old.security = network.security.clone();
                }
            })
            .or_insert(network);
    }

    let mut networks: Vec<_> = by_ssid.into_values().collect();
    networks.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then_with(|| b.saved.cmp(&a.saved))
            .then_with(|| a.ssid.to_lowercase().cmp(&b.ssid.to_lowercase()))
    });
    state.connected_ssid = networks
        .iter()
        .find(|network| network.connected)
        .map(|network| network.ssid.clone());
    state.networks = networks;
    state
}

fn refresh_bluetooth() -> BluetoothState {
    let mut state = BluetoothState::default();

    let show = match run("bluetoothctl", &["show"]) {
        Ok(show) => show,
        Err(e) => {
            state.error = Some(e);
            return state;
        }
    };

    state.available = show.lines().any(|line| line.trim_start().starts_with("Controller "));
    if !state.available {
        return state;
    }

    for line in show.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("Powered:") {
            state.powered = value.trim() == "yes";
        } else if let Some(value) = line.strip_prefix("Discovering:") {
            state.scanning = value.trim() == "yes";
        } else if let Some(value) = line.strip_prefix("Name:") {
            state.name = value.trim().to_owned();
        } else if let Some(value) = line.strip_prefix("Controller ") {
            state.adapter = value.split_whitespace().next().unwrap_or("").to_owned();
        }
    }
    if !state.powered {
        return state;
    }

    let all = parse_bluetooth_devices(&run("bluetoothctl", &["devices"]).unwrap_or_default());
    let paired = parse_bluetooth_devices(
        &run("bluetoothctl", &["devices", "Paired"]).unwrap_or_default(),
    );
    let connected = parse_bluetooth_devices(
        &run("bluetoothctl", &["devices", "Connected"]).unwrap_or_default(),
    );
    let trusted = parse_bluetooth_devices(
        &run("bluetoothctl", &["devices", "Trusted"]).unwrap_or_default(),
    );

    let paired: HashSet<String> = paired.into_iter().map(|(address, _)| address).collect();
    let connected: HashSet<String> = connected.into_iter().map(|(address, _)| address).collect();
    let trusted: HashSet<String> = trusted.into_iter().map(|(address, _)| address).collect();

    let mut by_address: HashMap<String, BluetoothDevice> = HashMap::new();
    for (address, name) in all {
        by_address.insert(
            address.clone(),
            BluetoothDevice {
                address: address.clone(),
                name,
                paired: paired.contains(&address),
                connected: connected.contains(&address),
                trusted: trusted.contains(&address),
            },
        );
    }
    // A paired or connected device can be missing from `devices` right after a scan.
    for address in paired.iter().chain(connected.iter()).chain(trusted.iter()) {
        by_address.entry(address.clone()).or_insert_with(|| BluetoothDevice {
            address: address.clone(),
            name: String::new(),
            paired: paired.contains(address),
            connected: connected.contains(address),
            trusted: trusted.contains(address),
        });
    }

    let mut devices: Vec<_> = by_address.into_values().collect();
    for device in &mut devices {
        if device.name.is_empty() {
            device.name = device.address.clone();
        }
    }
    devices.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then_with(|| b.paired.cmp(&a.paired))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    state.devices = devices;
    state
}

fn parse_bluetooth_devices(out: &str) -> Vec<(String, String)> {
    out.lines()
        .filter_map(|line| {
            let rest = line.trim().strip_prefix("Device ")?;
            let (address, name) = rest.split_once(' ').unwrap_or((rest, ""));
            Some((address.to_owned(), name.trim().to_owned()))
        })
        .collect()
}

fn run(program: &str, args: &[&str]) -> Result<String, String> {
    run_for(program, args, 20)
}

fn run_for(program: &str, args: &[&str], seconds: u32) -> Result<String, String> {
    let output = Command::new("/usr/bin/timeout")
        .arg(seconds.to_string())
        .arg(program)
        .args(args)
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| format!("{program}: {e}"))?;
    if output.status.code() == Some(124) {
        return Err(format!("{program} timed out after {seconds} s"));
    }
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let message = if stderr.trim().is_empty() {
            stdout.trim()
        } else {
            stderr.trim()
        };
        return Err(if message.is_empty() {
            format!("{program} exited with {}", output.status)
        } else {
            message.to_owned()
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Split nmcli's terse output on unescaped colons and unescape `\:` and `\\`.
fn split_terse(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut field = String::new();
    let mut escaped = false;
    for c in line.chars() {
        if escaped {
            field.push(c);
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == ':' {
            fields.push(std::mem::take(&mut field));
        } else {
            field.push(c);
        }
    }
    fields.push(field);
    fields
}
