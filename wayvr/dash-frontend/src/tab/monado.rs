use std::{collections::HashMap, marker::PhantomData, rc::Rc};

use wgui::{
	assets::AssetPathRef,
	components::{
		ComponentTrait,
		bar_graph::{ComponentBarGraph, ValueCell},
		button::ComponentButton,
		checkbox::ComponentCheckbox,
		color_selector::{ColorSelectorChangedCallback, ComponentColorSelector},
		radio_group::ComponentRadioGroup,
		slider::{ComponentSlider, SliderValueChangedCallback},
		tabs::ComponentTabs,
	},
	drawing::Color,
	globals::WguiGlobals,
	i18n::Translation,
	layout::{Layout, WidgetID, WidgetPair},
	parser::{self, Fetchable, ParseDocumentParams, ParserState, TemplateParams},
	task::Tasks,
	widget::label::WidgetLabel,
};
use wlx_common::{
	config::GeneralConfig,
	dash_interface::{self, ConfigChangeKind, MonadoDumpSessionFrame, ServiceCommand, ServiceStatus},
};

use crate::{
	frontend::{Frontend, FrontendTask},
	tab::{Tab, TabType},
};

#[derive(Clone)]
enum TabNameEnum {
	ProcessList,
	Services,
	GeneralSettings,
	DebugTimings,
}

impl TabNameEnum {
	fn from_string(s: &str) -> Option<Self> {
		match s {
			"process_list" => Some(TabNameEnum::ProcessList),
			"services" => Some(TabNameEnum::Services),
			"general_settings" => Some(TabNameEnum::GeneralSettings),
			"debug_timings" => Some(TabNameEnum::DebugTimings),
			_ => None,
		}
	}
}

#[derive(Clone)]
enum Task {
	SetBrightness(f32),
	SetDisplayRefreshRate(f32),
	SetIpd(f32),
	SetTab(TabNameEnum),

	// `ProcessList` tab
	ProcessListRefresh,
	ProcessListFocusClient(i64),
	ProcessListTerminate(i64, bool),

	// `Services` tab
	ServicesRefresh,
	ServiceStart(String),
	ServiceStop(String),
	ServiceSetAutostart(String, bool),

	// `DebugTimings` tab
	DebugTimingsRefreshSessionList,
	DebugTimingsSetSessionId(i64),

	GeneralSettingsChromaUpdate,
}

struct SubtabProcessList {
	id_list_parent: WidgetID,
	state: ParserState,
	cells: Vec<parser::ParserData>,
}

struct SubtabServices {
	state: ParserState,
	id_list_parent: WidgetID,
	cells: Vec<parser::ParserData>,
	statuses: Vec<ServiceStatus>,
}

struct SubtabGeneralSettings {
	#[allow(dead_code)]
	state: ParserState,

	/// None when the runtime has no XR_FB_display_refresh_rate.
	radio_refresh_rate: Option<Rc<ComponentRadioGroup>>,
	label_refresh_rate: Option<WidgetPair>,

	slider_keying_curve: Rc<ComponentSlider>,
	slider_keying_despill: Rc<ComponentSlider>,
	slider_keying_hue_range: Rc<ComponentSlider>,
	slider_keying_saturation_range: Rc<ComponentSlider>,
	slider_keying_value_range: Rc<ComponentSlider>,
	cs_keying: Rc<ComponentColorSelector>,
}

struct DebugGraph {
	graph: Rc<ComponentBarGraph>,
}

struct DebugSessionList {
	#[allow(dead_code)]
	buttons: Vec<Rc<ComponentButton>>,
}

struct TimingsSession {
	resolved_name: Option<String>,
	last_frame: MonadoDumpSessionFrame,
}

struct Graphs {
	predicted_display_time: DebugGraph,
	predicted_frame_time: DebugGraph,
	predicted_wake_up_time: DebugGraph,
	predicted_gpu_done_time: DebugGraph,
	predicted_display_period: DebugGraph,
	display_time: DebugGraph,
	when_predicted: DebugGraph,
	when_wait_woke: DebugGraph,
	when_begin: DebugGraph,
	when_delivered: DebugGraph,
	when_gpu_done: DebugGraph,
}

type SessionsMap = HashMap<i64 /* session id */, TimingsSession>;

struct SubtabDebugTimings {
	#[allow(dead_code)]
	state: ParserState,

	graphs: Option<Graphs>,
	session_list: DebugSessionList,
	selected_session_id: Option<i64>,

	id_sessions_list_parent: WidgetID,
	id_timings_parent: WidgetID,

	sessions: SessionsMap,
}

#[allow(dead_code)]
#[allow(clippy::large_enum_variant)]
enum Subtab {
	Empty,
	ProcessList(SubtabProcessList),
	Services(SubtabServices),
	GeneralSettings(SubtabGeneralSettings),
	DebugTimings(SubtabDebugTimings),
}

pub struct TabMonado<T> {
	#[allow(dead_code)]
	state: ParserState,
	tasks: Tasks<Task>,

	marker: PhantomData<T>,

	id_content: WidgetID,
	subtab: Subtab,

	ticks: u32,
}

impl<T> Tab<T> for TabMonado<T> {
	fn get_type(&self) -> TabType {
		TabType::Games
	}

	fn update(&mut self, frontend: &mut Frontend<T>, _time_ms: u32, data: &mut T) -> anyhow::Result<()> {
		for task in self.tasks.drain() {
			match task {
				Task::ProcessListRefresh => {
					if let Subtab::ProcessList(process_list) = &mut self.subtab {
						process_list.refresh(frontend, data, &self.tasks)?;
					}
				}
				Task::ProcessListFocusClient(client_id) => {
					if let Subtab::ProcessList(process_list) = &mut self.subtab {
						process_list.focus_client(frontend, data, client_id, &self.tasks)?;
					}
				}
				Task::ProcessListTerminate(client_id, kill) => {
					if let Subtab::ProcessList(process_list) = &mut self.subtab {
						process_list.terminate_client(frontend, data, client_id, kill, &self.tasks)?;
					}
				}
				Task::ServicesRefresh => {
					if let Subtab::Services(services) = &mut self.subtab {
						services.refresh(frontend, data, &self.tasks)?;
					}
				}
				Task::ServiceStart(id) => {
					self.service_command(frontend, data, ServiceCommand::Start(id));
				}
				Task::ServiceStop(id) => {
					self.service_command(frontend, data, ServiceCommand::Stop(id));
				}
				Task::ServiceSetAutostart(id, enabled) => {
					self.service_command(frontend, data, ServiceCommand::SetAutostart(id, enabled));
				}
				Task::DebugTimingsRefreshSessionList => {
					if let Subtab::DebugTimings(tab) = &mut self.subtab {
						tab.refresh_session_list(&mut frontend.layout, &self.tasks)?;
					}
				}
				Task::DebugTimingsSetSessionId(session_id) => {
					if let Subtab::DebugTimings(tab) = &mut self.subtab {
						tab.set_session_id(&mut frontend.layout, session_id)?;
					}
				}
				Task::GeneralSettingsChromaUpdate => {
					if let Subtab::GeneralSettings(tab) = &mut self.subtab {
						tab.chroma_update(frontend.interface.general_config(data));
						frontend
							.interface
							.config_changed(data, ConfigChangeKind::EnvironmentBlend);
					}
				}
				Task::SetBrightness(brightness) => self.set_brightness(frontend, data, brightness),
				Task::SetDisplayRefreshRate(rate) => self.set_display_refresh_rate(frontend, data, rate),
				Task::SetIpd(mm) => self.set_ipd(frontend, data, mm),
				Task::SetTab(tab) => {
					frontend.layout.remove_children(self.id_content);
					match tab {
						TabNameEnum::ProcessList => {
							self.tasks.push(Task::ProcessListRefresh);
							self.subtab = Subtab::ProcessList(SubtabProcessList::new(self.id_content, frontend)?)
						}
						TabNameEnum::Services => {
							self.subtab = Subtab::Services(SubtabServices::new(self.id_content, frontend, &self.tasks)?);
							self.tasks.push(Task::ServicesRefresh);
						}
						TabNameEnum::GeneralSettings => {
							self.subtab = Subtab::GeneralSettings(SubtabGeneralSettings::new(
								self.id_content,
								frontend,
								data,
								&self.tasks,
							)?)
						}
						TabNameEnum::DebugTimings => {
							self.subtab = Subtab::DebugTimings(SubtabDebugTimings::new(self.id_content, frontend, &self.tasks)?)
						}
					}
				}
			}
		}

		match &mut self.subtab {
			Subtab::Empty => {}
			Subtab::ProcessList(_) => {
				// every few seconds
				if let Subtab::ProcessList(_) = &self.subtab
					&& self.ticks.is_multiple_of(500)
				{
					self.tasks.push(Task::ProcessListRefresh);
				}
			}
			Subtab::Services(_) => {
				// systemd state changes slowly; twice a second is plenty
				if let Subtab::Services(_) = &self.subtab
					&& self.ticks.is_multiple_of(180)
				{
					self.tasks.push(Task::ServicesRefresh);
				}
			}
			Subtab::GeneralSettings(tab) => {
				// Every third of a second or so, follow the lenses and the panel.
				if self.ticks.is_multiple_of(30) {
					tab.update_ipd(frontend, data)?;
					tab.update_refresh_rate(frontend, data)?;
				}
			}
			Subtab::DebugTimings(timings) => {
				timings.update(&self.tasks, data, frontend)?;
			}
		}

		self.ticks += 1;

		Ok(())
	}
}

fn doc_params_monado(globals: &'_ WguiGlobals) -> ParseDocumentParams<'_> {
	ParseDocumentParams {
		globals: globals.clone(),
		path: AssetPathRef::BuiltIn("gui/tab/monado.xml"),
		extra: Default::default(),
	}
}

fn doc_params_tab_process_list(globals: &'_ WguiGlobals) -> ParseDocumentParams<'_> {
	ParseDocumentParams {
		globals: globals.clone(),
		path: AssetPathRef::BuiltIn("gui/tab/monado_tab_process_list.xml"),
		extra: Default::default(),
	}
}

fn doc_params_tab_services(globals: &'_ WguiGlobals) -> ParseDocumentParams<'_> {
	ParseDocumentParams {
		globals: globals.clone(),
		path: AssetPathRef::BuiltIn("gui/tab/monado_tab_services.xml"),
		extra: Default::default(),
	}
}

fn doc_params_tab_general_settings(globals: &'_ WguiGlobals) -> ParseDocumentParams<'_> {
	ParseDocumentParams {
		globals: globals.clone(),
		path: AssetPathRef::BuiltIn("gui/tab/monado_tab_general_settings.xml"),
		extra: Default::default(),
	}
}

fn doc_params_tab_debug_timings(globals: &'_ WguiGlobals) -> ParseDocumentParams<'_> {
	ParseDocumentParams {
		globals: globals.clone(),
		path: AssetPathRef::BuiltIn("gui/tab/monado_tab_debug_timings.xml"),
		extra: Default::default(),
	}
}

fn yesno(n: bool) -> &'static str {
	match n {
		true => "yes",
		false => "no",
	}
}

const SLIDER_MULTIPLIER: f32 = 100.0;

impl SubtabGeneralSettings {
	fn new<T>(
		parent_id: WidgetID,
		frontend: &mut Frontend<T>,
		data: &mut T,
		tasks: &Tasks<Task>,
	) -> anyhow::Result<Self> {
		let mut state = wgui::parser::parse_from_assets(
			&doc_params_tab_general_settings(&frontend.globals),
			&mut frontend.layout,
			parent_id,
		)?;

		// get brightness
		let slider_brightness = state.fetch_component_as::<ComponentSlider>("slider_brightness")?;
		if let Some(brightness) = frontend.interface.monado_brightness_get(data) {
			slider_brightness.set_value_primary(&mut frontend.layout.common(), brightness * 100.0);

			slider_brightness.on_value_changed({
				let tasks = tasks.clone();
				Box::new(move |_common, e| {
					tasks.push(Task::SetBrightness(e.value / 100.0));
				})
			});
		}

		// The lens motor's position; the slider holds the target while the label shows
		// where the lenses actually got to.
		let ipd = frontend.interface.hmd_stats(data).ipd;
		let slider_ipd = state.fetch_component_as::<ComponentSlider>("slider_ipd")?;
		slider_ipd.set_value_primary(&mut frontend.layout.common(), if ipd > 0.0 { ipd } else { 63.5 });
		slider_ipd.on_value_changed({
			let tasks = tasks.clone();
			Box::new(move |_common, e| tasks.push(Task::SetIpd(e.value)))
		});

		// The panel's refresh rates. The runtime reports them, so a device with
		// other modes gets those without a shell change; without the extension
		// the row disappears.
		let radio_refresh_rate = state.fetch_component_as::<ComponentRadioGroup>("radio_refresh_rate")?;
		// Components are not in the plain widget ID table; ask the component.
		let id_radio = radio_refresh_rate.base().get_id();
		let rates = frontend.interface.display_refresh_rates(data);
		let (radio_refresh_rate, label_refresh_rate) = if rates.is_empty() {
			for id in [
				"label_refresh_rate_title",
				"label_refresh_rate",
				"label_refresh_rate_hint",
			] {
				if let Ok(id) = state.get_widget_id(id) {
					frontend.layout.remove_widget(id);
				}
			}
			frontend.layout.remove_widget(id_radio);
			(None, None)
		} else {
			let globals = frontend.globals.clone();
			let doc_params = doc_params_tab_general_settings(&globals);
			for rate in &rates {
				let mut params = TemplateParams::new();
				params.insert_str("text", format!("{rate:.0} Hz"));
				params.insert_str("value", format!("{rate}"));
				state.instantiate_template(&doc_params, "RefreshRateOption", &mut frontend.layout, id_radio, params)?;
			}

			if let Some(current) = frontend.interface.display_refresh_rate(data) {
				let _ = radio_refresh_rate.set_value(&mut frontend.layout.common(), &format!("{current}"));
			}
			radio_refresh_rate.on_value_changed({
				let tasks = tasks.clone();
				Box::new(move |_common, event| {
					if let Some(value) = &event.value
						&& let Ok(rate) = value.trim().parse::<f32>()
					{
						tasks.push(Task::SetDisplayRefreshRate(rate));
					}
					Ok(())
				})
			});

			let label = state.fetch_widget(&frontend.layout.state, "label_refresh_rate").ok();
			(Some(radio_refresh_rate), label)
		};

		let config = frontend.interface.general_config(data);

		let cs_keying = state.fetch_component_as::<ComponentColorSelector>("cs_keying")?;
		let slider_keying_despill = state.fetch_component_as::<ComponentSlider>("slider_keying_despill")?;
		let slider_keying_curve = state.fetch_component_as::<ComponentSlider>("slider_keying_curve")?;
		let slider_keying_hue_range = state.fetch_component_as::<ComponentSlider>("slider_keying_hue_range")?;
		let slider_keying_saturation_range =
			state.fetch_component_as::<ComponentSlider>("slider_keying_saturation_range")?;
		let slider_keying_value_range = state.fetch_component_as::<ComponentSlider>("slider_keying_value_range")?;

		{
			let mut common = frontend.layout.common();

			// set initial values
			let (rgb, range_h, range_s, range_v) = config.chroma_key_params.get_rgb_and_hsv_ranges();
			slider_keying_curve.set_value_primary(&mut common, config.chroma_key_params.curve * SLIDER_MULTIPLIER);
			slider_keying_despill.set_value_primary(&mut common, config.chroma_key_params.despill * SLIDER_MULTIPLIER);
			slider_keying_hue_range.set_value_primary(&mut common, range_h * SLIDER_MULTIPLIER);
			slider_keying_saturation_range.set_value_primary(&mut common, range_s * SLIDER_MULTIPLIER);
			slider_keying_value_range.set_value_primary(&mut common, range_v * SLIDER_MULTIPLIER);
			cs_keying.set_color(&mut common, rgb);

			// prepare callbacks
			fn get_slider_callback(tasks: &Tasks<Task>) -> SliderValueChangedCallback {
				Box::new({
					let tasks = tasks.clone();
					move |_, _| {
						tasks.push(Task::GeneralSettingsChromaUpdate);
					}
				})
			}

			fn get_color_selector_callback(tasks: &Tasks<Task>) -> ColorSelectorChangedCallback {
				Box::new({
					let tasks = tasks.clone();
					move |_, _| {
						tasks.push(Task::GeneralSettingsChromaUpdate);
					}
				})
			}
			slider_keying_curve.on_value_changed(get_slider_callback(tasks));
			slider_keying_despill.on_value_changed(get_slider_callback(tasks));
			slider_keying_hue_range.on_value_changed(get_slider_callback(tasks));
			slider_keying_saturation_range.on_value_changed(get_slider_callback(tasks));
			slider_keying_value_range.on_value_changed(get_slider_callback(tasks));
			cs_keying.on_changed(get_color_selector_callback(tasks));
		}

		Ok(Self {
			state,
			radio_refresh_rate,
			label_refresh_rate,
			slider_keying_curve,
			slider_keying_despill,
			slider_keying_hue_range,
			slider_keying_saturation_range,
			slider_keying_value_range,
			cs_keying,
		})
	}

	fn update_ipd<T>(&mut self, frontend: &mut Frontend<T>, data: &mut T) -> anyhow::Result<()> {
		let actual = frontend.interface.hmd_stats(data).ipd;
		let text = if actual > 0.0 {
			format!("{actual:.2} mm")
		} else {
			"–".to_owned()
		};
		let Ok(label) = self.state.fetch_widget(&frontend.layout.state, "label_ipd") else {
			return Ok(());
		};
		label
			.widget
			.cast::<WidgetLabel>()?
			.set_text(&mut frontend.layout.common(), Translation::from_raw_text(&text));
		Ok(())
	}

	/// Follow the rate the runtime reports, e.g. after a fallback or a restart.
	fn update_refresh_rate<T>(&mut self, frontend: &mut Frontend<T>, data: &mut T) -> anyhow::Result<()> {
		let current = frontend.interface.display_refresh_rate(data);
		if let (Some(radio), Some(current)) = (&self.radio_refresh_rate, current) {
			let value = format!("{current}");
			if radio.get_value().is_none_or(|shown| &*shown != value) {
				let _ = radio.set_value(&mut frontend.layout.common(), &value);
			}
		}
		if let Some(label) = &self.label_refresh_rate {
			let text = match current {
				Some(rate) => format!("{rate:.0} Hz"),
				None => "–".to_owned(),
			};
			label
				.widget
				.cast::<WidgetLabel>()?
				.set_text(&mut frontend.layout.common(), Translation::from_raw_text(&text));
		}
		Ok(())
	}

	fn chroma_update(&mut self, config: &mut GeneralConfig) {
		let val_curve = self.slider_keying_curve.get_value_primary();
		let val_despill = self.slider_keying_despill.get_value_primary();
		let val_range_h = self.slider_keying_hue_range.get_value_primary();
		let val_range_s = self.slider_keying_saturation_range.get_value_primary();
		let val_range_v = self.slider_keying_value_range.get_value_primary();
		let val_rgb = self.cs_keying.get_color();

		config.chroma_key_params.despill = val_despill / SLIDER_MULTIPLIER;
		config.chroma_key_params.curve = val_curve / SLIDER_MULTIPLIER;
		config.chroma_key_params.update_hsv_range_from_rgb(
			val_rgb,
			val_range_h / SLIDER_MULTIPLIER,
			val_range_s / SLIDER_MULTIPLIER,
			val_range_v / SLIDER_MULTIPLIER,
		);
	}
}

fn mount_sessions_list(
	state: &mut ParserState,
	layout: &mut Layout,
	tasks: &Tasks<Task>,
	id_parent: WidgetID,
	sessions: &SessionsMap,
) -> anyhow::Result<DebugSessionList> {
	let mut buttons = Vec::new();
	let globals = layout.state.globals.clone();
	layout.remove_children(id_parent);

	for (session_id, session) in sessions {
		let mut params = TemplateParams::new();

		params.insert_rc(
			"text",
			format!(
				"{} (ID {})",
				session.resolved_name.as_ref().map_or("Unknown", |s| s.as_str()),
				session_id,
			)
			.into(),
		);

		let data = state.realize_template(
			&doc_params_tab_debug_timings(&globals),
			"SessionButton",
			layout,
			id_parent,
			params,
		)?;

		let button = data.fetch_component_as::<ComponentButton>("button")?;

		button.on_click({
			let tasks = tasks.clone();
			let session_id = *session_id;
			Rc::new(move |_, _| {
				tasks.push(Task::DebugTimingsSetSessionId(session_id));
				Ok(())
			})
		});

		buttons.push(button);
	}

	Ok(DebugSessionList { buttons })
}

fn mount_graph(
	state: &mut ParserState,
	layout: &mut Layout,
	id_parent: WidgetID,
	name: &'static str,
	limits: (f32, f32),
) -> anyhow::Result<DebugGraph> {
	let globals = layout.state.globals.clone();
	let mut params = TemplateParams::new();
	params.insert("name", name);
	params.insert_rc("limit_min", limits.0.to_string().into());
	params.insert_rc("limit_max", limits.1.to_string().into());

	let data = state.realize_template(
		&doc_params_tab_debug_timings(&globals),
		"DebugGraph",
		layout,
		id_parent,
		params,
	)?;

	let graph = data.fetch_component_as::<ComponentBarGraph>("graph")?;
	Ok(DebugGraph { graph })
}

fn ns_to_ms(ns: i64) -> f32 {
	(ns / 1000) as f32 / 1000.0
}

impl SubtabDebugTimings {
	fn new<T>(parent_id: WidgetID, frontend: &mut Frontend<T>, tasks: &Tasks<Task>) -> anyhow::Result<Self> {
		let mut state = wgui::parser::parse_from_assets(
			&doc_params_tab_debug_timings(&frontend.globals),
			&mut frontend.layout,
			parent_id,
		)?;

		let id_timings_parent = state.get_widget_id("timings_parent")?;
		let id_sessions_list_parent = state.get_widget_id("session_list_parent")?;

		let sessions = Default::default();

		let session_list = mount_sessions_list(
			&mut state,
			&mut frontend.layout,
			tasks,
			id_sessions_list_parent,
			&sessions,
		)?;

		Ok(Self {
			state,
			graphs: None,
			session_list,
			id_sessions_list_parent,
			id_timings_parent,
			sessions,
			selected_session_id: None,
		})
	}

	fn set_session_id(&mut self, layout: &mut Layout, session_id: i64) -> anyhow::Result<()> {
		layout.remove_children(self.id_timings_parent);

		let mut graph = |name: &'static str, limits: (f32, f32)| -> anyhow::Result<DebugGraph> {
			mount_graph(&mut self.state, layout, self.id_timings_parent, name, limits)
		};

		// populate graphs
		self.graphs = Some(Graphs {
			predicted_display_time: graph("Predicted display time", (0.0, 30.0))?,
			predicted_frame_time: graph("Predicted frame time", (0.0, 30.0))?,
			predicted_wake_up_time: graph("Predicted wake-up time", (0.0, 30.0))?,
			predicted_gpu_done_time: graph("Predicted GPU done time", (0.0, 30.0))?,
			predicted_display_period: graph("Predicted display period", (0.0, 30.0))?,
			display_time: graph("Display time", (0.0, 30.0))?,
			when_predicted: graph("When predicted", (0.0, 30.0))?,
			when_wait_woke: graph("When wait woke", (0.0, 30.0))?,
			when_begin: graph("When begin", (0.0, 30.0))?,
			when_delivered: graph("When delivered", (0.0, 30.0))?,
			when_gpu_done: graph("When GPU done", (0.0, 30.0))?,
		});

		self.selected_session_id = Some(session_id);

		Ok(())
	}

	fn refresh_session_list(&mut self, layout: &mut Layout, tasks: &Tasks<Task>) -> anyhow::Result<()> {
		self.session_list = mount_sessions_list(
			&mut self.state,
			layout,
			tasks,
			self.id_sessions_list_parent,
			&self.sessions,
		)?;
		Ok(())
	}

	fn update<T>(&mut self, tasks: &Tasks<Task>, data: &mut T, frontend: &mut Frontend<T>) -> anyhow::Result<()> {
		if !frontend.interface.monado_metrics_set_enabled(data, true) {
			return Ok(());
		}

		let frames = frontend.interface.monado_metrics_dump_session_frames(data);
		if frames.is_empty() {
			return Ok(());
		}

		let col_green = Color::new(0.0, 1.0, 0.0, 1.0);

		for frame in frames {
			//log::info!("{:?}", frame);

			match self.sessions.get_mut(&frame.session_id) {
				Some(session) => {
					if let Some(graphs) = &mut self.graphs
						&& let Some(selected_session_id) = self.selected_session_id
						&& selected_session_id == frame.session_id
					{
						let predicted_display_time = ns_to_ms(session.last_frame.predicted_display_time_ns as i64);
						let predicted_frame_time = ns_to_ms(frame.predicted_frame_time_ns as i64);
						let predicted_wake_up_time =
							ns_to_ms(frame.predicted_wake_up_time_ns as i64 - session.last_frame.predicted_wake_up_time_ns as i64);
						let predicted_gpu_done_time =
							ns_to_ms(frame.predicted_gpu_done_time_ns as i64 - session.last_frame.predicted_gpu_done_time_ns as i64);
						let predicted_display_period = ns_to_ms(session.last_frame.predicted_display_period_ns as i64); // 6.944 ms for 144Hz
						let display_time = ns_to_ms(frame.display_time_ns as i64 - session.last_frame.display_time_ns as i64);
						let when_predicted = ns_to_ms(frame.when_predicted_ns as i64 - session.last_frame.when_predicted_ns as i64);
						let when_wait_woke = ns_to_ms(frame.when_wait_woke_ns as i64 - session.last_frame.when_wait_woke_ns as i64);
						let when_begin = ns_to_ms(frame.when_begin_ns as i64 - session.last_frame.when_begin_ns as i64);
						let when_delivered = ns_to_ms(frame.when_delivered_ns as i64 - session.last_frame.when_delivered_ns as i64);
						let when_gpu_done = ns_to_ms(frame.when_gpu_done_ns as i64 - session.last_frame.when_gpu_done_ns as i64);

						graphs.predicted_display_time.graph.push_value(ValueCell {
							value: predicted_display_time,
							color: col_green,
						});

						graphs.predicted_frame_time.graph.push_value(ValueCell {
							value: predicted_frame_time,
							color: col_green,
						});

						graphs.predicted_wake_up_time.graph.push_value(ValueCell {
							value: predicted_wake_up_time,
							color: col_green,
						});

						graphs.predicted_gpu_done_time.graph.push_value(ValueCell {
							value: predicted_gpu_done_time,
							color: col_green,
						});

						graphs.predicted_display_period.graph.push_value(ValueCell {
							value: predicted_display_period,
							color: col_green,
						});

						graphs.display_time.graph.push_value(ValueCell {
							value: display_time,
							color: col_green,
						});

						graphs.when_predicted.graph.push_value(ValueCell {
							value: when_predicted,
							color: col_green,
						});

						graphs.when_wait_woke.graph.push_value(ValueCell {
							value: when_wait_woke,
							color: col_green,
						});

						graphs.when_begin.graph.push_value(ValueCell {
							value: when_begin,
							color: col_green,
						});

						graphs.when_delivered.graph.push_value(ValueCell {
							value: when_delivered,
							color: col_green,
						});

						graphs.when_gpu_done.graph.push_value(ValueCell {
							value: when_gpu_done,
							color: col_green,
						});
					}

					session.last_frame = frame;
				}
				None => {
					self.sessions.insert(
						frame.session_id,
						TimingsSession {
							last_frame: frame,
							resolved_name: None, /* TODO! find client ID from session ID */
						},
					);
					tasks.push(Task::DebugTimingsRefreshSessionList);
				}
			}
		}

		frontend.layout.mark_redraw();

		Ok(())
	}
}

fn service_state_key(state: &str) -> &'static str {
	match state {
		"active" => "SERVICES.STATE_ACTIVE",
		"inactive" => "SERVICES.STATE_INACTIVE",
		"failed" => "SERVICES.STATE_FAILED",
		"activating" => "SERVICES.STATE_ACTIVATING",
		"deactivating" => "SERVICES.STATE_DEACTIVATING",
		"reloading" => "SERVICES.STATE_RELOADING",
		_ => "SERVICES.STATE_UNKNOWN",
	}
}

fn service_state_color(status: &ServiceStatus) -> &'static str {
	if !status.installed {
		return "#8b8b93";
	}
	match status.state.as_str() {
		"active" => "#7ee787",
		"failed" => "#ff7b72",
		"activating" | "deactivating" | "reloading" => "#e3b341",
		_ => "#b8b8c0",
	}
}

/// The unit and, when it has one, the address its web interface is reachable at.
fn service_detail(status: &ServiceStatus) -> String {
	if status.port == 0 {
		status.unit.clone()
	} else {
		format!("{}  ·  http://{}:{}", status.unit, status.address, status.port)
	}
}

impl SubtabServices {
	fn new<T>(parent_id: WidgetID, frontend: &mut Frontend<T>, tasks: &Tasks<Task>) -> anyhow::Result<Self> {
		let state = wgui::parser::parse_from_assets(
			&doc_params_tab_services(&frontend.globals),
			&mut frontend.layout,
			parent_id,
		)?;
		let id_list_parent = state.get_widget_id("list_parent")?;
		let btn_refresh = state.fetch_component_as::<ComponentButton>("btn_refresh")?;
		tasks.handle_button(&btn_refresh, Task::ServicesRefresh);

		Ok(Self {
			state,
			id_list_parent,
			cells: Vec::new(),
			statuses: Vec::new(),
		})
	}

	fn refresh<T>(&mut self, frontend: &mut Frontend<T>, data: &mut T, tasks: &Tasks<Task>) -> anyhow::Result<()> {
		let statuses = frontend.interface.services_list(data);
		if statuses == self.statuses {
			return Ok(());
		}
		self.statuses = statuses;

		frontend.layout.remove_children(self.id_list_parent);
		self.cells.clear();

		let statuses = self.statuses.clone();
		for status in &statuses {
			self.mount_cell(&mut frontend.layout, status, tasks)?;
		}
		Ok(())
	}

	fn mount_cell(&mut self, layout: &mut Layout, status: &ServiceStatus, tasks: &Tasks<Task>) -> anyhow::Result<()> {
		let id = status.id.to_uppercase();
		let mut par = TemplateParams::new();
		par.insert_str("name_key", format!("SERVICES.{id}"));
		par.insert_str("desc_key", format!("SERVICES.{id}_DESC"));
		let state_key = if status.installed {
			service_state_key(&status.state)
		} else {
			"SERVICES.STATE_NOT_INSTALLED"
		};
		par.insert("state_key", state_key);
		par.insert("state_color", service_state_color(status));
		par.insert_str("detail", service_detail(status));
		par.insert("error", status.error.as_deref().unwrap_or(""));
		par.insert("show_error", if status.error.is_some() { "flex" } else { "none" });
		par.insert("autostart", if status.enabled { "1" } else { "0" });

		let globals = layout.state.globals.clone();
		let cell = self.state.realize_template(
			&doc_params_tab_services(&globals),
			"Cell",
			layout,
			self.id_list_parent,
			par,
		)?;

		let btn_start = cell.fetch_component_as::<ComponentButton>("btn_start")?;
		let btn_stop = cell.fetch_component_as::<ComponentButton>("btn_stop")?;
		let autostart = cell.fetch_component_as::<ComponentCheckbox>("autostart")?;

		{
			let mut common = layout.common();
			btn_start.set_enabled(&mut common, status.installed && !status.active);
			btn_stop.set_enabled(&mut common, status.installed && status.active);
			autostart.set_checked(&mut common, status.enabled);
		}

		tasks.handle_button(&btn_start, Task::ServiceStart(status.id.to_owned()));
		tasks.handle_button(&btn_stop, Task::ServiceStop(status.id.to_owned()));

		let service_id = status.id.to_owned();
		autostart.on_toggle({
			let tasks = tasks.clone();
			Box::new(move |_common, event| {
				tasks.push(Task::ServiceSetAutostart(service_id.clone(), event.checked));
				Ok(())
			})
		});

		self.cells.push(cell);
		Ok(())
	}
}

impl SubtabProcessList {
	fn new<T>(parent_id: WidgetID, frontend: &mut Frontend<T>) -> anyhow::Result<Self> {
		let state = wgui::parser::parse_from_assets(
			&doc_params_tab_process_list(&frontend.globals),
			&mut frontend.layout,
			parent_id,
		)?;
		let id_list_parent = state.get_widget_id("list_parent")?;

		Ok(Self {
			state,
			id_list_parent,
			cells: Vec::new(),
		})
	}

	fn mount_client(
		&mut self,
		layout: &mut Layout,
		client: &dash_interface::MonadoClient,
		tasks: &Tasks<Task>,
	) -> anyhow::Result<()> {
		let mut par = TemplateParams::new();
		par.insert("checked", if client.is_primary { "1" } else { "0" });
		par.insert_rc("name", format!("{} (Client ID: {})", client.name, client.id).into());
		par.insert("flag_active", yesno(client.is_active));
		par.insert("flag_focused", yesno(client.is_focused));
		par.insert("flag_io_active", yesno(client.is_io_active));
		par.insert("flag_overlay", yesno(client.is_overlay));
		par.insert("flag_primary", yesno(client.is_primary));
		par.insert("flag_visible", yesno(client.is_visible));

		let globals = layout.state.globals.clone();

		let state_cell = self.state.realize_template(
			&doc_params_tab_process_list(&globals),
			"Cell",
			layout,
			self.id_list_parent,
			par,
		)?;

		let checkbox = state_cell.fetch_component_as::<ComponentCheckbox>("checkbox")?;
		checkbox.on_toggle({
			let tasks = tasks.clone();
			let client_id = client.id;
			Box::new(move |_common, e| {
				if e.checked {
					tasks.push(Task::ProcessListFocusClient(client_id));
				}
				Ok(())
			})
		});

		let btn_terminate = state_cell.fetch_component_as::<ComponentButton>("btn_terminate")?;
		tasks.handle_button(&btn_terminate, Task::ProcessListTerminate(client.id, false));
		let btn_kill = state_cell.fetch_component_as::<ComponentButton>("btn_kill")?;
		tasks.handle_button(&btn_kill, Task::ProcessListTerminate(client.id, true));

		self.cells.push(state_cell);

		Ok(())
	}

	fn focus_client<T>(
		&mut self,
		frontend: &mut Frontend<T>,
		data: &mut T,
		client_id: i64,
		tasks: &Tasks<Task>,
	) -> anyhow::Result<()> {
		frontend.interface.monado_client_focus(data, client_id)?;
		tasks.push(Task::ProcessListRefresh);
		Ok(())
	}

	fn terminate_client<T>(
		&mut self,
		frontend: &mut Frontend<T>,
		data: &mut T,
		client_id: i64,
		kill: bool,
		tasks: &Tasks<Task>,
	) -> anyhow::Result<()> {
		let result = frontend.interface.monado_client_terminate(data, client_id, kill);
		match result {
			Ok(()) => tasks.push(Task::ProcessListRefresh),
			Err(e) => {
				frontend
					.tasks
					.push(FrontendTask::PushToast(Translation::from_raw_text_string(format!(
						"Failed to terminate client {client_id}: {e}"
					))));
			}
		}
		Ok(())
	}

	fn refresh<T>(&mut self, frontend: &mut Frontend<T>, data: &mut T, tasks: &Tasks<Task>) -> anyhow::Result<()> {
		log::debug!("refreshing monado client list");

		let clients = frontend.interface.monado_client_list(data, true)?;

		frontend.layout.remove_children(self.id_list_parent);
		self.cells.clear();

		for client in clients {
			self.mount_client(&mut frontend.layout, &client, tasks)?;
		}

		Ok(())
	}
}

impl<T> TabMonado<T> {
	pub fn new(frontend: &mut Frontend<T>, parent_id: WidgetID) -> anyhow::Result<Self> {
		let globals = frontend.layout.state.globals.clone();
		let state = wgui::parser::parse_from_assets(&doc_params_monado(&globals), &mut frontend.layout, parent_id)?;
		let id_content = state.get_widget_id("content")?;
		let tabs = state.fetch_component_as::<ComponentTabs>("tabs")?;

		let tasks = Tasks::<Task>::new();

		tabs.on_select({
			let tasks = tasks.clone();
			Rc::new(move |_common, evt| {
				if let Some(tab) = TabNameEnum::from_string(&evt.name) {
					tasks.push(Task::SetTab(tab));
				}
				Ok(())
			})
		});

		tasks.push(Task::SetTab(TabNameEnum::ProcessList));

		Ok(Self {
			state,
			marker: PhantomData,
			tasks,
			id_content,
			ticks: 0,
			subtab: Subtab::Empty,
		})
	}

	fn set_brightness(&mut self, frontend: &mut Frontend<T>, data: &mut T, brightness: f32) {
		frontend.interface.monado_brightness_set(data, brightness);
	}

	fn set_display_refresh_rate(&mut self, frontend: &mut Frontend<T>, data: &mut T, rate: f32) {
		frontend.interface.display_refresh_rate_set(data, rate);
		frontend
			.interface
			.config_changed(data, ConfigChangeKind::DisplayRefreshRate);
		if let Subtab::GeneralSettings(tab) = &mut self.subtab {
			let _ = tab.update_refresh_rate(frontend, data);
		}
	}

	fn set_ipd(&mut self, frontend: &mut Frontend<T>, data: &mut T, mm: f32) {
		if let Err(e) = frontend.interface.ipd_set(data, mm) {
			frontend
				.tasks
				.push(FrontendTask::PushToast(Translation::from_raw_text_string(format!(
					"IPD: {e}"
				))));
		}
	}

	fn service_command(&mut self, frontend: &mut Frontend<T>, data: &mut T, command: ServiceCommand) {
		if let Err(e) = frontend.interface.service_command(data, command) {
			frontend
				.tasks
				.push(FrontendTask::PushToast(Translation::from_raw_text_string(format!(
					"Service: {e}"
				))));
		}
		self.tasks.push(Task::ServicesRefresh);
	}
}
