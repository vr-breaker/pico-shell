//! Screenshots and video recording from the shell
//!
//! The WiVRn client owns the GPU capture path: it copies the composited left
//! eye, scales it on the GPU and feeds the Qualcomm Venus hardware encoder.
//! This module reads the right controller's APP/capture button, forwards
//! settings/commands to the client over the frame-shell command queue, and
//! exposes the client's state to the wrist watch.

use super::*;
use std::{
    collections::VecDeque,
    sync::Mutex,
    time::{Duration, Instant},
};
use wgui::i18n::Translation;

#[derive(Clone, Debug, Default)]
pub struct CaptureState {
    pub recording: bool,
    pub started_ns: u64,
    pub elapsed_ms: u64,
    pub width: u32,
    pub height: u32,
    pub generation: u32,
    pub event: u32,
    pub path: String,
    pub error: String,
}

static STATE: Mutex<CaptureState> = Mutex::new(CaptureState {
    recording: false,
    started_ns: 0,
    elapsed_ms: 0,
    width: 0,
    height: 0,
    generation: 0,
    event: 0,
    path: String::new(),
    error: String::new(),
});

static SETTINGS: Mutex<Option<(u32, u32, u64, bool, u32)>> = Mutex::new(None);

#[derive(Clone)]
struct CaptureEvent {
    event: u32,
    path: String,
    error: String,
    width: u32,
    height: u32,
}

/// Events are queued instead of read from the latest state: a periodic
/// "still recording" update must not hide a screenshot/stop notification.
static EVENTS: Mutex<VecDeque<CaptureEvent>> = Mutex::new(VecDeque::new());

#[derive(Default)]
struct CapturePress {
    started: Option<Instant>,
    toggled: bool,
    /// A hold/tap is only re-armed after the button has been released for
    /// this long. A one-frame release (or contact bounce) must not start a
    /// second recording while the first one is still stopping.
    armed: bool,
    released_at: Option<Instant>,
}

const RELEASE_DEBOUNCE: Duration = Duration::from_millis(300);

static PRESS: Mutex<CapturePress> = Mutex::new(CapturePress {
    started: None,
    toggled: false,
    armed: true,
    released_at: None,
});

/// The client's state, for the watch and for the shell's own tests.
pub fn state() -> CaptureState {
    STATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// Called from the WiVRn client when the recording/screenshot state changes.
pub fn on_state(state: &frame_abi::frame_capture_state) {
    let event = state.event;
    let mut current = STATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if state.generation.wrapping_sub(current.generation) == 0 {
        return;
    }
    current.recording = state.recording;
    current.started_ns = state.started_ns;
    current.elapsed_ms = state.elapsed_ms;
    current.width = state.width;
    current.height = state.height;
    current.generation = state.generation;
    current.event = event;
    current.path = frame_abi::c_string(&state.path);
    current.error = frame_abi::c_string(&state.error);

    if event != 0 {
        log::info!(
            "Capture state: event={} recording={} elapsed={} ms path={}",
            event,
            current.recording,
            current.elapsed_ms,
            current.path
        );
        let mut events = EVENTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if events.len() >= 8 {
            events.pop_front();
        }
        events.push_back(CaptureEvent {
            event,
            path: current.path.clone(),
            error: current.error.clone(),
            width: current.width,
            height: current.height,
        });
    }
}

/// Sends the selected resolution/duration to the client once per change.
fn sync_settings(app: &mut AppState) {
    let (width, height) = app.session.config.capture_resolution.size();
    let max_seconds = app.session.config.capture_max_duration.seconds();
    let audio = app.session.config.capture_audio;
    let fps = app.session.config.capture_fps.value();
    let wanted = (width, height, max_seconds, audio, fps);
    let mut sent = SETTINGS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if sent.as_ref() == Some(&wanted) {
        return;
    }
    send_command(&format!(
        "capture settings {width} {height} {max_seconds} {} {fps}",
        u8::from(audio)
    ));
    *sent = Some(wanted);
}

/// Requests a screenshot. The client captures the next rendered frame.
pub fn screenshot() {
    send_command("capture screenshot");
}

/// Starts or stops a recording.
pub fn toggle_recording() {
    send_command("capture record toggle");
}

fn show_event(app: &mut AppState) {
    let events: Vec<CaptureEvent> = {
        let mut events = EVENTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        events.drain(..).collect()
    };
    for event in events {
        let (title, body) = match event.event {
            1 => (
                "CAPTURE.SCREENSHOT_SAVED",
                if event.path.is_empty() {
                    "CAPTURE.SAVED_TO_PICTURES".to_owned()
                } else {
                    event.path.clone()
                },
            ),
            2 => (
                "CAPTURE.RECORDING_STARTED",
                format!("{}x{}", event.width.max(1), event.height.max(1)),
            ),
            3 => (
                "CAPTURE.RECORDING_STOPPED",
                if event.path.is_empty() {
                    "CAPTURE.SAVED_TO_VIDEOS".to_owned()
                } else {
                    event.path.clone()
                },
            ),
            4 => (
                "CAPTURE.FAILED",
                if event.error.is_empty() {
                    "CAPTURE.ENCODER_UNAVAILABLE".to_owned()
                } else {
                    event.error.clone()
                },
            ),
            _ => continue,
        };

        crate::overlays::toast::Toast::new(
            wlx_common::overlays::ToastTopic::Priority,
            Some(Translation::from_translation_key(title)),
            Translation::from_raw_text(&body),
        )
        .with_timeout(5.0)
        .submit(app);
    }
}

/// One call per XR frame, after input was updated. Reads the right
/// controller's APP/capture button, forwards settings, and shows events.
pub fn update(app: &mut AppState) {
    // Capture settings and the watch state only exist when WayVR is embedded in
    // the WiVRn client with the shell host.
    if !EMBEDDED.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    sync_settings(app);

    let now = Instant::now();
    let pressed = app.input_state.pointers[1].now.capture;
    let hold = Duration::from_secs_f32(app.session.config.long_press_duration.clamp(0.35, 2.0));

    {
        let mut press = PRESS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        if pressed {
            // A new press only counts after a real release. If the button
            // bounced or was tapped again while the previous recording was
            // stopping, ignore it until it has been released for long enough.
            if !press.armed
                && press
                    .released_at
                    .is_some_and(|released| now.duration_since(released) >= RELEASE_DEBOUNCE)
            {
                press.armed = true;
                press.toggled = false;
            }
            if press.armed {
                press.released_at = None;
                let start = *press.started.get_or_insert(now);
                if !press.toggled && now.duration_since(start) >= hold {
                    press.toggled = true;
                    // One toggle per press: no repeat until a full release.
                    press.armed = false;
                    toggle_recording();
                }
            } else {
                // Still down (or pressed again too soon): cancel any release
                // timer so a later frame cannot re-arm while the button is
                // held.
                press.released_at = None;
            }
        } else {
            if let Some(start) = press.started.take() {
                if !press.toggled && now.duration_since(start) < hold {
                    screenshot();
                }
                press.armed = false;
            }
            if press.released_at.is_none() {
                press.released_at = Some(now);
            } else if press
                .released_at
                .is_some_and(|released| now.duration_since(released) >= RELEASE_DEBOUNCE)
            {
                press.armed = true;
                press.toggled = false;
            }
        }
    }

    show_event(app);
}
