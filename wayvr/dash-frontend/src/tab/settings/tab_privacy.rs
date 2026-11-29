use crate::tab::settings::{
	SettingType, SettingsMountParams, SettingsTab,
	macros::{options_category, options_checkbox},
};

pub struct State {}

impl SettingsTab for State {}

impl State {
	pub fn mount(par: SettingsMountParams) -> anyhow::Result<State> {
		let c = options_category(
			par.mp,
			par.id_parent,
			"APP_SETTINGS.PRIVACY",
			"@/dashboard/shield.svg",
		)?;
		options_checkbox(par.mp, c, SettingType::BlockExternalNetwork)?;
		Ok(State {})
	}
}
