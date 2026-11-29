//! Wi-Fi and Bluetooth state for the shell's Connections tab.
//!
//! The shell talks to NetworkManager and BlueZ through `nmcli` and
//! `bluetoothctl` on a worker thread (see wayvr's `backend::network`), so these
//! are plain data types that both sides share.

/// One visible Wi-Fi network.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WifiNetwork {
	pub ssid: String,
	/// 0-100, from NetworkManager.
	pub signal: u8,
	/// NetworkManager's security words, empty for an open network.
	pub security: String,
	pub connected: bool,
	/// A connection profile with this name (or SSID) is saved.
	pub saved: bool,
}

impl WifiNetwork {
	pub fn is_open(&self) -> bool {
		self.security.trim().is_empty()
	}
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WifiState {
	pub available: bool,
	pub enabled: bool,
	pub device: String,
	pub connected_ssid: Option<String>,
	pub networks: Vec<WifiNetwork>,
	pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BluetoothDevice {
	pub address: String,
	pub name: String,
	pub paired: bool,
	pub connected: bool,
	pub trusted: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BluetoothState {
	pub available: bool,
	pub powered: bool,
	pub scanning: bool,
	pub adapter: String,
	pub name: String,
	pub devices: Vec<BluetoothDevice>,
	pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConnectionsState {
	pub wifi: WifiState,
	pub bluetooth: BluetoothState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectionsCommand {
	WifiScan,
	WifiSetEnabled(bool),
	WifiConnect { ssid: String, password: Option<String> },
	WifiDisconnect,
	WifiForget(String),
	BluetoothSetPowered(bool),
	BluetoothScan,
	BluetoothPair(String),
	BluetoothConnect(String),
	BluetoothDisconnect(String),
	BluetoothForget(String),
}
