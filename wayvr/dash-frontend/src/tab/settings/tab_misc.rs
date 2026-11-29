use crate::tab::settings::{
	SettingType, SettingsMountParams, SettingsTab,
	macros::{options_category, options_checkbox, options_dropdown, options_wivrn_autostart},
};

pub struct State {}

impl SettingsTab for State {}

impl State {
	pub fn mount(par: SettingsMountParams) -> anyhow::Result<State> {
		let c = options_category(par.mp, par.id_parent, "APP_SETTINGS.MISC", "@/dashboard/blocks.svg")?;
		options_dropdown::<wlx_common::config::InputEmulationMethod>(par.mp, c, &SettingType::InputEmulationMethod)?;
		options_dropdown::<wlx_common::config::InputCaptureMethod>(par.mp, c, &SettingType::InputCaptureMethod)?;
		options_dropdown::<wlx_common::config::CaptureMethod>(par.mp, c, &SettingType::CaptureMethod)?;
		options_checkbox(par.mp, c, SettingType::XwaylandByDefault)?;
		options_checkbox(par.mp, c, SettingType::UprightScreenFix)?;
		options_checkbox(par.mp, c, SettingType::DoubleCursorFix)?;
		options_checkbox(par.mp, c, SettingType::ScreenRenderDown)?;

		// The shell's own background, separate from the Skymap tab's WayVR environment blend.
		let shell = options_category(
			par.mp,
			par.id_parent,
			"APP_SETTINGS.FRAME_SHELL",
			"@/dashboard/globe.svg",
		)?;
		options_checkbox(par.mp, shell, SettingType::CameraBackground)?;
		if let Some(enabled) = par.wivrn_autostart {
			options_wivrn_autostart(par.mp, shell, enabled)?;
		}
		Ok(State {})
	}
}
