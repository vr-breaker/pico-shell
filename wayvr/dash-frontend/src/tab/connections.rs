use std::marker::PhantomData;

use wgui::{
	assets::AssetPathRef,
	components::{ComponentTrait, button::ComponentButton},
	globals::WguiGlobals,
	i18n::Translation,
	layout::{Layout, LayoutTask, WidgetID},
	parser::{Fetchable, ParseDocumentParams, ParserState, TemplateParams},
	task::Tasks,
	widget::label::WidgetLabel,
};
use wlx_common::connections::{BluetoothDevice, ConnectionsCommand, ConnectionsState, WifiNetwork};

use crate::{
	frontend::Frontend,
	tab::{Tab, TabType},
};

const PASSWORD_CHARS: &str =
	"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789!@#$%^&*()-_=+[]{};:'\",.<>/?\\|`~ ";

#[derive(Clone)]
enum Task {
	Refresh,
	ToggleWifi,
	WifiScan,
	WifiSelect {
		ssid: String,
		connected: bool,
		open: bool,
		saved: bool,
	},
	WifiForget(String),
	Key(char),
	Backspace,
	ClearPassword,
	CancelPassword,
	SubmitPassword,
	ToggleBluetooth,
	BluetoothScan,
	BluetoothPair(String),
	BluetoothConnect(String),
	BluetoothDisconnect(String),
	BluetoothForget(String),
}

pub struct TabConnections<T> {
	state: ParserState,
	tasks: Tasks<Task>,
	id_wifi_list: WidgetID,
	id_bt_list: WidgetID,
	id_password_panel: WidgetID,
	networks: Vec<WifiNetwork>,
	devices: Vec<BluetoothDevice>,
	last: Option<ConnectionsState>,
	password_ssid: Option<String>,
	password: String,
	last_refresh_ms: u32,
	last_wifi_scan_ms: u32,
	last_bt_scan_ms: u32,
	marker: PhantomData<T>,
}

fn doc_params(globals: &WguiGlobals) -> ParseDocumentParams<'_> {
	ParseDocumentParams {
		globals: globals.clone(),
		path: AssetPathRef::BuiltIn("gui/tab/connections.xml"),
		extra: Default::default(),
	}
}

impl<T> TabConnections<T> {
	pub fn new(frontend: &mut Frontend<T>, parent_id: WidgetID) -> anyhow::Result<Self> {
		let mut state = wgui::parser::parse_from_assets(
			&doc_params(&frontend.globals),
			&mut frontend.layout,
			parent_id,
		)?;

		let id_wifi_list = state.get_widget_id("wifi_list")?;
		let id_bt_list = state.get_widget_id("bt_list")?;
		let id_password_panel = state.get_widget_id("password_panel")?;
		let id_keys = state.get_widget_id("keys")?;

		let tasks = Tasks::<Task>::new();
		tasks.push(Task::WifiScan);

		frontend
			.layout
			.tasks
			.push(LayoutTask::SetWidgetVisible(id_password_panel, false));

		for (id, task) in [
			("wifi_toggle", Task::ToggleWifi),
			("wifi_scan", Task::WifiScan),
			("bt_toggle", Task::ToggleBluetooth),
			("bt_scan", Task::BluetoothScan),
			("pw_backspace", Task::Backspace),
			("pw_clear", Task::ClearPassword),
			("pw_cancel", Task::CancelPassword),
			("pw_connect", Task::SubmitPassword),
		] {
			tasks.handle_button(&state.fetch_component_as::<ComponentButton>(id)?, task);
		}

		let doc = doc_params(&frontend.globals);
		for c in PASSWORD_CHARS.chars() {
			let mut par = TemplateParams::new();
			par.insert_str("key", if c == ' ' { "space".to_owned() } else { c.to_string() });
			let key = state.realize_template(
				&doc,
				"Key",
				&mut frontend.layout,
				id_keys,
				par,
			)?;
			let button = key.fetch_component_as::<ComponentButton>("key")?;
			tasks.handle_button(&button, Task::Key(c));
		}

		Ok(Self {
			state,
			tasks,
			id_wifi_list,
			id_bt_list,
			id_password_panel,
			networks: Vec::new(),
			devices: Vec::new(),
			last: None,
			password_ssid: None,
			password: String::new(),
			last_refresh_ms: 0,
			last_wifi_scan_ms: 0,
			last_bt_scan_ms: 0,
			marker: PhantomData,
		})
	}

	fn send(&mut self, frontend: &mut Frontend<T>, data: &mut T, command: ConnectionsCommand) {
		log::info!("Connections: {command:?}");
		if let Err(e) = frontend.interface.connections_command(data, command) {
			log::warn!("Connections: {e}");
		}
		self.last_refresh_ms = 0;
	}

	fn set_label(&self, layout: &mut Layout, id: &str, text: &str) {
		if let Ok(label) = self.state.fetch_widget(&layout.state, id) {
			if let Ok(mut label) = label.widget.cast::<WidgetLabel>() {
				let _ = label.set_text(&mut layout.common(), Translation::from_raw_text(text));
			}
		}
	}

	fn set_button_text(&self, layout: &mut Layout, id: &str, text: &str) {
		if let Ok(button) = self.state.fetch_component_as::<ComponentButton>(id) {
			button.set_text(&mut layout.common(), Translation::from_raw_text(text));
		}
	}

	fn tr(layout: &mut Layout, key: &str) -> String {
		layout.common().i18n().translate(key).to_string()
	}

	fn tr_replace(layout: &mut Layout, key: &str, from: &str, to: &str) -> String {
		layout.common().i18n().translate_and_replace(key, (from, to))
	}

	fn update_password_label(&self, layout: &mut Layout) -> anyhow::Result<()> {
		let label = self.state.fetch_widget(&layout.state, "password_value")?;
		let masked = "•".repeat(self.password.chars().count());
		label
			.widget
			.cast::<WidgetLabel>()?
			.set_text(&mut layout.common(), Translation::from_raw_text(&masked));
		Ok(())
	}

	fn open_password_panel(&mut self, layout: &mut Layout, ssid: &str) -> anyhow::Result<()> {
		self.password_ssid = Some(ssid.to_owned());
		self.password.clear();
		layout
			.tasks
			.push(LayoutTask::SetWidgetVisible(self.id_password_panel, true));
		layout
			.tasks
			.push(LayoutTask::SetWidgetVisible(self.id_wifi_list, false));
		let title = Self::tr_replace(layout, "CONNECTIONS_TAB.PASSWORD_TITLE", "{SSID}", ssid);
		self.set_label(layout, "password_title", &title);
		self.update_password_label(layout)
	}

	fn close_password_panel(&mut self, layout: &mut Layout) {
		self.password_ssid = None;
		self.password.clear();
		layout
			.tasks
			.push(LayoutTask::SetWidgetVisible(self.id_password_panel, false));
		layout
			.tasks
			.push(LayoutTask::SetWidgetVisible(self.id_wifi_list, true));
	}

	fn apply_state(&mut self, frontend: &mut Frontend<T>, state: &ConnectionsState) -> anyhow::Result<()> {
		let layout = &mut frontend.layout;

		let wifi_status = if !state.wifi.available {
			Self::tr(layout, "CONNECTIONS_TAB.NO_WIFI")
		} else if !state.wifi.enabled {
			Self::tr(layout, "CONNECTIONS_TAB.WIFI_OFF")
		} else if let Some(ssid) = &state.wifi.connected_ssid {
			Self::tr_replace(layout, "CONNECTIONS_TAB.CONNECTED_TO", "{SSID}", ssid)
		} else {
			Self::tr(layout, "CONNECTIONS_TAB.WIFI_ON_NOT_CONNECTED")
		};
		self.set_label(layout, "wifi_status", &wifi_status);
		self.set_label(layout, "wifi_error", state.wifi.error.as_deref().unwrap_or(""));
		let wifi_toggle = if state.wifi.enabled {
			Self::tr(layout, "CONNECTIONS_TAB.TURN_WIFI_OFF")
		} else {
			Self::tr(layout, "CONNECTIONS_TAB.TURN_WIFI_ON")
		};
		self.set_button_text(layout, "wifi_toggle", &wifi_toggle);

		let bt_status = if !state.bluetooth.available {
			Self::tr(layout, "CONNECTIONS_TAB.NO_BLUETOOTH")
		} else if !state.bluetooth.powered {
			Self::tr(layout, "CONNECTIONS_TAB.BLUETOOTH_OFF")
		} else if state.bluetooth.scanning {
			Self::tr(layout, "CONNECTIONS_TAB.SCANNING")
		} else {
			let mut text = Self::tr_replace(layout, "CONNECTIONS_TAB.DEVICE_COUNT", "{NAME}", &state.bluetooth.name);
			text = text.replace("{COUNT}", &state.bluetooth.devices.len().to_string());
			text
		};
		self.set_label(layout, "bt_status", &bt_status);
		self.set_label(layout, "bt_error", state.bluetooth.error.as_deref().unwrap_or(""));
		let bt_toggle = if state.bluetooth.powered {
			Self::tr(layout, "CONNECTIONS_TAB.TURN_BLUETOOTH_OFF")
		} else {
			Self::tr(layout, "CONNECTIONS_TAB.TURN_BLUETOOTH_ON")
		};
		self.set_button_text(layout, "bt_toggle", &bt_toggle);

		self.networks = state.wifi.networks.clone();
		self.devices = state.bluetooth.devices.clone();

		layout.remove_children(self.id_wifi_list);
		let doc = doc_params(&frontend.globals);
		for network in &self.networks {
			let mut par = TemplateParams::new();
			par.insert_rc("ssid", network.ssid.clone().into());
			par.insert_rc("signal", format!("{}%", network.signal).into());
			par.insert_rc(
				"security",
				if network.is_open() {
					Self::tr(layout, "CONNECTIONS_TAB.OPEN").into()
				} else {
					network.security.clone().into()
				},
			);
			par.insert_rc(
				"state",
				if network.connected {
					Self::tr(layout, "CONNECTIONS_TAB.CONNECTED").into()
				} else if network.saved {
					Self::tr(layout, "CONNECTIONS_TAB.SAVED").into()
				} else {
					"".into()
				},
			);

			let cell = self.state.realize_template(
				&doc,
				"NetworkCell",
				layout,
				self.id_wifi_list,
				par,
			)?;

			let action = cell.fetch_component_as::<ComponentButton>("btn_action")?;
			action.set_text(
				&mut layout.common(),
				Translation::from_translation_key(if network.connected {
					"CONNECTIONS_TAB.DISCONNECT"
				} else {
					"CONNECTIONS_TAB.CONNECT"
				}),
			);
			self.tasks.handle_button(
				&action,
				Task::WifiSelect {
					ssid: network.ssid.clone(),
					connected: network.connected,
					open: network.is_open(),
					saved: network.saved,
				},
			);

			let forget = cell.fetch_component_as::<ComponentButton>("btn_forget")?;
			self.tasks
				.handle_button(&forget, Task::WifiForget(network.ssid.clone()));
			// Never offer to forget the network we are on: deleting its profile
			// disconnects the headset from the only link it has.
			layout.tasks.push(LayoutTask::SetWidgetVisible(
				forget.base().get_id(),
				network.saved && !network.connected,
			));
		}

		layout.remove_children(self.id_bt_list);
		for device in &self.devices {
			let mut par = TemplateParams::new();
			par.insert_rc("name", device.name.clone().into());
			par.insert_rc("address", device.address.clone().into());
			par.insert_rc(
				"state",
				if device.connected {
					Self::tr(layout, "CONNECTIONS_TAB.CONNECTED").into()
				} else if device.paired {
					Self::tr(layout, "CONNECTIONS_TAB.PAIRED").into()
				} else {
					Self::tr(layout, "CONNECTIONS_TAB.FOUND").into()
				},
			);
			let cell = self.state.realize_template(
				&doc,
				"DeviceCell",
				layout,
				self.id_bt_list,
				par,
			)?;

			let pair = cell.fetch_component_as::<ComponentButton>("btn_pair")?;
			self.tasks
				.handle_button(&pair, Task::BluetoothPair(device.address.clone()));
			layout.tasks.push(LayoutTask::SetWidgetVisible(
				pair.base().get_id(),
				!device.paired && !device.connected,
			));

			let action = cell.fetch_component_as::<ComponentButton>("btn_action")?;
			action.set_text(
				&mut layout.common(),
				Translation::from_translation_key(if device.connected {
					"CONNECTIONS_TAB.DISCONNECT"
				} else {
					"CONNECTIONS_TAB.CONNECT"
				}),
			);
			if device.connected {
				self.tasks
					.handle_button(&action, Task::BluetoothDisconnect(device.address.clone()));
			} else {
				self.tasks
					.handle_button(&action, Task::BluetoothConnect(device.address.clone()));
			}
			layout.tasks.push(LayoutTask::SetWidgetVisible(
				action.base().get_id(),
				device.paired || device.connected,
			));

			let forget = cell.fetch_component_as::<ComponentButton>("btn_forget")?;
			self.tasks
				.handle_button(&forget, Task::BluetoothForget(device.address.clone()));
			layout.tasks.push(LayoutTask::SetWidgetVisible(
				forget.base().get_id(),
				device.paired,
			));
		}

		Ok(())
	}
}

impl<T> Tab<T> for TabConnections<T> {
	fn get_type(&self) -> TabType {
		TabType::Connections
	}

	fn update(&mut self, frontend: &mut Frontend<T>, time_ms: u32, data: &mut T) -> anyhow::Result<()> {
		if self.last_refresh_ms == 0 || time_ms.wrapping_sub(self.last_refresh_ms) >= 1000 {
			self.last_refresh_ms = time_ms;
			self.tasks.push(Task::Refresh);
		}

		for task in self.tasks.drain() {
			match task {
				Task::Refresh => {
					let state = frontend.interface.connections_state(data);
					if self.last.as_ref() != Some(&state) {
						self.apply_state(frontend, &state)?;
						self.last = Some(state);
					}
				}
				Task::ToggleWifi => {
					let enabled = self.last.as_ref().is_none_or(|state| !state.wifi.enabled);
					self.send(frontend, data, ConnectionsCommand::WifiSetEnabled(enabled));
				}
				Task::WifiScan => {
					if self.last_wifi_scan_ms == 0
						|| time_ms.wrapping_sub(self.last_wifi_scan_ms) >= 10_000
					{
						self.last_wifi_scan_ms = time_ms;
						self.send(frontend, data, ConnectionsCommand::WifiScan);
					}
				}
				Task::WifiSelect {
					ssid,
					connected,
					open,
					saved,
				} => {
					if connected {
						self.send(frontend, data, ConnectionsCommand::WifiDisconnect);
					} else if !open && !saved {
						self.open_password_panel(&mut frontend.layout, &ssid)?;
					} else {
						self.send(
							frontend,
							data,
							ConnectionsCommand::WifiConnect {
								ssid,
								password: None,
							},
						);
					}
				}
				Task::WifiForget(name) => self.send(frontend, data, ConnectionsCommand::WifiForget(name)),
				Task::Key(key) => {
					if self.password.chars().count() < 63 {
						self.password.push(key);
						self.update_password_label(&mut frontend.layout)?;
					}
				}
				Task::Backspace => {
					self.password.pop();
					self.update_password_label(&mut frontend.layout)?;
				}
				Task::ClearPassword => {
					self.password.clear();
					self.update_password_label(&mut frontend.layout)?;
				}
				Task::CancelPassword => self.close_password_panel(&mut frontend.layout),
				Task::SubmitPassword => {
					if let Some(ssid) = self.password_ssid.take() {
						let password = std::mem::take(&mut self.password);
						self.close_password_panel(&mut frontend.layout);
						self.send(
							frontend,
							data,
							ConnectionsCommand::WifiConnect {
								ssid,
								password: Some(password),
							},
						);
					}
				}
				Task::ToggleBluetooth => {
					let powered = self
						.last
						.as_ref()
						.is_none_or(|state| !state.bluetooth.powered);
					self.send(frontend, data, ConnectionsCommand::BluetoothSetPowered(powered));
				}
				Task::BluetoothScan => {
					if self.last_bt_scan_ms == 0
						|| time_ms.wrapping_sub(self.last_bt_scan_ms) >= 10_000
					{
						self.last_bt_scan_ms = time_ms;
						self.send(frontend, data, ConnectionsCommand::BluetoothScan);
					}
				}
				Task::BluetoothPair(address) => {
					self.send(frontend, data, ConnectionsCommand::BluetoothPair(address));
				}
				Task::BluetoothConnect(address) => {
					self.send(frontend, data, ConnectionsCommand::BluetoothConnect(address));
				}
				Task::BluetoothDisconnect(address) => {
					self.send(frontend, data, ConnectionsCommand::BluetoothDisconnect(address));
				}
				Task::BluetoothForget(address) => {
					self.send(frontend, data, ConnectionsCommand::BluetoothForget(address));
				}
			}
		}

		Ok(())
	}
}
