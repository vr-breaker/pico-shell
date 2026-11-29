use std::{collections::HashMap, rc::Rc, sync::Arc};

use chrono::Offset;
use idmap::IdMap;
use serde::{Deserialize, Serialize};
use strum::{AsRefStr, EnumProperty, EnumString, VariantArray, VariantNames};
use wayvr_ipc::packet_client::{WvrPinLaunchParams, WvrProcessLaunchParams};
use wgui::drawing::{self, HsvColor};

use crate::{
	astr_containers::{AStrMap, AStrSet},
	locale::{self},
	overlays::{BackendAttribValue, ToastDisplayMethod, ToastTopic},
	windowing::OverlayWindowState,
};

pub type PwTokenMap = AStrMap<String>;
pub type SerializedWindowStates = HashMap<Arc<str>, OverlayWindowState>;

#[derive(Default, Clone, Copy, Serialize, Deserialize, AsRefStr, EnumString, EnumProperty, VariantArray)]
pub enum CaptureMethod {
	#[default]
	#[serde(alias = "auto")]
	#[strum(props(Translation = "APP_SETTINGS.OPTION.AUTO", Tooltip = "APP_SETTINGS.OPTION.AUTO_HELP"))]
	Auto,

	#[serde(alias = "pipewire")]
	#[strum(props(Text = "PipeWire GPU", Tooltip = "APP_SETTINGS.OPTION.PIPEWIRE_HELP"))]
	PipeWire,

	#[strum(props(
		Text = "ScreenCopy GPU",
		Tooltip = "APP_SETTINGS.OPTION.SCREENCOPY_GPU_HELP",
		Desktop = "Wayland"
	))]
	ScreenCopyGpu,

	#[serde(alias = "pw-fallback")]
	#[strum(props(Text = "PipeWire CPU", Tooltip = "APP_SETTINGS.OPTION.PW_FALLBACK_HELP"))]
	PipeWireCpu,

	#[serde(alias = "screencopy")]
	#[strum(props(
		Text = "ScreenCopy CPU",
		Tooltip = "APP_SETTINGS.OPTION.SCREENCOPY_HELP",
		Desktop = "Wayland"
	))]
	ScreenCopyCpu,
}

#[derive(Default, Clone, Copy, Serialize, Deserialize, AsRefStr, EnumString, EnumProperty, VariantArray)]
pub enum InputEmulationMethod {
	#[default]
	#[strum(props(
		Translation = "APP_SETTINGS.OPTION.UINPUT",
		Tooltip = "APP_SETTINGS.OPTION.UINPUT_HELP"
	))]
	Uinput,

	#[strum(props(
		Translation = "APP_SETTINGS.OPTION.WL_VIRTUAL",
		Tooltip = "APP_SETTINGS.OPTION.WL_VIRTUAL_HELP",
		Desktop = "Wayland"
	))]
	WlVirtual,

	#[strum(props(
		Translation = "APP_SETTINGS.OPTION.NONE",
		Tooltip = "APP_SETTINGS.OPTION.NONE_INPUT_HELP"
	))]
	None,
}

/// Video size for a recording. Heights are multiples of 16 (plus a 2 % 16:9
/// crop) because the Qualcomm Venus H.264 encoder rejects heights that are
/// not macroblock aligned.
#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, AsRefStr, EnumString, EnumProperty, VariantArray)]
pub enum CaptureResolution {
	#[serde(rename = "720p")]
	#[strum(props(Translation = "APP_SETTINGS.OPTION.RES_720P"))]
	P720,

	#[default]
	#[serde(rename = "1080p")]
	#[strum(props(Translation = "APP_SETTINGS.OPTION.RES_1080P"))]
	P1080,

	#[serde(rename = "1440p")]
	#[strum(props(Translation = "APP_SETTINGS.OPTION.RES_1440P"))]
	P1440,
}

impl CaptureResolution {
	/// Encoded size. 720p and 1080p keep 16-pixel row alignment (720p is the
	/// usual 1280x720 content in a 1280x736 frame), which Venus requires.
	pub const fn size(self) -> (u32, u32) {
		match self {
			Self::P720 => (1280, 736),
			Self::P1080 => (1920, 1088),
			Self::P1440 => (2560, 1440),
		}
	}
}

/// Maximum recording length. Stored in the shell's general config and sent to
/// the client with the other capture settings.
#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, AsRefStr, EnumString, EnumProperty, VariantArray)]
pub enum CaptureMaxDuration {
	#[default]
	#[serde(rename = "unlimited")]
	#[strum(props(Translation = "APP_SETTINGS.OPTION.DURATION_UNLIMITED"))]
	Unlimited,

	#[serde(rename = "5m")]
	#[strum(props(Translation = "APP_SETTINGS.OPTION.DURATION_5M"))]
	FiveMinutes,

	#[serde(rename = "15m")]
	#[strum(props(Translation = "APP_SETTINGS.OPTION.DURATION_15M"))]
	FifteenMinutes,

	#[serde(rename = "30m")]
	#[strum(props(Translation = "APP_SETTINGS.OPTION.DURATION_30M"))]
	ThirtyMinutes,

	#[serde(rename = "60m")]
	#[strum(props(Translation = "APP_SETTINGS.OPTION.DURATION_60M"))]
	SixtyMinutes,
}

impl CaptureMaxDuration {
	/// Seconds, or 0 for unlimited.
	pub const fn seconds(self) -> u64 {
		match self {
			Self::Unlimited => 0,
			Self::FiveMinutes => 5 * 60,
			Self::FifteenMinutes => 15 * 60,
			Self::ThirtyMinutes => 30 * 60,
			Self::SixtyMinutes => 60 * 60,
		}
	}
}

/// Recording frame rate. 30 is the default and the rate the compositor
/// readback is throttled to; 24 and 60 are selectable for the encoder.
#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, AsRefStr, EnumString, EnumProperty, VariantArray)]
pub enum CaptureFps {
	#[serde(rename = "24")]
	#[strum(props(Translation = "APP_SETTINGS.OPTION.FPS_24"))]
	Fps24,

	#[default]
	#[serde(rename = "30")]
	#[strum(props(Translation = "APP_SETTINGS.OPTION.FPS_30"))]
	Fps30,

	#[serde(rename = "60")]
	#[strum(props(Translation = "APP_SETTINGS.OPTION.FPS_60"))]
	Fps60,
}

impl CaptureFps {
	pub const fn value(self) -> u32 {
		match self {
			Self::Fps24 => 24,
			Self::Fps30 => 30,
			Self::Fps60 => 60,
		}
	}
}

#[derive(Default, Clone, Copy, Serialize, Deserialize, AsRefStr, EnumString, EnumProperty, VariantArray)]
pub enum InputCaptureMethod {
	#[strum(props(Tooltip = "APP_SETTINGS.OPTION.EVDEV_HELP"))]
	Evdev,

	#[default]
	#[strum(props(
		Translation = "APP_SETTINGS.OPTION.NONE",
		Tooltip = "APP_SETTINGS.OPTION.NONE_INPUT_CAPTURE_HELP"
	))]
	None,
}

#[derive(Default, Clone, Copy, Serialize, Deserialize, AsRefStr, EnumString, EnumProperty, VariantArray)]
pub enum DefaultPositioning {
	#[default]
	#[strum(props(Translation = "DEFINITIONS.ANCHORED", Tooltip = "APP_SETTINGS.OPTION.ANCHORED_HELP"))]
	Anchored,

	#[strum(props(Translation = "DEFINITIONS.FLOATING", Tooltip = "APP_SETTINGS.OPTION.FLOATING_HELP",))]
	Floating,

	#[strum(props(Translation = "DEFINITIONS.STATIC", Tooltip = "APP_SETTINGS.OPTION.STATIC_HELP"))]
	Static,
}

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, AsRefStr, EnumString, EnumProperty, VariantArray)]
pub enum AltModifier {
	#[default]
	#[strum(props(Translation = "APP_SETTINGS.OPTION.NONE"))]
	None,
	Shift,
	Ctrl,
	Alt,
	Super,
	#[serde(alias = "Meta")]
	AltGr,
}

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, AsRefStr, EnumString, EnumProperty, VariantArray)]
pub enum HandsfreePointer {
	#[strum(props(Translation = "APP_SETTINGS.OPTION.NONE"))]
	None,
	#[strum(props(Translation = "APP_SETTINGS.OPTION.HMD_PINCH", Backend = "OpenXR"))]
	#[default]
	Hmd,
	#[strum(props(Translation = "APP_SETTINGS.OPTION.HMD_ONLY"))]
	HmdOnly,
	#[strum(props(Translation = "APP_SETTINGS.OPTION.EYE_PINCH", Backend = "OpenXR"))]
	EyeTracking,
	#[strum(props(Translation = "APP_SETTINGS.OPTION.EYE_ONLY"))]
	EyeTrackingOnly,
}

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, AsRefStr, EnumString, EnumProperty, VariantArray)]
pub enum HandsfreeAltTab {
	#[strum(props(Translation = "APP_SETTINGS.OPTION.HMD_ONLY"))]
	#[default]
	Hmd,
	#[strum(props(Translation = "APP_SETTINGS.OPTION.EYE_ONLY"))]
	EyeTracking,
}

impl From<HandsfreeAltTab> for HandsfreePointer {
	fn from(value: HandsfreeAltTab) -> Self {
		match value {
			HandsfreeAltTab::Hmd => HandsfreePointer::HmdOnly,
			HandsfreeAltTab::EyeTracking => HandsfreePointer::EyeTrackingOnly,
		}
	}
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ChromaKeyParams {
	pub hsv_min: [f32; 3],
	pub hsv_max: [f32; 3],
	pub curve: f32,
	pub despill: f32,
}

fn hsv_green() -> [f32; 3] {
	[2.0 / 6.0, 1.0, 1.0]
}

impl Default for ChromaKeyParams {
	fn default() -> Self {
		Self {
			hsv_min: hsv_green(),
			hsv_max: hsv_green(),
			curve: 0.0, // Monado will ignore chroma keying completely if this value is zero
			despill: 0.0,
		}
	}
}

impl ChromaKeyParams {
	pub fn update_hsv_range_from_rgb(&mut self, rgb_color: drawing::Color, range_h: f32, range_s: f32, range_v: f32) {
		let hsv = HsvColor::from(rgb_color);
		self.hsv_min[0] = hsv.h - range_h / 2.0;
		self.hsv_min[1] = hsv.s - range_s / 2.0;
		self.hsv_min[2] = hsv.v - range_v / 2.0;
		self.hsv_max[0] = hsv.h + range_h / 2.0;
		self.hsv_max[1] = hsv.s + range_s / 2.0;
		self.hsv_max[2] = hsv.v + range_v / 2.0;
	}

	// Inverse of `update_hsv_range_from_rgb` function
	pub fn get_rgb_and_hsv_ranges(&self) -> (drawing::Color, f32, f32, f32) {
		(
			HsvColor::new(
				(self.hsv_min[0] + self.hsv_max[0]) / 2.0,
				(self.hsv_min[1] + self.hsv_max[1]) / 2.0,
				(self.hsv_min[2] + self.hsv_max[2]) / 2.0,
				1.0,
			)
			.to_rgb(),
			self.hsv_max[0] - self.hsv_min[0],
			self.hsv_max[1] - self.hsv_min[1],
			self.hsv_max[2] - self.hsv_min[2],
		)
	}
}

#[derive(Clone, Serialize, Deserialize)]
pub struct SerializedWindowSet {
	pub name: Arc<str>,

	#[serde(default)]
	pub overlays: SerializedWindowStates,

	#[serde(default)]
	pub hidden_overlays: SerializedWindowStates,
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, Eq, PartialEq, EnumString, VariantNames, AsRefStr)]
pub enum AppPosMode {
	Floating,
	Anchored,
	Static,
}
#[derive(Debug, Serialize, Deserialize, Clone, Copy, Eq, PartialEq, EnumString, VariantNames, AsRefStr)]
pub enum AppOrientationMode {
	Wide,
	SemiWide,
	Square,
	SemiTall,
	Tall,
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, Eq, PartialEq, EnumString, VariantNames, AsRefStr)]
pub enum AppCompositorMode {
	Cage,
	Native,
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, Eq, PartialEq, EnumString, VariantNames, AsRefStr)]
pub enum AppResMode {
	Res1440,
	Res1080,
	Res720,
	Res480,
}

#[derive(Eq, PartialEq, Debug, Clone, Serialize, Deserialize)]
pub struct PinnedApp {
	pub app_id: Rc<str>, // desktop entry app id, for example "libreoffice-draw"
	pub compositor_mode: AppCompositorMode,
	pub pos_mode: AppPosMode,
	pub orientation_mode: AppOrientationMode,
	pub res_mode: AppResMode,
}

pub const fn def_pw_tokens() -> PwTokenMap {
	AStrMap::new()
}

const fn def_mouse_move_interval_ms() -> i32 {
	10 // 100fps
}

const fn def_click_freeze_time_ms() -> i32 {
	300
}

const fn def_true() -> bool {
	true
}

const fn def_one() -> f32 {
	1.0
}

const fn def_half() -> f32 {
	0.5
}

const fn def_point7() -> f32 {
	0.7
}

const fn def_point3() -> f32 {
	0.3
}

const fn def_point15() -> f32 {
	0.15
}

const fn def_osc_port() -> u16 {
	9000
}

fn def_timezones() -> Vec<String> {
	const EMEA: i32 = -60 * 60; // UTC-1
	const APAC: i32 = 5 * 60 * 60; // UTC+5

	let offset = chrono::Local::now().offset().fix();
	match offset.local_minus_utc() {
		i32::MIN..EMEA => vec!["Europe/Paris".into(), "Asia/Tokyo".into()],
		EMEA..APAC => vec!["America/New_York".into(), "Asia/Tokyo".into()],
		APAC..=i32::MAX => vec!["Europe/Paris".into(), "America/New_York".into()],
	}
}

fn def_default() -> Arc<str> {
	"Default".into()
}

fn def_theme_path() -> Arc<str> {
	"theme".into()
}

const fn def_max_height() -> u16 {
	1440
}

#[derive(Deserialize, Serialize)]
pub struct GeneralConfig {
	#[serde(default = "def_theme_path")]
	pub theme_path: Arc<str>,

	pub language: Option<locale::Language>, // auto-detected at runtime if unset

	/// The panel refresh rate to apply, in Hz. `None` keeps the runtime's
	/// current rate; the Monado tab sets it through XR_FB_display_refresh_rate.
	#[serde(default)]
	pub display_refresh_rate_hz: Option<f32>,

	/// Screenshot / recording options. The shell forwards these to the WiVRn
	/// client, which owns the GPU capture path and the hardware encoder.
	#[serde(default)]
	pub capture_resolution: CaptureResolution,

	#[serde(default)]
	pub capture_max_duration: CaptureMaxDuration,

	#[serde(default)]
	pub capture_fps: CaptureFps,

	#[serde(default = "def_true")]
	pub capture_audio: bool,

	#[serde(default = "def_one")]
	#[serde(alias = "ui_animation_speed", alias = "animation_speed" /* old name */)]
	pub ui_animation_speed: f32,

	#[serde(default = "def_one")]
	#[serde(alias = "ui_round_multiplier", alias = "round_multiplier" /* old name */)]
	pub ui_round_multiplier: f32,

	#[serde(default = "def_point3")]
	pub ui_gradient_intensity: f32,

	pub default_keymap: Option<String>,

	#[serde(default)]
	pub keyboard_layouts: Vec<Arc<str>>,

	#[serde(default)]
	pub attribs: AStrMap<Vec<BackendAttribValue>>,

	#[serde(default = "def_click_freeze_time_ms")]
	pub click_freeze_time_ms: i32,

	#[serde(default)]
	pub invert_scroll_direction_x: bool,

	#[serde(default)]
	pub invert_scroll_direction_y: bool,

	#[serde(default = "def_one")]
	pub scroll_speed: f32,

	#[serde(default = "def_one")]
	pub long_press_duration: f32,

	#[serde(default = "def_mouse_move_interval_ms")]
	pub mouse_move_interval_ms: i32,

	#[serde(default = "def_true")]
	pub notifications_enabled: bool,

	#[serde(default = "def_true")]
	pub notifications_sound_enabled: bool,

	#[serde(default)]
	pub notification_topics: IdMap<ToastTopic, ToastDisplayMethod>,

	#[serde(default = "def_true")]
	pub keyboard_sound_enabled: bool,

	#[serde(default = "def_one")]
	pub keyboard_scale: f32,

	#[serde(default = "def_one")]
	pub default_overlay_scale: f32,

	#[serde(default = "def_half")]
	pub watch_view_angle_min: f32,

	#[serde(default = "def_point7")]
	pub watch_view_angle_max: f32,

	#[serde(default = "def_osc_port")]
	pub osc_out_port: u16,

	#[serde(default)]
	pub upright_screen_fix: bool,

	#[serde(default)]
	pub double_cursor_fix: bool,

	#[serde(default = "def_true")]
	pub enable_watch: bool,

	#[serde(default = "def_true")]
	pub sets_on_watch: bool,

	#[serde(default)]
	pub hide_grab_help: bool,

	#[serde(default)]
	pub custom_panels: AStrSet,

	#[serde(default)]
	pub capture_method: CaptureMethod,

	#[serde(default)]
	pub input_emulation_method: InputEmulationMethod,

	#[serde(default = "def_true")]
	pub allow_sliding: bool,

	#[serde(default)]
	pub focus_follows_mouse_mode: bool,

	#[serde(default)]
	pub left_handed_mouse: bool,

	#[serde(default)]
	pub block_game_input: bool,

	#[serde(default = "def_true")]
	pub block_game_input_ignore_watch: bool,

	#[serde(default = "def_true")]
	pub block_poses_on_kbd_interaction: bool,

	#[serde(default = "def_one")]
	pub space_drag_multiplier: f32,

	#[serde(default)]
	pub skybox_texture: Arc<str>,

	#[serde(default = "def_true")]
	pub use_skybox: bool,

	#[serde(default = "def_true")]
	pub use_passthrough: bool,

	// Frame Shell's camera background (the client's room view). WayVR only mirrors this setting.
	#[serde(default = "def_true")]
	pub camera_background: bool,

	// Frame Shell's privacy mode: block internet access but keep the LAN reachable.
	// The rule is applied system-wide by frame-shell-network-guard.
	#[serde(default)]
	pub block_external_network: bool,

	#[serde(default = "def_max_height")]
	pub screen_max_height: u16,

	#[serde(default)]
	pub screen_render_down: bool,

	#[serde(default = "def_point3")]
	pub pointer_lerp_factor: f32,

	#[serde(default = "def_true")]
	pub space_drag_unlocked: bool,

	#[serde(default)]
	pub space_drag_affects_world: bool,

	#[serde(default)]
	pub space_rotate_unlocked: bool,

	#[serde(default)]
	pub space_gravity_enabled: bool,

	#[serde(default = "def_one")]
	pub space_gravity_gravity: f32,

	#[serde(default = "def_one")]
	pub space_gravity_damping: f32,

	#[serde(default = "def_one")]
	pub space_gravity_fling_strength: f32,

	#[serde(default = "def_one")]
	pub space_gravity_ground_friction: f32,

	#[serde(default)]
	pub space_gravity_floor_height: f32,

	/// Estimate the floor height for 30 s after the shell starts
	#[serde(default = "def_true")]
	pub floor_calibration_on_start: bool,

	#[serde(default)]
	pub alt_click_down: Vec<String>,

	#[serde(default)]
	pub alt_click_up: Vec<String>,

	#[serde(default = "def_timezones")]
	pub timezones: Vec<String>,

	#[serde(default)]
	pub clock_12h: bool,

	#[serde(default)]
	pub sets: Vec<SerializedWindowSet>,

	#[serde(default)]
	/// Obsolete, only used for reading
	/// Use `sets` with `name: "global"`
	pub global_set: SerializedWindowStates,

	#[serde(default)]
	pub spawn_overlays: Vec<Arc<str>>,

	#[serde(default)]
	pub autostart_apps: Vec<WvrProcessLaunchParams>,

	#[serde(default)]
	pub pinned_apps: Vec<PinnedApp>,

	#[serde(default)]
	pub pinned_games: Vec<WvrPinLaunchParams>,

	#[serde(default)]
	pub last_set: u32,

	#[serde(default)]
	pub hide_username: bool,

	#[serde(default)]
	pub opaque_background: bool,

	#[serde(default)]
	pub xwayland_by_default: bool,

	#[serde(default)]
	pub context_menu_hold_and_release: bool,

	#[serde(default)]
	pub keyboard_middle_click_mode: AltModifier,

	#[serde(default)]
	pub handsfree_pointer: HandsfreePointer,

	#[serde(default)]
	pub handsfree_alt_tab: HandsfreeAltTab,

	#[serde(default = "def_one")]
	pub grid_opacity: f32,

	#[serde(default)]
	pub chroma_key_params: ChromaKeyParams,

	#[serde(default)]
	pub tutorial_graduated: bool,

	#[serde(default)]
	pub whisper_model: Arc<str>,

	#[serde(default)]
	pub whisper_gpu: u32,

	#[serde(default = "def_default")]
	pub color_palette: Arc<str>,

	#[serde(default)]
	pub snap_angle_deg: f32,

	#[serde(default = "def_true")]
	pub wvr_mouse_acceleration: bool,

	#[serde(default)]
	pub wvr_mouse_speed: f32,

	#[serde(default)]
	pub wvr_input_capture: InputCaptureMethod,

	#[serde(default)]
	pub default_positioning: DefaultPositioning,

	#[serde(default = "def_one")]
	pub default_opacity: f32,

	#[serde(default = "def_point15")]
	pub default_curvature: f32,

	#[serde(default)]
	pub middle_grabs_single: bool,
}

#[cfg(test)]
mod capture_tests {
	use super::*;

	#[test]
	fn video_sizes_are_macroblock_aligned() {
		// The Qualcomm Venus H.264 encoder rejects heights that are not a
		// multiple of 16; keep the settings honest about that.
		for resolution in CaptureResolution::VARIANTS {
			let (width, height) = resolution.size();
			assert_eq!(width % 2, 0, "{resolution:?}");
			assert_eq!(height % 16, 0, "{resolution:?}");
		}
	}

	#[test]
	fn duration_options_map_to_seconds() {
		assert_eq!(CaptureMaxDuration::Unlimited.seconds(), 0);
		assert_eq!(CaptureMaxDuration::FiveMinutes.seconds(), 300);
		assert_eq!(CaptureMaxDuration::FifteenMinutes.seconds(), 900);
		assert_eq!(CaptureMaxDuration::ThirtyMinutes.seconds(), 1800);
		assert_eq!(CaptureMaxDuration::SixtyMinutes.seconds(), 3600);
	}
}
