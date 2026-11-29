//! The PICO 4 controllers' pairing, through the running driver's pairing socket.
//!
//! The stock PICO OS pairs controllers with the station service (`StationService::EnterPairing`,
//! `StopPairing` and `UnbondController`); this userspace's Monado driver exposes the same
//! commands on a Unix socket, `$XDG_RUNTIME_DIR/pico4-station` (`pico4_station.h`):
//!
//! - `pair left|right [SECONDS]` answers `pairing HAND`, then `paired HAND SERIAL` or
//!   `timeout HAND`; the station listens while the connection stays open.
//! - `unpair left|right` answers `unpaired HAND`.
//! - `status` answers `left connected SERIAL` / `left disconnected` and the same for right.
//!
//! A worker owns the socket, so the render thread never waits for the station, and keeps the
//! answer in [`SHARED`] for the dashboard.

use std::{
	io::{self, Read, Write},
	os::{fd::FromRawFd, unix::net::UnixStream},
	path::{Path, PathBuf},
	sync::{
		LazyLock, Mutex, OnceLock,
		mpsc::{self, Receiver, Sender},
	},
	time::{Duration, Instant},
};

use wlx_common::dash_interface::{ControllerPairingAction, ControllerPairingState, ControllerSide};

/// The runtime's pairing socket, in the session's runtime directory.
const SOCKET_NAME: &str = "pico4-station";
/// How long one hand of an automatic scan listens for its controller.
const SCAN_WINDOW_S: u32 = 20;
/// A manually chosen Pair listens as long as `pico4-station pair` does by default.
const PAIR_WINDOW_S: u32 = 60;
/// How often the binding state is refreshed while nothing is pairing.
const STATUS_INTERVAL: Duration = Duration::from_secs(2);
/// How long the socket gets to answer a status request.
const STATUS_TIMEOUT: Duration = Duration::from_millis(800);
/// How long the socket gets to answer an unpair.
const UNPAIR_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Default)]
struct Shared {
	available: bool,
	left: Option<String>,
	right: Option<String>,
	pairing: Option<ControllerSide>,
	scanning: bool,
	message: String,
}

impl Shared {
	fn connected(&self, side: ControllerSide) -> bool {
		self.serial(side).is_some()
	}

	fn serial(&self, side: ControllerSide) -> Option<&String> {
		match side {
			ControllerSide::Left => self.left.as_ref(),
			ControllerSide::Right => self.right.as_ref(),
		}
	}

	fn set_connected(&mut self, side: ControllerSide, serial: Option<String>) {
		match side {
			ControllerSide::Left => self.left = serial,
			ControllerSide::Right => self.right = serial,
		}
	}

	fn snapshot(&self) -> ControllerPairingState {
		ControllerPairingState {
			available: self.available,
			left_connected: self.left.is_some(),
			right_connected: self.right.is_some(),
			left_serial: self.left.clone(),
			right_serial: self.right.clone(),
			pairing: self.pairing,
			scanning: self.scanning,
			message: self.message.clone(),
		}
	}
}

static SHARED: LazyLock<Mutex<Shared>> = LazyLock::new(|| Mutex::new(Shared::default()));
static COMMANDS: OnceLock<Sender<Command>> = OnceLock::new();

enum Command {
	Pair(ControllerSide),
	Scan,
	Unpair(ControllerSide),
	Stop,
}

struct Session {
	stream: UnixStream,
	side: ControllerSide,
	deadline: Instant,
}

struct AutoScan {
	last: Option<ControllerSide>,
}

fn shared() -> std::sync::MutexGuard<'static, Shared> {
	SHARED.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn socket_paths() -> Vec<PathBuf> {
	if let Ok(path) = std::env::var("PICO4_STATION_SOCKET")
		&& !path.is_empty()
	{
		return vec![PathBuf::from(path)];
	}
	let mut paths = Vec::with_capacity(2);
	if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR")
		&& dir.starts_with('/')
	{
		paths.push(Path::new(&dir).join(SOCKET_NAME));
	} else {
		// SAFETY: getuid has no preconditions.
		let uid = unsafe { libc::getuid() };
		paths.push(PathBuf::from(format!("/run/user/{uid}/{SOCKET_NAME}")));
	}
	// The system Monado service runs as root with its own runtime directory; Frame
	// Shell connects to that socket when there is no session-owned one (or it is
	// stale from an earlier runtime).
	let system = PathBuf::from(format!("/run/pico4-monado/{SOCKET_NAME}"));
	if !paths.contains(&system) {
		paths.push(system);
	}
	paths
}

/// Whether this is the PICO 4, whose runtime has the controller pairing socket.
pub fn is_pico4() -> bool {
	Path::new("/sys/devices/platform/station-power").exists()
}

/// The controllers' binding state, and the pairing in progress.
pub fn snapshot() -> ControllerPairingState {
	ensure_worker();
	shared().snapshot()
}

pub fn command(action: ControllerPairingAction) {
	ensure_worker();
	let command = match action {
		ControllerPairingAction::StartScan => Command::Scan,
		ControllerPairingAction::Pair(side) => Command::Pair(side),
		ControllerPairingAction::Unpair(side) => Command::Unpair(side),
		ControllerPairingAction::Stop => Command::Stop,
	};
	send(command);
}

fn send(command: Command) {
	if let Some(sender) = COMMANDS.get() {
		let _ = sender.send(command);
	}
}

fn ensure_worker() {
	COMMANDS.get_or_init(|| {
		let (sender, receiver) = mpsc::channel();
		let result = std::thread::Builder::new()
			.name("controller-pairing".into())
			.spawn(move || worker(receiver));
		if let Err(error) = result {
			log::error!("Could not start the controller pairing worker: {error}");
		}
		sender
	});
}

/// A `SOCK_SEQPACKET` Unix socket; `UnixStream` is `SOCK_STREAM` only.
fn connect() -> io::Result<UnixStream> {
	let mut last = None;
	for path in socket_paths() {
		match connect_path(&path) {
			Ok(stream) => return Ok(stream),
			Err(error) => last = Some(error),
		}
	}
	Err(last.unwrap_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no pairing socket")))
}

fn connect_path(path: &Path) -> io::Result<UnixStream> {
	// SAFETY: the socket is ours and is closed on every error path.
	unsafe {
		let fd = libc::socket(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0);
		if fd < 0 {
			return Err(io::Error::last_os_error());
		}
		let mut addr: libc::sockaddr_un = std::mem::zeroed();
		addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
		let bytes = std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str());
		if bytes.len() >= addr.sun_path.len() {
			libc::close(fd);
			return Err(io::Error::new(io::ErrorKind::InvalidInput, "socket path too long"));
		}
		for (dst, src) in addr.sun_path.iter_mut().zip(bytes) {
			*dst = *src as libc::c_char;
		}
		let len = std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t;
		if libc::connect(fd, &addr as *const _ as *const libc::sockaddr, len) < 0 {
			let error = io::Error::last_os_error();
			libc::close(fd);
			return Err(error);
		}
		Ok(UnixStream::from_raw_fd(fd))
	}
}

fn worker(receiver: Receiver<Command>) {
	let mut session: Option<Session> = None;
	let mut scan: Option<AutoScan> = None;
	let mut next_status = Instant::now();

	loop {
		match receiver.recv_timeout(Duration::from_millis(100)) {
			Ok(Command::Pair(side)) => {
				session = None;
				scan = None;
				start_pairing(&mut session, side, PAIR_WINDOW_S, false);
			}
			Ok(Command::Scan) => {
				session = None;
				refresh_status(&mut shared());
				scan = Some(AutoScan { last: None });
				next_scan_hand(&mut session, &mut scan);
			}
			Ok(Command::Unpair(side)) => {
				session = None;
				scan = None;
				unpair(side);
				next_status = Instant::now() + STATUS_INTERVAL;
			}
			Ok(Command::Stop) => {
				session = None;
				scan = None;
				let mut state = shared();
				state.pairing = None;
				state.scanning = false;
				state.message = "Pairing stopped.".into();
			}
			Err(mpsc::RecvTimeoutError::Disconnected) => break,
			Err(mpsc::RecvTimeoutError::Timeout) => {}
		}

		if let Some(current) = session.take() {
			match poll_session(current) {
				SessionPoll::Pending(current) => session = Some(current),
				SessionPoll::Finished {
					side,
					serial,
					timeout,
					error,
				} => {
					finish_pairing(side, serial, timeout, error);
					if scan.is_some() {
						next_scan_hand(&mut session, &mut scan);
					}
				}
				SessionPoll::Cancelled => {
					let mut state = shared();
					state.pairing = None;
					state.scanning = false;
					state.message = "The controller pairing connection closed.".into();
					scan = None;
				}
			}
		}

		if session.is_none() && scan.is_none() && Instant::now() >= next_status {
			refresh_status(&mut shared());
			next_status = Instant::now() + STATUS_INTERVAL;
		}
	}
}

/// Start listening for one hand; the station pairs any controller in pairing mode by itself.
fn start_pairing(session: &mut Option<Session>, side: ControllerSide, seconds: u32, scanning: bool) {
	let mut state = shared();
	state.available = true;
	state.pairing = Some(side);
	state.scanning = scanning;
	state.message = scanning_message(side, seconds);
	log::info!(
		"Controller pairing: listening for the {} controller for {seconds} s",
		side.name()
	);
	drop(state);

	let result = (|| -> io::Result<UnixStream> {
		let mut stream = connect()?;
		stream.set_read_timeout(Some(Duration::from_millis(100)))?;
		stream.write_all(format!("pair {} {seconds}", side.name()).as_bytes())?;
		Ok(stream)
	})();

	match result {
		Ok(stream) => {
			*session = Some(Session {
				stream,
				side,
				deadline: Instant::now() + Duration::from_secs(seconds.into()),
			});
		}
		Err(error) => {
			log::warn!("Controller pairing: {error}");
			let mut state = shared();
			state.available = false;
			state.pairing = None;
			state.scanning = false;
			state.message = "The controller pairing service is not available.".into();
		}
	}
}

fn scanning_message(side: ControllerSide, seconds: u32) -> String {
	format!(
		"Listening for the {} controller for {seconds} s. Hold Trigger and Home on it for 6 seconds to put it in pairing mode.",
		side.name()
	)
}

enum SessionPoll {
	Pending(Session),
	Finished {
		side: ControllerSide,
		serial: Option<String>,
		timeout: bool,
		error: Option<String>,
	},
	Cancelled,
}

fn poll_session(mut session: Session) -> SessionPoll {
	let mut buf = [0u8; 256];
	match session.stream.read(&mut buf) {
		Ok(0) => SessionPoll::Cancelled,
		Ok(size) => {
			let text = String::from_utf8_lossy(&buf[..size]);
			for line in text.lines() {
				let mut words = line.split_whitespace();
				match words.next() {
					Some("pairing") => {}
					Some("paired") => {
						let side = words.next().and_then(parse_side).unwrap_or(session.side);
						let serial = words.next().map(str::to_owned);
						return SessionPoll::Finished {
							side,
							serial,
							timeout: false,
							error: None,
						};
					}
					Some("timeout") => {
						return SessionPoll::Finished {
							side: session.side,
							serial: None,
							timeout: true,
							error: None,
						};
					}
					Some("refused" | "noreply" | "cancelled") => {
						return SessionPoll::Finished {
							side: session.side,
							serial: None,
							timeout: false,
							error: Some(line.to_owned()),
						};
					}
					Some("error") => {
						return SessionPoll::Finished {
							side: session.side,
							serial: None,
							timeout: false,
							error: Some("the station rejected the request".into()),
						};
					}
					_ => {}
				}
			}
			SessionPoll::Pending(session)
		}
		Err(error)
			if error.kind() == io::ErrorKind::WouldBlock || error.kind() == io::ErrorKind::TimedOut =>
		{
			if Instant::now() >= session.deadline {
				SessionPoll::Finished {
					side: session.side,
					serial: None,
					timeout: true,
					error: None,
				}
			} else {
				SessionPoll::Pending(session)
			}
		}
		Err(_) => SessionPoll::Finished {
			side: session.side,
			serial: None,
			timeout: false,
			error: Some("the pairing connection closed".into()),
		},
	}
}

fn finish_pairing(side: ControllerSide, serial: Option<String>, timeout: bool, error: Option<String>) {
	let mut state = shared();
	state.pairing = None;
	if let Some(serial) = serial {
		state.set_connected(side, Some(serial.clone()));
		state.message = format!("{} controller connected ({}).", side.title(), serial);
	} else if timeout {
		state.message = format!("No {} controller found. Put it in pairing mode and try again.", side.name());
	} else {
		state.message = format!(
			"The {} controller could not be paired{}.",
			side.name(),
			error.map_or_else(String::new, |error| format!(" ({error})"))
		);
	}
	log::info!("Controller pairing: {}", state.message);
}

/// Start the next hand of an automatic scan, or stop once both are connected.
fn next_scan_hand(session: &mut Option<Session>, scan: &mut Option<AutoScan>) {
	let Some(state) = scan.as_mut() else {
		return;
	};
	let mut shared = shared();
	if shared.left.is_some() && shared.right.is_some() {
		shared.pairing = None;
		shared.scanning = false;
		shared.message = "Both controllers are connected.".into();
		log::info!("Controller pairing: both controllers are connected");
		*scan = None;
		return;
	}
	let side = match (shared.left.is_some(), shared.right.is_some()) {
		(false, false) => match state.last {
			Some(ControllerSide::Left) => ControllerSide::Right,
			_ => ControllerSide::Left,
		},
		(false, true) => ControllerSide::Left,
		(true, false) => ControllerSide::Right,
		(true, true) => unreachable!(),
	};
	state.last = Some(side);
	drop(shared);
	start_pairing(session, side, SCAN_WINDOW_S, true);
	if session.is_none() {
		// The socket is not there; the message already says so, and polling status
		// again is more useful than pretending to scan.
		*scan = None;
	}
}

fn unpair(side: ControllerSide) {
	let mut state = shared();
	state.message = format!("Unpairing the {} controller…", side.name());
	log::info!("Controller pairing: unpairing the {} controller", side.name());
	drop(state);

	let result = (|| -> io::Result<String> {
		let mut stream = connect()?;
		stream.set_read_timeout(Some(UNPAIR_TIMEOUT))?;
		stream.write_all(format!("unpair {}", side.name()).as_bytes())?;
		let mut buf = [0u8; 128];
		let size = stream.read(&mut buf)?;
		Ok(String::from_utf8_lossy(&buf[..size]).trim().to_owned())
	})();

	let mut state = shared();
	state.available = true;
	match result {
		Ok(answer) if answer.starts_with("unpaired") => {
			state.set_connected(side, None);
			state.message = format!("{} controller unpaired.", side.title());
		}
		Ok(answer) => {
			state.message = format!("Could not unpair the {} controller: {answer}.", side.name());
		}
		Err(error) => {
			log::warn!("Controller unpairing: {error}");
			state.available = false;
			state.message = "The controller pairing service is not available.".into();
		}
	}
	log::info!("Controller pairing: {}", state.message);
}

fn refresh_status(state: &mut Shared) {
	match query_status() {
		Ok((left, right)) => {
			state.available = true;
			state.left = left;
			state.right = right;
		}
		Err(error) => {
			log::debug!("Controller pairing status: {error}");
			state.available = false;
		}
	}
}

fn query_status() -> io::Result<(Option<String>, Option<String>)> {
	let mut stream = connect()?;
	stream.set_read_timeout(Some(STATUS_TIMEOUT))?;
	stream.write_all(b"status")?;
	let mut buf = [0u8; 512];
	let size = stream.read(&mut buf)?;
	let text = String::from_utf8_lossy(&buf[..size]);
	parse_status(&text).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "malformed status"))
}

fn parse_status(text: &str) -> Option<(Option<String>, Option<String>)> {
	let mut left = None;
	let mut right = None;
	let mut seen_left = false;
	let mut seen_right = false;
	for line in text.lines() {
		if let Some(rest) = line.strip_prefix("left ") {
			seen_left = true;
			left = parse_connection(rest);
		} else if let Some(rest) = line.strip_prefix("right ") {
			seen_right = true;
			right = parse_connection(rest);
		}
	}
	(seen_left && seen_right).then_some((left, right))
}

fn parse_connection(rest: &str) -> Option<String> {
	let serial = rest.strip_prefix("connected")?.trim();
	(!serial.is_empty()).then(|| serial.to_owned())
}

fn parse_side(text: &str) -> Option<ControllerSide> {
	match text {
		"left" => Some(ControllerSide::Left),
		"right" => Some(ControllerSide::Right),
		_ => None,
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn parses_the_driver_status() {
		let (left, right) = parse_status("left connected PA123\nright disconnected").unwrap();
		assert_eq!(left.as_deref(), Some("PA123"));
		assert_eq!(right, None);
	}

	#[test]
	fn rejects_a_partial_status() {
		assert!(parse_status("left connected PA123").is_none());
		assert!(parse_status("something else").is_none());
	}

	#[test]
	fn parses_sides() {
		assert_eq!(parse_side("left"), Some(ControllerSide::Left));
		assert_eq!(parse_side("right"), Some(ControllerSide::Right));
		assert_eq!(parse_side("middle"), None);
	}
}
