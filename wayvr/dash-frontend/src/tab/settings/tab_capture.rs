use crate::{
	tab::settings::{
		SettingsMountParams, SettingsTab, Task,
		macros::{options_button, options_category, options_checkbox, options_dropdown},
	},
	util::wgui_simple,
};

pub struct State {}

impl SettingsTab for State {}

impl State {
	pub fn mount(par: SettingsMountParams) -> anyhow::Result<State> {
		let c = options_category(par.mp, par.id_parent, "APP_SETTINGS.CAPTURE", "@/dashboard/eye.svg")?;

		// The client renders the left eye at 30 fps, crops it to 16:9 and scales
		// it on the GPU; only that compact frame is read back. The Qualcomm
		// Venus V4L2 encoder does the H.264 encoding, so the display loop only
		// pays for the copy while a recording is active.
		options_dropdown::<wlx_common::config::CaptureResolution>(
			par.mp,
			c,
			&crate::tab::settings::SettingType::CaptureResolution,
		)?;
		options_dropdown::<wlx_common::config::CaptureFps>(
			par.mp,
			c,
			&crate::tab::settings::SettingType::CaptureFps,
		)?;
		options_checkbox(par.mp, c, crate::tab::settings::SettingType::CaptureAudio)?;
		options_dropdown::<wlx_common::config::CaptureMaxDuration>(
			par.mp,
			c,
			&crate::tab::settings::SettingType::CaptureMaxDuration,
		)?;

		options_button(
			par.mp,
			c,
			"APP_SETTINGS.CAPTURE_SCREENSHOT",
			"@/dashboard/eye.svg",
			Task::ShellCommand("capture screenshot"),
		)?;
		options_button(
			par.mp,
			c,
			"APP_SETTINGS.CAPTURE_RECORD_TOGGLE",
			"@/dashboard/circle.svg",
			Task::ShellCommand("capture record toggle"),
		)?;

		wgui_simple::create_label(
			&mut par.mp.layout,
			c,
			wgui::i18n::Translation::from_translation_key("APP_SETTINGS.CAPTURE_PATH"),
		)?;

		Ok(State {})
	}
}
