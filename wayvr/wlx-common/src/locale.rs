use std::rc::Rc;

use serde::{Deserialize, Serialize};
use strum::{AsRefStr, EnumProperty, EnumString, VariantArray};

use crate::config::GeneralConfig;

#[derive(
	Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, AsRefStr, EnumString, EnumProperty, VariantArray,
)]
pub enum Language {
	#[strum(props(Text = "English"))]
	English,
	#[strum(props(Text = "English (UK)"))]
	British,
	#[strum(props(Text = "Polski"))]
	Polish,
	#[strum(props(Text = "日本語"))]
	Japanese,
	#[strum(props(Text = "German"))]
	German,
	#[strum(props(Text = "Italiano"))]
	Italian,
	#[strum(props(Text = "简体中文"))]
	ChineseSimplified,
	#[strum(props(Text = "Español"))]
	Spanish,
	#[strum(props(Text = "Русский"))]
	Russian,
}

impl Language {
	pub const fn code(&self) -> &'static str {
		match self {
			Language::English => "en",
			Language::British => "en_GB",
			Language::Polish => "pl_PL",
			Language::Japanese => "ja_JP",
			Language::German => "de_DE",
			Language::Italian => "it_IT",
			Language::ChineseSimplified => "zh_CN",
			Language::Spanish => "es_ES",
			Language::Russian => "ru",
		}
	}

	/// The language's POSIX locale, used for `LANG` and the system locale.
	pub const fn posix_locale(&self) -> &'static str {
		match self {
			Language::English => "en_US.UTF-8",
			Language::British => "en_GB.UTF-8",
			Language::Polish => "pl_PL.UTF-8",
			Language::Japanese => "ja_JP.UTF-8",
			Language::German => "de_DE.UTF-8",
			Language::Italian => "it_IT.UTF-8",
			Language::ChineseSimplified => "zh_CN.UTF-8",
			Language::Spanish => "es_ES.UTF-8",
			Language::Russian => "ru_RU.UTF-8",
		}
	}

	/// The language's BCP-47 tag, which Android uses for `persist.sys.locale`.
	pub const fn android_locale(&self) -> &'static str {
		match self {
			Language::English => "en-US",
			Language::British => "en-GB",
			Language::Polish => "pl-PL",
			Language::Japanese => "ja-JP",
			Language::German => "de-DE",
			Language::Italian => "it-IT",
			Language::ChineseSimplified => "zh-CN",
			Language::Spanish => "es-ES",
			Language::Russian => "ru-RU",
		}
	}

	/// The base language GNU gettext looks for in `LANGUAGE` (`ru`, `zh_CN`).
	pub const fn gettext_language(&self) -> &'static str {
		match self {
			Language::English | Language::British => "en",
			Language::Polish => "pl",
			Language::Japanese => "ja",
			Language::German => "de",
			Language::Italian => "it",
			Language::ChineseSimplified => "zh_CN",
			Language::Spanish => "es",
			Language::Russian => "ru",
		}
	}

	pub const fn get_default() -> Self {
		Self::English
	}

	pub const fn all_codes() -> &'static [&'static str] {
		&["en", "pl", "ja", "de", "it", "zh_CN", "es", "ru"]
	}
}

/// Environment for Linux applications launched by the shell, so they use the
/// language selected in the Frame Shell settings. With `None` (automatic) the
/// process environment is inherited unchanged.
pub fn locale_env(language: Option<Language>) -> Vec<(&'static str, &'static str)> {
	let Some(language) = language else {
		return Vec::new();
	};
	vec![
		("LANG", language.posix_locale()),
		("LC_ALL", language.posix_locale()),
		("LANGUAGE", language.gettext_language()),
	]
}

/// Apply the selected language to the system and the running user session.
///
/// `localectl` goes through systemd-localed, which writes `/etc/locale.conf`
/// and generates the locale; the port's polkit rule lets the session user do
/// that without a root helper. User units and D-Bus activated applications get
/// the locale from the user manager / activation environment.
pub fn apply_system_locale(language: Option<Language>) {
	let Some(language) = language else {
		return;
	};

	let posix = language.posix_locale();
	match std::process::Command::new("localectl")
		.args(["set-locale", &format!("LANG={posix}")])
		.output()
	{
		Ok(output) if output.status.success() => log::info!("System locale set to {posix}"),
		Ok(output) => log::warn!(
			"localectl set-locale {posix}: {}",
			String::from_utf8_lossy(&output.stderr).trim()
		),
		Err(error) => log::warn!("localectl: {error}"),
	}

	let lang_env = format!("LANG={posix}");
	let language_env = format!("LANGUAGE={}", language.gettext_language());
	let _ = std::process::Command::new("systemctl")
		.args(["--user", "set-environment", &lang_env, &language_env])
		.output();
	let _ = std::process::Command::new("dbus-update-activation-environment")
		.args(["--systemd", &lang_env, &language_env])
		.output();
}

pub struct WayVRLangsList {}

impl wgui::i18n::LangsList for WayVRLangsList {
	fn all_locale(&self) -> &'static [&'static str] {
		Language::all_codes()
	}

	fn default_lang(&self) -> &'static str {
		Language::get_default().code()
	}
}

// static
const G_LANGS_LIST: WayVRLangsList = WayVRLangsList {};

#[derive(Default)]
pub struct WayVRLangProvider {
	forced_lang: Option<Rc<str>>,
}

impl wgui::assets::LangProvider for WayVRLangProvider {
	fn langs_list(&self) -> &dyn wgui::i18n::LangsList {
		&G_LANGS_LIST
	}

	fn forced_lang(&self) -> Option<&str> {
		self.forced_lang.as_ref().map(|lang| lang.as_ref())
	}
}

impl WayVRLangProvider {
	pub fn from_config(config: &GeneralConfig) -> Self {
		if let Some(lang) = &config.language {
			return Self {
				forced_lang: Some(lang.code().into()),
			};
		}

		Self::default()
	}
}

pub fn capitalize_string(s: &str) -> String {
	let mut chars = s.chars();
	match chars.next() {
		None => String::new(),
		Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
	}
}

#[cfg(test)]
mod tests {
	use std::str::FromStr;

	use super::*;

	#[test]
	fn russian_locales() {
		let language = Language::Russian;
		assert_eq!(language.code(), "ru");
		assert_eq!(language.posix_locale(), "ru_RU.UTF-8");
		assert_eq!(language.android_locale(), "ru-RU");
		assert_eq!(language.gettext_language(), "ru");
		assert!(Language::all_codes().contains(&"ru"));
		assert_eq!(Language::from_str("Russian").unwrap().code(), "ru");
	}

	#[test]
	fn locale_env_follows_the_selected_language() {
		assert!(locale_env(None).is_empty());
		assert_eq!(
			locale_env(Some(Language::Russian)),
			vec![("LANG", "ru_RU.UTF-8"), ("LC_ALL", "ru_RU.UTF-8"), ("LANGUAGE", "ru"),]
		);
	}

	#[test]
	fn every_language_has_a_complete_locale() {
		for language in Language::VARIANTS {
			assert!(!language.code().is_empty());
			assert!(language.posix_locale().contains('.'));
			assert!(language.android_locale().contains('-'));
			assert!(!language.gettext_language().is_empty());
		}
	}
}
