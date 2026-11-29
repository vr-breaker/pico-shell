use std::{cell::Cell, path::PathBuf, process::Command, rc::Rc};

use chrono::Timelike;
use glam::Vec2;
use strum::EnumCount;
use wgui::{
	assets::{AssetPathRef, AssetProvider},
	components::{button::ComponentButton, checkbox::ComponentCheckbox, slider::ComponentSlider},
	event::{CallbackDataCommon, StyleSetRequest},
	font_config::WguiFontConfig,
	globals::WguiGlobals,
	i18n::Translation,
	layout::{Layout, LayoutParams, LayoutTask, LayoutUpdateParams, LayoutUpdateResult, WidgetID},
	parser::{Fetchable, ParseDocumentParams, ParserState},
	renderer_vk::text::custom_glyph::CustomGlyphData,
	taffy::{self},
	task::Tasks,
	theme::WguiTheme,
	widget::{label::WidgetLabel, rectangle::WidgetRectangle, sprite::WidgetSprite},
	windowing::{
		window::{WguiWindow, WguiWindowParams, WguiWindowParamsExtra, WguiWindowPlacement},
	},
};
use wlx_common::{
	async_executor::AsyncExecutor,
	frame_power,
	audio,
	dash_interface::{
		AudioControl, BoxDashInterface, ConfigChangeKind, ControllerPairingAction,
		ControllerPairingMessage, ControllerSide, DashPlayspaceTask, ShellRequest,
	},
	locale::WayVRLangProvider,
	palette::load_palette,
	timestep::{self, Timestep},
};

const BATTERY_OK: wgui::drawing::Color = wgui::drawing::Color::new(0.45, 0.85, 0.55, 1.);
const BATTERY_MID: wgui::drawing::Color = wgui::drawing::Color::new(0.95, 0.75, 0.25, 1.);
const BATTERY_LOW: wgui::drawing::Color = wgui::drawing::Color::new(0.9, 0.35, 0.3, 1.);
const BATTERY_CHARGING: wgui::drawing::Color = wgui::drawing::Color::new(0.38, 0.62, 0.9, 1.);
const BATTERY_UNKNOWN: wgui::drawing::Color = wgui::drawing::Color::new(0.55, 0.55, 0.6, 1.);

/// A side name translated for the current language, used as an argument in pairing strings.
fn controller_side_name(globals: &WguiGlobals, side: ControllerSide) -> String {
	globals
		.i18n()
		.translate(match side {
			ControllerSide::Left => "CONTROLLER_PAIRING.SIDE_LEFT",
			ControllerSide::Right => "CONTROLLER_PAIRING.SIDE_RIGHT",
		})
		.to_string()
}

/// A translation key with `{}` arguments, joined as `KEY;arg1;arg2`.
fn pairing_translation(key: &str, args: &[&str]) -> Translation {
	let mut text = key.to_owned();
	for arg in args {
		text.push(';');
		text.push_str(arg);
	}
	Translation::from_translation_key(&text)
}

use crate::{
	assets,
	tab::{
		Tab, TabType, apps::TabApps, connections::TabConnections, donate::TabDonate, games::TabGames,
		home::TabHome, monado::TabMonado, settings::TabSettings, welcome::TabWelcome, wivrn::TabWivrn,
	},
	util::{
		popup_manager::{MountPopupOnceParams, PopupHolder, PopupManager, PopupManagerParams},
		toast_manager::ToastManager,
	},
	views::{self, ViewUpdateParams},
};

pub struct FrontendWidgets {
	id_label_time: WidgetID,
	id_rect_content: WidgetID,
	id_sprite_titlebar_icon: WidgetID,
	id_label_titlebar_title: WidgetID,
}

pub type FrontendTasks = Tasks<FrontendTask>;

pub struct Frontend<T> {
	pub layout: Layout,
	pub globals: WguiGlobals,

	pub interface: BoxDashInterface<T>,

	// single-threaded async runtime executor
	pub executor: AsyncExecutor,

	#[allow(dead_code)]
	state: ParserState,

	current_tab: Option<Box<dyn Tab<T>>>,
	side_buttons: Vec<(TabType, Rc<ComponentButton>)>,

	pub tasks: FrontendTasks,

	ticks: u32,

	widgets: FrontendWidgets,
	popup_manager: PopupManager,
	toast_manager: ToastManager,
	timestep: Timestep,
	sounds_to_play: Vec<SoundType>,
	popup_dialog_box: PopupHolder<views::dialog_box::View>,

	window_audio_settings: WguiWindow,
	menu_audio: Option<ParserState>,
	audio_syncing: Rc<Cell<bool>>,

	window_power: WguiWindow,
	menu_power: Option<ParserState>,
	window_playspace: WguiWindow,
	menu_playspace: Option<ParserState>,
	window_battery: WguiWindow,
	menu_battery: Option<ParserState>,
	battery_updated: Option<std::time::Instant>,
	window_controllers: WguiWindow,
	menu_controllers: Option<ParserState>,
	controllers_updated: Option<std::time::Instant>,
	/// The controller window was opened because no controller was connected: stop scanning
	/// when it closes.
	controllers_auto: bool,
	window_ipd: WguiWindow,
	menu_ipd: Option<ParserState>,
	ipd_updated: Option<std::time::Instant>,
	/// The slider's target, which the actual IPD follows once the motor stops.
	ipd_target: f32,
}

pub struct FrontendUpdateParams<'a, T> {
	pub data: &'a mut T,
	pub width: f32,
	pub height: f32,
	pub timestep_alpha: f32,
}

pub struct FrontendUpdateResult {
	pub layout_result: LayoutUpdateResult,
	pub sounds_to_play: Vec<SoundType>,
}

pub struct InitParams<'a, T> {
	pub interface: BoxDashInterface<T>,
	pub lang_provider: &'a WayVRLangProvider,
	pub show_welcome: bool,
	pub has_monado: bool,
	pub theme: Rc<WguiTheme>,
	pub color_palette: &'a str,
	pub executor: AsyncExecutor,
}

#[derive(Clone)]
pub enum SoundType {
	Startup,
	Launch,
	Save,
}

#[derive(Clone)]
pub enum FrontendTask {
	SetTab(TabType),
	RefreshClock,
	RefreshBackground,
	MountPopupOnce(MountPopupOnceParams),
	RefreshPopupManager,
	ShowAudioSettings,
	AudioControl(AudioControl),
	RecenterPlayspace,
	PushToast(Translation),
	PlaySound(SoundType),
	OpenURL(Rc<str>),
	RunCommand(String /* program */, Vec<String> /* args */),
	HideDashboard,
	MarkTutorialGraduated,
	WivrnCommand(Rc<str>),
	WivrnLaunch {
		host: Rc<str>,
		app_id: Rc<str>,
		name: Rc<str>,
	},
	ShowPowerMenu,
	ShowPlayspaceMenu,
	ShowBatteryMenu,
	ShowControllerMenu {
		/// Start scanning as soon as the window opens.
		auto: bool,
	},
	ControllerPairing(ControllerPairingAction),
	ShowIpdMenu,
	SetIpd(f32),
	NudgeIpd(f32),
	SetPerformanceMode(frame_power::PerformanceMode),
	DetectFloor,
	DebugFloor(bool),
	PowerAction(&'static str),
	BackendTask(wlx_common::dash_interface::DashBackendTask),
}

impl<T: 'static> Frontend<T> {
	pub fn new(params: InitParams<T>) -> anyhow::Result<Frontend<T>> {
		let mut assets = Box::new(assets::Asset {});

		let font_binary_bold = assets.load_from_path_gzip("Quicksand-Bold.ttf.gz")?;
		let font_binary_regular = assets.load_from_path_gzip("Quicksand-Regular.ttf.gz")?;
		let font_binary_light = assets.load_from_path_gzip("Quicksand-Light.ttf.gz")?;

		let palette = load_palette(params.color_palette);

		let globals = WguiGlobals::new(
			assets,
			params.lang_provider,
			&WguiFontConfig {
				binaries: vec![&font_binary_regular, &font_binary_bold, &font_binary_light],
				family_name_sans_serif: "Quicksand",
				family_name_serif: "Quicksand",
				family_name_monospace: "",
			},
			PathBuf::new(), //FIXME: pass from somewhere else
			palette,
		)?;

		let (layout, state) = wgui::parser::new_layout_from_assets(
			&ParseDocumentParams {
				globals: globals.clone(),
				path: AssetPathRef::BuiltIn("gui/dashboard.xml"),
				extra: Default::default(),
			},
			LayoutParams {
				resize_to_parent: true,
				theme: params.theme,
			},
		)?;

		let id_popup_manager = state.get_widget_id("popup_manager")?;
		let popup_manager = PopupManager::new(PopupManagerParams {
			parent_id: id_popup_manager,
		});

		let toast_manager = ToastManager::new();

		let tasks = FrontendTasks::new();

		let init_tab = if params.show_welcome {
			TabType::Welcome
		} else {
			TabType::Home
		};
		tasks.push(FrontendTask::SetTab(init_tab));

		let id_label_time = state.get_widget_id("label_time")?;
		let id_rect_content = state.get_widget_id("rect_content")?;
		let id_sprite_titlebar_icon = state.get_widget_id("sprite_titlebar_icon")?;
		let id_label_titlebar_title = state.get_widget_id("label_titlebar_title")?;

		let timestep = Timestep::new(60.0);

		let mut frontend = Self {
			layout,
			state,
			current_tab: None,
			side_buttons: Vec::with_capacity(TabType::COUNT),
			globals,
			tasks,
			ticks: 0,
			widgets: FrontendWidgets {
				id_label_time,
				id_rect_content,
				id_sprite_titlebar_icon,
				id_label_titlebar_title,
			},
			timestep,
			interface: params.interface,
			popup_manager,
			toast_manager,
			window_audio_settings: WguiWindow::default(),
			menu_audio: None,
			audio_syncing: Rc::new(Cell::new(false)),
			window_power: WguiWindow::default(),
			menu_power: None,
			window_playspace: WguiWindow::default(),
			menu_playspace: None,
			window_battery: WguiWindow::default(),
			menu_battery: None,
			battery_updated: None,
			window_controllers: WguiWindow::default(),
			menu_controllers: None,
			controllers_updated: None,
			controllers_auto: false,
			window_ipd: WguiWindow::default(),
			menu_ipd: None,
			ipd_updated: None,
			ipd_target: 63.5,
			executor: params.executor,
			sounds_to_play: Vec::new(),
			popup_dialog_box: Default::default(),
		};

		// init some things first
		frontend.tasks.push(FrontendTask::RefreshBackground);
		frontend.tasks.push(FrontendTask::RefreshClock);

		Frontend::register_widgets(&mut frontend)?;

		Ok(frontend)
	}

	fn queue_play_sound(&mut self, sound_type: SoundType) {
		self.sounds_to_play.push(sound_type);
	}

	fn play_sound(&mut self, audio: &mut Box<dyn audio::AudioProvider>, sound_type: SoundType) -> anyhow::Result<()> {
		let mut assets = self.globals.assets_builtin();

		let path = match sound_type {
			SoundType::Startup => "sound/startup.mp3",
			SoundType::Launch => "sound/app_start.mp3",
			SoundType::Save => "sound/save.mp3",
		};

		// try loading a custom sound; if one doesn't exist (or it failed to load), use the built-in asset
		let sound_bytes = match audio::AudioSample::try_bytes_from_config(path) {
			Ok(bytes) => bytes,
			Err(_) => assets.load_from_path(path)?.into(),
		};

		let sample = audio::AudioSample::from_mp3(&sound_bytes)?;
		audio.play_raw_sample(&sample);
		Ok(())
	}

	pub fn update(&mut self, mut params: FrontendUpdateParams<T>) -> anyhow::Result<FrontendUpdateResult> {
		match self.interface.shell_request(params.data) {
			Some(ShellRequest::PowerMenu) => self.tasks.push(FrontendTask::ShowPowerMenu),
			Some(ShellRequest::Pairing) => self.tasks.push(FrontendTask::SetTab(TabType::Wivrn)),
			Some(ShellRequest::ControllerPairing) => {
				self.tasks.push(FrontendTask::ShowControllerMenu { auto: true })
			}
			None => {}
		}

		let mut tasks = self.tasks.drain();

		while let Some(task) = tasks.pop_front() {
			self.process_task(&mut params, task)?;
		}

		let time_ms = timestep::get_micros() / 1000;

		if let Some(mut tab) = self.current_tab.take() {
			tab.update(self, time_ms as u32, params.data)?;

			self.current_tab = Some(tab);
		}

		self.update_playspace_menu(params.data)?;
		self.update_battery_menu(params.data)?;
		self.update_controller_menu(params.data)?;
		self.update_ipd_menu(params.data)?;
		self.update_audio_menu(params.data)?;

		let res = self.tick(params)?;
		self.ticks += 1;

		Ok(res)
	}

	pub fn process_update(
		&mut self,
		res: FrontendUpdateResult,
		audio: &mut Box<dyn audio::AudioProvider>,
	) -> anyhow::Result<()> {
		for sound_type in res.sounds_to_play {
			self.play_sound(audio, sound_type)?;
		}

		audio.play_wgui_samples(res.layout_result.sounds_to_play);

		Ok(())
	}

	fn tick(&mut self, params: FrontendUpdateParams<T>) -> anyhow::Result<FrontendUpdateResult> {
		// fixme: timer events instead of this thing
		if self.ticks.is_multiple_of(1000) {
			self.update_time(params.data)?;
		}

		// TODO: refactor: simplify update function (no configs or T are required in most cases)
		let mut config_change_kind = None;
		self.popup_dialog_box.update(&mut ViewUpdateParams {
			layout: &mut self.layout,
			executor: &self.executor,
			general_config: self.interface.general_config(params.data),
			config_change_kind: &mut config_change_kind,
		})?;

		{
			// always 30 times per second
			while self.timestep.on_tick() {
				self.toast_manager.tick(&mut self.layout)?;
			}
		}

		let layout_result = self.layout.update(&mut LayoutUpdateParams {
			size: Vec2::new(params.width, params.height),
			timestep_alpha: params.timestep_alpha,
		})?;

		Ok(FrontendUpdateResult {
			layout_result,
			sounds_to_play: std::mem::take(&mut self.sounds_to_play),
		})
	}

	fn update_time(&mut self, data: &mut T) -> anyhow::Result<()> {
		{
			let mut common = self.layout.common();
			let mut label = common
				.state
				.widgets
				.cast_as::<WidgetLabel>(self.widgets.id_label_time)?;

			let now = chrono::Local::now();
			let hours = now.hour();
			let minutes = now.minute();

			let text: String = if self.interface.general_config(data).clock_12h {
				let hours_ampm = (hours + 11) % 12 + 1;
				let suffix = if hours >= 12 { "PM" } else { "AM" };
				format!("{hours_ampm:02}:{minutes:02} {suffix}")
			} else {
				format!("{hours:02}:{minutes:02}")
			};

			label.set_text(&mut common, Translation::from_raw_text(&text));
		}

		Ok(())
	}

	fn mount_popup_once(&mut self, params: MountPopupOnceParams, data: &mut T) -> anyhow::Result<()> {
		let config = self.interface.general_config(data);

		self
			.popup_manager
			.mount_popup_once(&self.globals, &mut self.layout, &self.tasks, params, config)?;
		Ok(())
	}

	fn refresh_popup_manager(&mut self) -> anyhow::Result<()> {
		self.popup_manager.refresh(&mut self.layout.alterables);
		Ok(())
	}

	fn update_background(&mut self, data: &mut T) -> anyhow::Result<()> {
		self.layout.mark_redraw();

		let Some(mut rect) = self
			.layout
			.state
			.widgets
			.get_as::<WidgetRectangle>(self.widgets.id_rect_content)
		else {
			anyhow::bail!("");
		};

		let (alpha1, alpha2) = if self.interface.general_config(data).opaque_background {
			(1.0, 1.0)
		} else {
			(0.8666, 0.9333)
		};

		rect.params.color = rect.params.color.with_alpha(alpha1);
		rect.params.color2 = rect.params.color2.with_alpha(alpha2);

		Ok(())
	}

	fn process_task(&mut self, params: &mut FrontendUpdateParams<T>, task: FrontendTask) -> anyhow::Result<()> {
		match task {
			FrontendTask::SetTab(tab_type) => self.set_tab(params.data, tab_type)?,
			FrontendTask::RefreshClock => self.update_time(params.data)?,
			FrontendTask::RefreshBackground => self.update_background(params.data)?,
			FrontendTask::MountPopupOnce(popup_params) => self.mount_popup_once(popup_params, params.data)?,
			FrontendTask::RefreshPopupManager => self.refresh_popup_manager()?,
			FrontendTask::ShowAudioSettings => self.action_show_audio_settings()?,
			FrontendTask::AudioControl(control) => self.interface.headset_audio_control(params.data, control),
			FrontendTask::RecenterPlayspace => self.action_recenter_playspace(params.data)?,
			FrontendTask::PushToast(content) => self.toast_manager.push(content),
			FrontendTask::PlaySound(sound_type) => self.queue_play_sound(sound_type),
			FrontendTask::HideDashboard => self.action_hide_dashboard(params.data),
			FrontendTask::OpenURL(url) => self.action_open_url(url),
			FrontendTask::RunCommand(program, args) => self.action_run_command(program, args),
			FrontendTask::MarkTutorialGraduated => self.action_tutorial_graduated(params.data),
			FrontendTask::WivrnCommand(command) => self.interface.wivrn_command(params.data, &command),
			FrontendTask::WivrnLaunch { host, app_id, name } => {
				self.interface.wivrn_launch(params.data, &host, &app_id, &name)
			}
			FrontendTask::ShowPowerMenu => self.action_show_power_menu()?,
			FrontendTask::ShowBatteryMenu => self.action_show_battery_menu(params.data)?,
			FrontendTask::ShowControllerMenu { auto } => {
				self.action_show_controller_menu(params.data, auto)?
			}
			FrontendTask::ControllerPairing(action) => {
				self.interface.controller_pairing_action(params.data, action);
				self.controllers_updated = None;
			}
			FrontendTask::ShowIpdMenu => self.action_show_ipd_menu(params.data)?,
			FrontendTask::SetIpd(mm) => self.action_set_ipd(params.data, mm),
			FrontendTask::NudgeIpd(delta) => self.action_nudge_ipd(delta),
			FrontendTask::SetPerformanceMode(mode) => {
				if let Err(error) = frame_power::set_performance_mode(mode) {
					log::warn!("Could not set the performance mode: {error:?}");
				}
				self.battery_updated = None;
			}
			FrontendTask::ShowPlayspaceMenu => self.action_show_playspace_menu(params.data)?,
			FrontendTask::DetectFloor => self.interface.floor_detect(params.data),
			FrontendTask::DebugFloor(visible) => self.interface.floor_debug_set(params.data, visible),
			FrontendTask::PowerAction(action) => {
				self.window_power.close();
				self.interface.power_action(params.data, action);
			}
			FrontendTask::BackendTask(task) => self.interface.backend_task(params.data, task)?,
		};
		Ok(())
	}

	fn set_tab_title(&mut self, translation: &str, icon: &str) -> anyhow::Result<()> {
		let mut common = self.layout.common();

		{
			let mut label = common
				.state
				.widgets
				.cast_as::<WidgetLabel>(self.widgets.id_label_titlebar_title)?;
			label.set_text(&mut common, Translation::from_translation_key(translation));
		}

		{
			let mut sprite = common
				.state
				.widgets
				.cast_as::<WidgetSprite>(self.widgets.id_sprite_titlebar_icon)?;
			sprite.set_content(
				common.alterables,
				Some(CustomGlyphData::from_assets(
					&self.globals,
					AssetPathRef::BuiltIn(icon),
				)?),
			);
		}

		Ok(())
	}

	fn set_tab(&mut self, data: &mut T, tab_type: TabType) -> anyhow::Result<()> {
		log::info!("Setting tab to {tab_type:?}");
		let widget_content = self.state.fetch_widget(&self.layout.state, "content")?;
		self.layout.remove_children(widget_content.id);

		let padding = tab_type.get_preferred_padding();
		self.layout.tasks.push(LayoutTask::SetWidgetStyle(
			widget_content.id,
			StyleSetRequest::Padding(taffy::Rect::length(padding)),
		));

		let (tab_translation, icon_path) = match tab_type {
			TabType::Welcome => ("GETTING_STARTED", "dashboard/welcome.svg"),
			TabType::Home => ("HOME_SCREEN", "dashboard/home.svg"),
			TabType::Apps => ("APPLICATIONS", "dashboard/apps.svg"),
			TabType::Games => ("GAMES", "dashboard/games.svg"),
			TabType::Connections => ("CONNECTIONS", "dashboard/globe.svg"),
			TabType::Monado => ("MONADO_RUNTIME", "dashboard/monado.svg"),
			TabType::Wivrn => ("WIVRN", "dashboard/wivrn_head_symbolic.svg"),
			TabType::Settings => ("SETTINGS", "dashboard/settings.svg"),
			TabType::Donate => ("DONATE.SUPPORT_US", "dashboard/opencollective.svg"),
		};

		self.set_tab_title(tab_translation, icon_path)?;

		let tab: Box<dyn Tab<T>> = match tab_type {
			TabType::Welcome => Box::new(TabWelcome::new(self, widget_content.id, data)?),
			TabType::Home => Box::new(TabHome::new(self, widget_content.id, data)?),
			TabType::Apps => Box::new(TabApps::new(self, widget_content.id, data)?),
			TabType::Games => Box::new(TabGames::new(self, widget_content.id)?),
			TabType::Connections => Box::new(TabConnections::new(self, widget_content.id)?),
			TabType::Monado => Box::new(TabMonado::new(self, widget_content.id)?),
			TabType::Wivrn => Box::new(TabWivrn::new(self, widget_content.id)?),
			TabType::Settings => Box::new(TabSettings::new(self, widget_content.id, data)?),
			TabType::Donate => Box::new(TabDonate::new(self, widget_content.id, data)?),
		};

		self.current_tab = Some(tab);

		let mut common = CallbackDataCommon {
			state: &self.layout.state,
			alterables: &mut self.layout.alterables,
		};

		for (t, btn) in self.side_buttons.iter() {
			btn.set_sticky_state(&mut common, tab_type == *t);
		}

		Ok(())
	}

	fn register_widgets(&mut self) -> anyhow::Result<()> {
		// "X" button
		self.tasks.handle_button(
			&self.state.fetch_component_as::<ComponentButton>("btn_close")?,
			FrontendTask::HideDashboard,
		);

		// ################################
		// SIDE BUTTONS
		// ################################

		// "Home" side button
		let btn = self.state.fetch_component_as::<ComponentButton>("btn_side_home")?;
		self.tasks.handle_button(&btn, FrontendTask::SetTab(TabType::Home));
		self.side_buttons.push((TabType::Home, btn));

		// "Apps" side button
		let btn = self.state.fetch_component_as::<ComponentButton>("btn_side_apps")?;
		self.tasks.handle_button(&btn, FrontendTask::SetTab(TabType::Apps));
		self.side_buttons.push((TabType::Apps, btn));

		// "Games" side button
		let btn = self.state.fetch_component_as::<ComponentButton>("btn_side_games")?;
		self.tasks.handle_button(&btn, FrontendTask::SetTab(TabType::Games));
		self.side_buttons.push((TabType::Games, btn));

		// "Connections" side button
		let btn = self.state.fetch_component_as::<ComponentButton>("btn_side_connections")?;
		self.tasks.handle_button(&btn, FrontendTask::SetTab(TabType::Connections));
		self.side_buttons.push((TabType::Connections, btn));

		// "Monado side button"
		let btn = self.state.fetch_component_as::<ComponentButton>("btn_side_monado")?;
		self.tasks.handle_button(&btn, FrontendTask::SetTab(TabType::Monado));
		self.side_buttons.push((TabType::Monado, btn));

		// "WiVRn" side button
		let btn = self.state.fetch_component_as::<ComponentButton>("btn_side_wivrn")?;
		self.tasks.handle_button(&btn, FrontendTask::SetTab(TabType::Wivrn));
		self.side_buttons.push((TabType::Wivrn, btn));

		// "Settings" side button
		let btn = self.state.fetch_component_as::<ComponentButton>("btn_side_settings")?;
		self.tasks.handle_button(&btn, FrontendTask::SetTab(TabType::Settings));
		self.side_buttons.push((TabType::Settings, btn));

		// ################################
		// BOTTOM BAR BUTTONS
		// ################################

		// "Audio" bottom bar button
		self.tasks.handle_button(
			&self.state.fetch_component_as::<ComponentButton>("btn_audio")?,
			FrontendTask::ShowAudioSettings,
		);

		// "Recenter playspace" bottom bar button
		self.tasks.handle_button(
			&self.state.fetch_component_as::<ComponentButton>("btn_recenter")?,
			FrontendTask::RecenterPlayspace,
		);

		self.tasks.handle_button(
			&self.state.fetch_component_as::<ComponentButton>("btn_playspace")?,
			FrontendTask::ShowPlayspaceMenu,
		);

		self.tasks.handle_button(
			&self.state.fetch_component_as::<ComponentButton>("btn_battery")?,
			FrontendTask::ShowBatteryMenu,
		);

		self.tasks.handle_button(
			&self.state.fetch_component_as::<ComponentButton>("btn_ipd")?,
			FrontendTask::ShowIpdMenu,
		);

		// "Power" bottom bar button
		self.tasks.handle_button(
			&self.state.fetch_component_as::<ComponentButton>("btn_power")?,
			FrontendTask::ShowPowerMenu,
		);

		Ok(())
	}

	fn action_show_audio_settings(&mut self) -> anyhow::Result<()> {
		let state = self.open_shell_menu(
			&self.window_audio_settings.clone(),
			"Audio",
			"gui/view/audio_settings.xml",
		)?;
		for (id, microphone) in [("output_volume", false), ("mic_volume", true)] {
			let tasks = self.tasks.clone();
			let syncing = self.audio_syncing.clone();
			state
				.fetch_component_as::<ComponentSlider>(id)?
				.on_value_changed(Box::new(move |_, event| {
					if !syncing.get() {
						tasks.push(FrontendTask::AudioControl(if microphone {
							AudioControl::MicrophoneVolume(event.value)
						} else {
							AudioControl::OutputVolume(event.value)
						}));
					}
				}));
		}
		for (id, microphone) in [("output_mute", false), ("mic_mute", true)] {
			let tasks = self.tasks.clone();
			let syncing = self.audio_syncing.clone();
			state
				.fetch_component_as::<ComponentCheckbox>(id)?
				.on_toggle(Box::new(move |_, event| {
					if syncing.get() {
						return Ok(());
					}
					tasks.push(FrontendTask::AudioControl(if microphone {
						AudioControl::MicrophoneMute(event.checked)
					} else {
						AudioControl::OutputMute(event.checked)
					}));
					Ok(())
				}));
		}
		self.menu_audio = Some(state);
		// Controls only act once they show PipeWire's values (see update_audio_menu)
		self.audio_syncing.set(true);
		Ok(())
	}

	fn update_audio_menu(&mut self, data: &mut T) -> anyhow::Result<()> {
		let Some(state) = &mut self.menu_audio else {
			return Ok(());
		};
		if state.fetch_widget(&self.layout.state, "output_value").is_err() {
			return Ok(());
		}
		let audio = self.interface.headset_audio(data);
		self.audio_syncing.set(true);
		let result = (|| -> anyhow::Result<()> {
			for (prefix, endpoint) in [("output", audio.output), ("mic", audio.microphone)] {
				let label = state.fetch_widget(&self.layout.state, &format!("{prefix}_value"))?;
				let text = endpoint.map_or_else(
					|| "Unavailable".to_owned(),
					|endpoint| format!("{} %", endpoint.volume.round()),
				);
				label
					.widget
					.cast::<WidgetLabel>()?
					.set_text(&mut self.layout.common(), Translation::from_raw_text(&text));
				if let Some(endpoint) = endpoint {
					state
						.fetch_component_as::<ComponentSlider>(&format!("{prefix}_volume"))?
						.set_value_primary(&mut self.layout.common(), endpoint.volume);
					state
						.fetch_component_as::<ComponentCheckbox>(&format!("{prefix}_mute"))?
						.set_checked(&mut self.layout.common(), endpoint.muted);
				}
			}
			Ok(())
		})();
		// Until both endpoints were read, the controls still show their defaults and must not apply them
		self
			.audio_syncing
			.set(audio.output.is_none() || audio.microphone.is_none());
		result
	}

	fn open_shell_menu(&mut self, window: &WguiWindow, title: &str, path: &'static str) -> anyhow::Result<ParserState> {
		self.window_audio_settings.close();
		self.window_power.close();
		self.window_playspace.close();
		self.window_battery.close();
		self.window_controllers.close();
		self.window_ipd.close();
		window.open(&mut WguiWindowParams {
			position: Vec2::new(64.0, 64.0),
			layout: &mut self.layout,
			extra: WguiWindowParamsExtra {
				fixed_width: Some(400.0),
				placement: WguiWindowPlacement::BottomLeft,
				close_if_clicked_outside: true,
				title: Some(Translation::from_raw_text(title)),
				..Default::default()
			},
		})?;
		wgui::parser::parse_from_assets(
			&ParseDocumentParams {
				globals: self.globals.clone(),
				path: AssetPathRef::BuiltIn(path),
				extra: Default::default(),
			},
			&mut self.layout,
			window.get_content().id,
		)
	}

	fn action_show_power_menu(&mut self) -> anyhow::Result<()> {
		let state = self.open_shell_menu(&self.window_power.clone(), "Power", "gui/view/power_menu.xml")?;
		for action in ["sleep", "restart_stack", "restart", "poweroff", "steamvr"] {
			self.tasks.handle_button(
				&state.fetch_component_as::<ComponentButton>(action)?,
				FrontendTask::PowerAction(action),
			);
		}
		self.menu_power = Some(state);
		Ok(())
	}

	fn action_show_playspace_menu(&mut self, data: &mut T) -> anyhow::Result<()> {
		let state = self.open_shell_menu(
			&self.window_playspace.clone(),
			"Floor / playspace",
			"gui/view/playspace_menu.xml",
		)?;
		self.tasks.handle_button(
			&state.fetch_component_as::<ComponentButton>("detect_floor")?,
			FrontendTask::DetectFloor,
		);
		for (id, arg) in [("floor_down", "down"), ("floor_up", "up"), ("floor_auto", "auto")] {
			self.tasks.handle_button(
				&state.fetch_component_as::<ComponentButton>(id)?,
				FrontendTask::RunCommand("/data/frame-shell/bin/frame-floor".into(), vec![arg.into()]),
			);
		}
		let tasks = self.tasks.clone();
		state
			.fetch_component_as::<ComponentCheckbox>("debug_floor")?
			.on_toggle(Box::new(move |_, event| {
				tasks.push(FrontendTask::DebugFloor(event.checked));
				Ok(())
			}));
		self.menu_playspace = Some(state);
		self.update_playspace_menu(data)
	}

	fn action_show_battery_menu(&mut self, data: &mut T) -> anyhow::Result<()> {
		let state = self.open_shell_menu(
			&self.window_battery.clone(),
			"Battery / performance",
			"gui/view/battery_menu.xml",
		)?;
		for (id, mode) in [
			("mode_streaming", frame_power::PerformanceMode::StreamingOptimized),
			("mode_standard", frame_power::PerformanceMode::Standard),
		] {
			self.tasks.handle_button(
				&state.fetch_component_as::<ComponentButton>(id)?,
				FrontendTask::SetPerformanceMode(mode),
			);
		}
		self.menu_battery = Some(state);
		self.battery_updated = None;
		self.update_battery_menu(data)
	}

	/// Battery state, power draw and the performance mode, once a second while the menu is open
	fn update_battery_menu(&mut self, data: &mut T) -> anyhow::Result<()> {
		let Some(state) = &mut self.menu_battery else {
			return Ok(());
		};
		if self
			.battery_updated
			.is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(1))
		{
			return Ok(());
		}
		self.battery_updated = Some(std::time::Instant::now());
		let battery = frame_power::battery();
		let battery_text = match &battery {
			None => "Battery state unavailable".to_owned(),
			Some(battery) => {
				let status = if battery.external_power { "charging" } else { "on battery" };
				let mut text = if battery.full {
					"Full".to_owned()
				} else {
					format!("{} %, {status}", frame_power::shown_percent(battery.percent / 100.))
				};
				if let Some(seconds) = battery.seconds_left {
					let until = if battery.external_power { "until full" } else { "left" };
					text += &format!(", {}:{:02} h {until}", seconds / 3600, seconds / 60 % 60);
				}
				let mut details = Vec::new();
				if let Some(voltage) = battery.voltage {
					details.push(format!("{voltage:.2} V"));
				}
				if let Some(current) = battery.current {
					details.push(format!("{current:.2} A"));
				}
				if let Some(temperature) = battery.temperature {
					details.push(format!("{temperature:.1} °C"));
				}
				if let Some(health) = &battery.health {
					details.push(health.clone());
				}
				if !details.is_empty() {
					text += "\n";
					text += &details.join(", ");
				}
				text
			}
		};

		// The same rows every time, with what's unknown marked
		let watts = |watts: Option<f32>| watts.map_or_else(|| "–".to_owned(), |watts| format!("{watts:.1} W"));
		let power = frame_power::power();
		let charge = battery.as_ref().and_then(|battery| battery.charge_watts);
		let battery_row = match charge {
			Some(charge) if charge < -0.05 => format!("{:.1} W draining", -charge),
			Some(charge) if charge > 0.05 => format!("{charge:.1} W charging"),
			Some(_) => "idle".to_owned(),
			None => "–".to_owned(),
		};
		// The charger feeds the system and charges the battery. The PICO 4
		// exposes the charger input directly; the Steam Frame derives it.
		let charger = power
			.as_ref()
			.and_then(|power| power.charger)
			.or_else(|| {
				power
					.as_ref()
					.zip(charge)
					.and_then(|(power, charge)| power.system.map(|system| system + charge))
			});
		let charger_row = match &battery {
			Some(battery) if !battery.external_power => "not connected".to_owned(),
			_ => watts(charger),
		};
		// The PICO 4 has no system rail: the input power minus what the gauge
		// says goes into the battery is what the headset itself draws.
		let system = power
			.as_ref()
			.and_then(|power| power.system)
			.or_else(|| charger.zip(charge).map(|(charger, charge)| charger - charge))
			.or_else(|| charge.map(|charge| -charge))
			.or_else(|| charger);
		let temperature = |temperature: Option<f32>| {
			temperature.map_or_else(|| "–".to_owned(), |temperature| format!("{temperature:.1} °C"))
		};
		// The Steam Frame has per-rail monitors; the PICO 4 does not, so its
		// CPU and GPU rows are the hottest thermal sensors instead.
		let cpu_row = power.as_ref().and_then(|power| power.cpu).map_or_else(
			|| temperature(frame_power::cpu_temperature()),
			|watts| format!("{watts:.1} W"),
		);
		let gpu_row = power.as_ref().and_then(|power| power.gpu).map_or_else(
			|| temperature(frame_power::gpu_temperature()),
			|watts| format!("{watts:.1} W"),
		);
		let values = [watts(system), cpu_row, gpu_row, battery_row, charger_row].join("\n");

		for (id, text) in [
			("battery", battery_text.as_str()),
			("power_names", "System\nCPU\nGPU\nBattery\nCharger"),
			("power_values", values.as_str()),
		] {
			if let Ok(label) = state.fetch_widget(&self.layout.state, id) {
				label
					.widget
					.cast::<WidgetLabel>()?
					.set_text(&mut self.layout.common(), Translation::from_raw_text(text));
			}
		}
		// Controllers: the same rows every time, with what's unknown marked.
		let controllers = self.interface.controller_battery(data);
		for (name, battery, icon_id, label_id) in [
			("Left", controllers.left, "battery_left_icon", "battery_left"),
			("Right", controllers.right, "battery_right_icon", "battery_right"),
		] {
			let (text, color) = battery.map_or_else(
				|| (format!("{name}: –"), BATTERY_UNKNOWN),
				|battery| {
					let color = if battery.charging {
						BATTERY_CHARGING
					} else if battery.percent <= 20 {
						BATTERY_LOW
					} else if battery.percent <= 50 {
						BATTERY_MID
					} else {
						BATTERY_OK
					};
					let text = if battery.charging {
						format!("{name}: {} % (charging)", battery.percent)
					} else {
						format!("{name}: {} %", battery.percent)
					};
					(text, color)
				},
			);
			if let Ok(label) = state.fetch_widget(&self.layout.state, label_id) {
				let mut label = label.widget.cast::<WidgetLabel>()?;
				label.set_text(&mut self.layout.common(), Translation::from_raw_text(&text));
				label.set_color(&mut self.layout.common(), color.into(), false);
			}
			if let Ok(icon) = state.fetch_widget(&self.layout.state, icon_id) {
				icon.widget
					.cast::<WidgetSprite>()?
					.set_color(&mut self.layout.common(), color.into());
			}
		}

		let mode = frame_power::performance_mode();
		for (id, button_mode) in [
			("mode_streaming", frame_power::PerformanceMode::StreamingOptimized),
			("mode_standard", frame_power::PerformanceMode::Standard),
		] {
			state
				.fetch_component_as::<ComponentButton>(id)?
				.set_sticky_state(&mut self.layout.common(), mode == button_mode);
		}
		Ok(())
	}

	fn action_show_controller_menu(&mut self, data: &mut T, auto: bool) -> anyhow::Result<()> {
		let title = self.globals.i18n().translate("CONTROLLER_PAIRING.TITLE").to_string();
		let state = self.open_shell_menu(
			&self.window_controllers.clone(),
			&title,
			"gui/view/controller_menu.xml",
		)?;
		for (id, action) in [
			("pair_left", ControllerPairingAction::Pair(ControllerSide::Left)),
			("unpair_left", ControllerPairingAction::Unpair(ControllerSide::Left)),
			("pair_right", ControllerPairingAction::Pair(ControllerSide::Right)),
			("unpair_right", ControllerPairingAction::Unpair(ControllerSide::Right)),
			("scan", ControllerPairingAction::StartScan),
			("stop", ControllerPairingAction::Stop),
		] {
			self.tasks
				.handle_button(&state.fetch_component_as::<ComponentButton>(id)?, FrontendTask::ControllerPairing(action));
		}
		self.menu_controllers = Some(state);
		self.controllers_auto = auto;
		self.controllers_updated = None;
		if auto {
			// The startup window scans as soon as it opens; pairing needs no confirmation.
			self.interface.controller_pairing_action(data, ControllerPairingAction::StartScan);
		}
		self.update_controller_menu(data)
	}

	/// The controllers' binding state, refreshed twice a second while the menu is open.
	fn update_controller_menu(&mut self, data: &mut T) -> anyhow::Result<()> {
		if self.menu_controllers.is_some() && !self.window_controllers.is_open() {
			self.menu_controllers = None;
			if self.controllers_auto {
				self.controllers_auto = false;
				self
					.interface
					.controller_pairing_action(data, ControllerPairingAction::Stop);
			}
			return Ok(());
		}
		let Some(state) = &mut self.menu_controllers else {
			return Ok(());
		};
		if self
			.controllers_updated
			.is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(500))
		{
			return Ok(());
		}
		self.controllers_updated = Some(std::time::Instant::now());

		let pairing = self.interface.controller_pairing(data);
		let left_name = controller_side_name(&self.globals, ControllerSide::Left);
		let right_name = controller_side_name(&self.globals, ControllerSide::Right);
		for (id, side, side_name, connected, serial) in [
			(
				"left_status",
				ControllerSide::Left,
				left_name.as_str(),
				pairing.left_connected,
				&pairing.left_serial,
			),
			(
				"right_status",
				ControllerSide::Right,
				right_name.as_str(),
				pairing.right_connected,
				&pairing.right_serial,
			),
		] {
			if let Ok(label) = state.fetch_widget(&self.layout.state, id) {
				let color = if connected {
					BATTERY_OK
				} else if pairing.pairing == Some(side) {
					BATTERY_CHARGING
				} else {
					BATTERY_UNKNOWN
				};
				let text = if connected {
					serial.as_ref().map_or_else(
						|| pairing_translation("CONTROLLER_PAIRING.STATUS_CONNECTED_NO_SERIAL", &[side_name]),
						|serial| pairing_translation("CONTROLLER_PAIRING.STATUS_CONNECTED", &[side_name, serial]),
					)
				} else if pairing.pairing == Some(side) {
					pairing_translation("CONTROLLER_PAIRING.STATUS_PAIRING", &[side_name])
				} else {
					pairing_translation("CONTROLLER_PAIRING.STATUS_NOT_CONNECTED", &[side_name])
				};
				let mut label = label.widget.cast::<WidgetLabel>()?;
				label.set_text(&mut self.layout.common(), text);
				label.set_color(&mut self.layout.common(), color.into(), false);
			}
		}

		if let Ok(label) = state.fetch_widget(&self.layout.state, "controller_pairing_status") {
			let side_name = |side| controller_side_name(&self.globals, side);
			let text = match pairing.message {
				ControllerPairingMessage::None => {
					if pairing.available {
						pairing_translation("CONTROLLER_PAIRING.READY", &[])
					} else {
						pairing_translation("CONTROLLER_PAIRING.UNAVAILABLE", &[])
					}
				}
				ControllerPairingMessage::Listening(side) => {
					pairing_translation("CONTROLLER_PAIRING.LISTENING", &[&side_name(side)])
				}
				ControllerPairingMessage::Paired(side) => {
					pairing_translation("CONTROLLER_PAIRING.PAIRED", &[&side_name(side)])
				}
				ControllerPairingMessage::Timeout(side) => {
					pairing_translation("CONTROLLER_PAIRING.TIMEOUT", &[&side_name(side)])
				}
				ControllerPairingMessage::PairFailed(side) => {
					pairing_translation("CONTROLLER_PAIRING.PAIR_FAILED", &[&side_name(side)])
				}
				ControllerPairingMessage::Unpairing(side) => {
					pairing_translation("CONTROLLER_PAIRING.UNPAIRING", &[&side_name(side)])
				}
				ControllerPairingMessage::Unpaired(side) => {
					pairing_translation("CONTROLLER_PAIRING.UNPAIRED", &[&side_name(side)])
				}
				ControllerPairingMessage::UnpairFailed(side) => {
					pairing_translation("CONTROLLER_PAIRING.UNPAIR_FAILED", &[&side_name(side)])
				}
				ControllerPairingMessage::BothConnected => {
					pairing_translation("CONTROLLER_PAIRING.BOTH_CONNECTED", &[])
				}
				ControllerPairingMessage::Stopped => pairing_translation("CONTROLLER_PAIRING.STOPPED", &[]),
				ControllerPairingMessage::ConnectionClosed => {
					pairing_translation("CONTROLLER_PAIRING.CONNECTION_CLOSED", &[])
				}
				ControllerPairingMessage::Unavailable => {
					pairing_translation("CONTROLLER_PAIRING.UNAVAILABLE", &[])
				}
			};
			label
				.widget
				.cast::<WidgetLabel>()?
				.set_text(&mut self.layout.common(), text);
		}

		let busy = pairing.pairing.is_some() || pairing.scanning;
		let enabled = [
			(
				"pair_left",
				pairing.available && !busy && !pairing.left_connected,
			),
			(
				"unpair_left",
				pairing.available && !busy && pairing.left_connected,
			),
			(
				"pair_right",
				pairing.available && !busy && !pairing.right_connected,
			),
			(
				"unpair_right",
				pairing.available && !busy && pairing.right_connected,
			),
			(
				"scan",
				pairing.available
					&& !busy
					&& (!pairing.left_connected || !pairing.right_connected),
			),
			("stop", pairing.available && busy),
		];
		for (id, enabled) in enabled {
			state
				.fetch_component_as::<ComponentButton>(id)?
				.set_enabled(&mut self.layout.common(), enabled);
		}
		Ok(())
	}

	fn action_show_ipd_menu(&mut self, data: &mut T) -> anyhow::Result<()> {
		let state = self.open_shell_menu(
			&self.window_ipd.clone(),
			"IPD (lens separation)",
			"gui/view/ipd_menu.xml",
		)?;

		let actual = self.interface.hmd_stats(data).ipd;
		let target = if actual > 0.0 { actual } else { self.ipd_target };
		self.ipd_target = target;

		let slider = state.fetch_component_as::<ComponentSlider>("slider_ipd")?;
		// Set it before the callback: opening the menu must not move the lenses.
		slider.set_value_primary(&mut self.layout.common(), target);
		let tasks = self.tasks.clone();
		slider.on_value_changed(Box::new(move |_common, e| {
			tasks.push(FrontendTask::SetIpd(e.value));
		}));

		for (id, delta) in [("ipd_minus", -0.5), ("ipd_plus", 0.5)] {
			self.tasks.handle_button(
				&state.fetch_component_as::<ComponentButton>(id)?,
				FrontendTask::NudgeIpd(delta),
			);
		}

		self.menu_ipd = Some(state);
		self.ipd_updated = None;
		self.update_ipd_menu(data)
	}

	fn action_set_ipd(&mut self, data: &mut T, mm: f32) {
		self.ipd_target = mm;
		if let Err(e) = self.interface.ipd_set(data, mm) {
			self.tasks.push(FrontendTask::PushToast(Translation::from_raw_text_string(format!(
				"IPD: {e}"
			))));
		}
	}

	fn action_nudge_ipd(&mut self, delta: f32) {
		let target = (self.ipd_target + delta).clamp(
			wlx_common::dash_interface::IPD_MIN_MM,
			wlx_common::dash_interface::IPD_MAX_MM,
		);
		self.ipd_target = target;

		let slider = self
			.menu_ipd
			.as_ref()
			.and_then(|state| state.fetch_component_as::<ComponentSlider>("slider_ipd").ok());
		if let Some(slider) = slider {
			// Its on_value_changed sends the move.
			slider.set_value_primary(&mut self.layout.common(), target);
		} else {
			self.tasks.push(FrontendTask::SetIpd(target));
		}
	}

	/// The measured IPD under the slider, refreshed while the quick menu is open.
	fn update_ipd_menu(&mut self, data: &mut T) -> anyhow::Result<()> {
		let Some(state) = &mut self.menu_ipd else {
			return Ok(());
		};
		if self
			.ipd_updated
			.is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(250))
		{
			return Ok(());
		}
		self.ipd_updated = Some(std::time::Instant::now());

		let actual = self.interface.hmd_stats(data).ipd;
		let text = if actual > 0.0 {
			format!("{actual:.2} mm")
		} else {
			"–".to_owned()
		};
		if let Ok(label) = state.fetch_widget(&self.layout.state, "ipd_value") {
			label
				.widget
				.cast::<WidgetLabel>()?
				.set_text(&mut self.layout.common(), Translation::from_raw_text(&text));
		}
		Ok(())
	}

	fn update_playspace_menu(&mut self, data: &mut T) -> anyhow::Result<()> {
		let Some(state) = &mut self.menu_playspace else {
			return Ok(());
		};
		let Ok(label) = state.fetch_widget(&self.layout.state, "status") else {
			return Ok(());
		};
		let status = self.interface.floor_status(data);
		let text = match status.remaining_seconds {
			Some(seconds) => format!("Collecting floor samples: {seconds} s remaining"),
			None => "Floor height is fixed.".to_owned(),
		};
		label
			.widget
			.cast::<WidgetLabel>()?
			.set_text(&mut self.layout.common(), Translation::from_raw_text(&text));
		state
			.fetch_component_as::<ComponentCheckbox>("debug_floor")?
			.set_checked(&mut self.layout.common(), status.debug_visible);
		Ok(())
	}

	fn action_recenter_playspace(&mut self, data: &mut T) -> anyhow::Result<()> {
		self.interface.playspace_task(data, DashPlayspaceTask::Recenter)?;
		Ok(())
	}

	fn action_hide_dashboard(&mut self, data: &mut T) {
		if self.controllers_auto {
			self.controllers_auto = false;
			self
				.interface
				.controller_pairing_action(data, ControllerPairingAction::Stop);
			self.window_controllers.close();
			self.menu_controllers = None;
		}
		self.interface.toggle_dashboard(data);
	}

	fn action_tutorial_graduated(&mut self, data: &mut T) {
		let config = self.interface.general_config(data);
		config.tutorial_graduated = true;
		self.interface.config_changed(data, ConfigChangeKind::Other);
	}

	fn action_open_url(&mut self, url: Rc<str>) {
		let _ = std::process::Command::new("xdg-open").arg(url.as_ref()).spawn();
		self
			.tasks
			.push(FrontendTask::PushToast(Translation::from_raw_text_string(format!(
				"Opened URL: {}",
				url
			))));
	}

	fn action_run_command(&mut self, command: String, args: Vec<String>) {
		if let Err(e) = Command::new(command).args(args).spawn() {
			self
				.tasks
				.push(FrontendTask::PushToast(Translation::from_raw_text_string(format!(
					"Failed to launch command: {e}"
				))))
		};
	}
}

