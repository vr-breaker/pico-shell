use wayvr_ipc::{
	packet_client::WvrProcessLaunchParams,
	packet_server::{WvrProcess, WvrProcessHandle, WvrWindow, WvrWindowHandle},
};

use crate::{
	DesktopBackend, XrBackend,
	config::GeneralConfig,
	connections::{ConnectionsCommand, ConnectionsState},
	desktop_finder::DesktopFinder,
};

#[derive(Clone)]
pub struct MonadoClient {
	pub id: i64,
	pub name: String,
	pub is_primary: bool,
	pub is_active: bool,
	pub is_visible: bool,
	pub is_focused: bool,
	pub is_overlay: bool,
	pub is_io_active: bool,
}

// see `wayvr/src/subsystem/monado_metrics/proto.rs` for documentation
#[derive(Debug)]
pub struct MonadoDumpSessionFrame {
	pub session_id: i64,
	pub frame_id: i64,
	pub predicted_frame_time_ns: u64,
	pub predicted_wake_up_time_ns: u64,
	pub predicted_gpu_done_time_ns: u64,
	pub predicted_display_time_ns: u64,
	pub predicted_display_period_ns: u64,
	pub display_time_ns: u64,
	pub when_predicted_ns: u64,
	pub when_wait_woke_ns: u64,
	pub when_begin_ns: u64,
	pub when_delivered_ns: u64,
	pub when_gpu_done_ns: u64,
	pub discarded: bool,
}

#[derive(Clone, Copy)]
pub enum DashPlayspaceTask {
	FixFloor,
	Recenter,
	Reset,
	SaveCenter,
	ResetCenter,
}

#[derive(Clone, Copy)]
pub enum DashBackendTask {
	ShowBindingsUI,
}

#[derive(Clone, Copy)]
pub struct InterfaceFeats {
	pub xr_backend: XrBackend,
	pub desktop_backend: DesktopBackend,
	pub monado: bool,
	pub passthru: bool,
	pub whisper: bool,
}

impl InterfaceFeats {
	pub fn default_for_backend(xr_backend: XrBackend) -> Self {
		Self {
			xr_backend,
			desktop_backend: DesktopBackend::Headless,
			monado: false,
			passthru: false,
			whisper: false,
		}
	}
}

/// One controller's charge, as the battery menu shows it.
#[derive(Clone, Copy)]
pub struct BatteryState {
	pub percent: u32,
	pub charging: bool,
}

/// The two controllers' charge; `None` when that controller is not reporting.
#[derive(Clone, Copy, Default)]
pub struct ControllerBattery {
	pub left: Option<BatteryState>,
	pub right: Option<BatteryState>,
}

/// One controller of the PICO 4, as the pairing menu names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControllerSide {
	Left,
	Right,
}

impl ControllerSide {
	pub const fn name(self) -> &'static str {
		match self {
			Self::Left => "left",
			Self::Right => "right",
		}
	}

	pub const fn title(self) -> &'static str {
		match self {
			Self::Left => "Left",
			Self::Right => "Right",
		}
	}

	pub const fn other(self) -> Self {
		match self {
			Self::Left => Self::Right,
			Self::Right => Self::Left,
		}
	}
}

/// What the controller pairing menu asks the backend to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControllerPairingAction {
	/// Listen for whichever controller is missing; both when none is connected.
	StartScan,
	Pair(ControllerSide),
	Unpair(ControllerSide),
	Stop,
}

/// The last thing the pairing worker reported, for the menu's status line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ControllerPairingMessage {
	#[default]
	None,
	Listening(ControllerSide),
	Paired(ControllerSide),
	Timeout(ControllerSide),
	PairFailed(ControllerSide),
	Unpairing(ControllerSide),
	Unpaired(ControllerSide),
	UnpairFailed(ControllerSide),
	BothConnected,
	Stopped,
	ConnectionClosed,
	Unavailable,
}

/// The controllers' binding state and the pairing in progress.
#[derive(Clone, Default)]
pub struct ControllerPairingState {
	/// The runtime's pairing socket answered; false on other hardware, or before it starts.
	pub available: bool,
	pub left_connected: bool,
	pub right_connected: bool,
	pub left_serial: Option<String>,
	pub right_serial: Option<String>,
	/// The controller the station is listening for, or `None`.
	pub pairing: Option<ControllerSide>,
	/// A scan for both controllers is running.
	pub scanning: bool,
	/// What the menu shows under the buttons.
	pub message: ControllerPairingMessage,
}

#[derive(Clone, Copy, Default)]
pub struct HmdStats {
	pub rotations_rad: f32, // total raw in radians
	pub session_time_ms: u64,
	pub ipd: f32,
}

/// The PICO 4's motorized lens range, in millimetres: `pico4-lens` refuses more.
pub const IPD_MIN_MM: f32 = 62.0;
pub const IPD_MAX_MM: f32 = 72.0;

/// A background service the Monado tab can manage through systemd (user units).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceStatus {
	/// Stable id used for its translations: `SERVICES.<ID>` and `SERVICES.<ID>_DESC`.
	pub id: &'static str,
	pub unit: String,
	/// systemd's `ActiveState`, for example "active", "inactive" or "failed".
	pub state: String,
	pub active: bool,
	/// The unit is enabled, so it starts with the shell (or the user session).
	pub enabled: bool,
	/// The unit file exists.
	pub installed: bool,
	/// TCP port the service listens on, or 0 when it has no network endpoint.
	pub port: u16,
	/// The headset's LAN address, without the port.
	pub address: String,
	/// The last start/stop/autostart error, cleared by a successful command.
	pub error: Option<String>,
}

/// A control for a managed service.
#[derive(Clone, Debug)]
pub enum ServiceCommand {
	Start(String),
	Stop(String),
	SetAutostart(String, bool),
}

/// Something the frame shell wants the dashboard to show
#[derive(Clone, Copy)]
pub enum ShellRequest {
	PowerMenu,
	/// A PC asks for its pairing PIN
	Pairing,
	/// No controller was connected at startup: open the controller pairing window and scan.
	ControllerPairing,
}

#[derive(Default)]
pub struct FloorStatus {
	pub remaining_seconds: Option<u32>,
	pub debug_visible: bool,
}

#[derive(Clone, Copy)]
pub struct AudioEndpoint {
	pub volume: f32,
	pub muted: bool,
}

#[derive(Clone, Copy, Default)]
pub struct HeadsetAudioState {
	pub output: Option<AudioEndpoint>,
	pub microphone: Option<AudioEndpoint>,
}

#[derive(Clone, Copy)]
pub enum AudioControl {
	OutputVolume(f32),
	OutputMute(bool),
	MicrophoneVolume(f32),
	MicrophoneMute(bool),
}

pub trait DashInterface<T> {
	fn headset_audio(&mut self, _data: &mut T) -> HeadsetAudioState {
		HeadsetAudioState::default()
	}
	fn headset_audio_control(&mut self, _data: &mut T, _control: AudioControl) {}

	fn floor_status(&mut self, _data: &mut T) -> FloorStatus {
		FloorStatus::default()
	}
	fn floor_detect(&mut self, _data: &mut T) {}
	fn floor_debug_set(&mut self, _data: &mut T, _visible: bool) {}

	/// Frame shell: the WiVRn client's state (change counter, lobby JSON, stream JSON), see `frame_shell.rs`
	fn wivrn_state(&mut self, _data: &mut T) -> Option<(u64, String, String)> {
		None
	}
	/// Frame shell: a command for the WiVRn client (`client-shell.h` lists them)
	fn wivrn_command(&mut self, _data: &mut T, _command: &str) {}
	/// Frame shell: start an application on a PC, connecting first if needed
	fn wivrn_launch(&mut self, _data: &mut T, _host: &str, _app_id: &str, _name: &str) {}
	/// Frame shell: "sleep", "restart_stack", "restart", "poweroff" or "steamvr"
	fn power_action(&mut self, _data: &mut T, _action: &str) {}
	fn shell_request(&mut self, _data: &mut T) -> Option<ShellRequest> {
		None
	}

	fn window_list(&mut self, data: &mut T) -> anyhow::Result<Vec<WvrWindow>>;
	fn window_set_visible(&mut self, data: &mut T, handle: WvrWindowHandle, visible: bool) -> anyhow::Result<()>;
	fn window_request_close(&mut self, data: &mut T, handle: WvrWindowHandle) -> anyhow::Result<()>;
	fn process_get(&mut self, data: &mut T, handle: WvrProcessHandle) -> Option<WvrProcess>;
	fn process_launch(
		&mut self,
		data: &mut T,
		auto_start: bool,
		params: WvrProcessLaunchParams,
	) -> anyhow::Result<WvrProcessHandle>;
	fn process_list(&mut self, data: &mut T) -> anyhow::Result<Vec<WvrProcess>>;
	fn process_terminate(&mut self, data: &mut T, handle: WvrProcessHandle) -> anyhow::Result<()>;
	fn monado_client_list(&mut self, data: &mut T, filtered: bool) -> anyhow::Result<Vec<MonadoClient>>;
	fn monado_client_focus(&mut self, data: &mut T, client_id: i64) -> anyhow::Result<()>;
	/// Terminate the process behind a Monado client, with SIGTERM, or SIGKILL when `kill` is set.
	fn monado_client_terminate(&mut self, data: &mut T, client_id: i64, kill: bool) -> anyhow::Result<()>;
	fn monado_brightness_get(&mut self, data: &mut T) -> Option<f32>;
	fn monado_brightness_set(&mut self, data: &mut T, brightness: f32) -> Option<()>;
	/// Move the headset's lenses to this interpupillary distance, in millimetres.
	/// Asynchronous: `hmd_stats().ipd` reports the position once the motor stops.
	fn ipd_set(&mut self, data: &mut T, mm: f32) -> anyhow::Result<()>;
	/// The panel refresh rates the runtime offers, in Hz, ascending. Empty when
	/// the runtime has no XR_FB_display_refresh_rate.
	fn display_refresh_rates(&mut self, _data: &mut T) -> Vec<f32> {
		Vec::new()
	}
	/// The display refresh rate currently applied, in Hz.
	fn display_refresh_rate(&mut self, _data: &mut T) -> Option<f32> {
		None
	}
	/// The left and right controllers' charge, for the battery menu.
	fn controller_battery(&mut self, _data: &mut T) -> ControllerBattery {
		ControllerBattery::default()
	}
	/// The controllers' binding state and the pairing in progress.
	fn controller_pairing(&mut self, _data: &mut T) -> ControllerPairingState {
		ControllerPairingState::default()
	}
	/// Pair, unpair or stop scanning for a controller.
	fn controller_pairing_action(&mut self, _data: &mut T, _action: ControllerPairingAction) {}
	/// Ask the runtime for another display refresh rate. Applied by the render
	/// thread, so the menu keeps showing the current rate until it takes effect.
	fn display_refresh_rate_set(&mut self, _data: &mut T, _rate_hz: f32) {}
	/// The cached Wi-Fi and Bluetooth state (refreshed in the background).
	fn connections_state(&mut self, data: &mut T) -> ConnectionsState;
	/// Post a Wi-Fi or Bluetooth command to the background worker.
	fn connections_command(&mut self, data: &mut T, command: ConnectionsCommand) -> anyhow::Result<()>;
	/// The managed background services and their cached systemd state.
	fn services_list(&mut self, _data: &mut T) -> Vec<ServiceStatus> {
		Vec::new()
	}
	/// Start, stop or enable/disable autostart for a managed service.
	fn service_command(&mut self, _data: &mut T, _command: ServiceCommand) -> anyhow::Result<()> {
		Ok(())
	}
	/// Whether the WiVRn client connects to a PC automatically on startup, or `None` when this backend
	/// does not manage it. Frame Shell and WayVR run either way.
	fn wivrn_autostart(&mut self, _data: &mut T) -> Option<bool> {
		None
	}
	/// Enable or disable the WiVRn client's automatic PC connection on the next start.
	fn set_wivrn_autostart(&mut self, _data: &mut T, _enabled: bool) -> anyhow::Result<()> {
		Ok(())
	}
	fn monado_metrics_set_enabled(&mut self, data: &mut T, enabled: bool) -> bool;
	fn monado_metrics_dump_session_frames(&mut self, data: &mut T) -> Vec<MonadoDumpSessionFrame>;
	fn playspace_task(&mut self, data: &mut T, task: DashPlayspaceTask) -> anyhow::Result<()>;
	fn backend_task(&mut self, data: &mut T, task: DashBackendTask) -> anyhow::Result<()>;
	fn desktop_finder<'a>(&'a mut self, data: &'a mut T) -> &'a mut DesktopFinder;
	fn general_config<'a>(&'a mut self, data: &'a mut T) -> &'a mut GeneralConfig;
	fn config_changed(&mut self, data: &mut T, kind: ConfigChangeKind);
	fn restart(&mut self, data: &mut T);
	fn close(&mut self, data: &mut T);
	fn toggle_dashboard(&mut self, data: &mut T);
	fn get_feats(&mut self, data: &mut T) -> InterfaceFeats;
	fn hmd_stats(&mut self, data: &mut T) -> HmdStats;
	fn enumerate_vulkan_devices(&mut self, data: &mut T) -> anyhow::Result<Vec<String>>;
}

#[derive(Default, Clone, Copy)]
pub enum ConfigChangeKind {
	OverlayConfig,
	EnvironmentBlend,
	WguiColorPaletteChange,
	WvrServerConfig,
	/// The Frame Shell camera background changed: tell the client to start or stop the room view
	CameraBackground,
	/// Frame Shell's external-network block changed: apply or remove the system-wide firewall rule
	NetworkPrivacy,
	/// The panel refresh rate was picked in the Monado tab: apply and save it
	DisplayRefreshRate,
	/// Marks the config for saving but doesn't notify any components
	#[default]
	Other,
}

pub type BoxDashInterface<T> = Box<dyn DashInterface<T>>;
