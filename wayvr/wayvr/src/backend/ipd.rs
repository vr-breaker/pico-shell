//! The PICO 4's motorized lens separation (IPD).
//!
//! `/usr/bin/pico4-lens` moves the GD32 MCU's lens motor and waits until it
//! stops. A slider sends many values while it is dragged, so one worker thread
//! coalesces them to the newest target and moves once the drag pauses.

use std::{
    path::Path,
    sync::{mpsc, Mutex, OnceLock},
    time::Duration,
};

/// The tool's range: `pico4-lens` refuses a target outside it.
pub use wlx_common::dash_interface::{IPD_MAX_MM as MAX_MM, IPD_MIN_MM as MIN_MM};

const TOOL: &str = "/usr/bin/pico4-lens";
/// How long a drag may pause before the motor starts; newer values extend it.
const SETTLE: Duration = Duration::from_millis(150);

static SENDER: OnceLock<Mutex<mpsc::Sender<f32>>> = OnceLock::new();

/// Ask the lens motor to move to `mm`. Returns at once; the motor's position is
/// reported by the runtime and reaches `hmd_stats().ipd` when it stops.
pub fn set(mm: f32) -> anyhow::Result<()> {
    if !Path::new(TOOL).exists() {
        anyhow::bail!("pico4-lens is not installed");
    }

    let tx = SENDER.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("PICO 4 IPD".into())
            .spawn(move || worker(rx))
            .expect("spawn the IPD worker");
        Mutex::new(tx)
    });

    tx.lock()
        .map_err(|_| anyhow::anyhow!("the IPD worker is gone"))?
        .send(mm.clamp(MIN_MM, MAX_MM))
        .map_err(|_| anyhow::anyhow!("the IPD worker is gone"))
}

fn worker(rx: mpsc::Receiver<f32>) {
    while let Ok(first) = rx.recv() {
        let mut target = first;
        // Wait for the drag to settle, taking the newest value each time.
        loop {
            match rx.recv_timeout(SETTLE) {
                Ok(next) => target = next,
                Err(mpsc::RecvTimeoutError::Timeout) => break,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        }
        target = target.clamp(MIN_MM, MAX_MM);

        match std::process::Command::new(TOOL)
            .arg("set")
            .arg(format!("{target:.2}"))
            .output()
        {
            Ok(output) if output.status.success() => {
                log::info!(
                    "IPD moved to {} mm",
                    String::from_utf8_lossy(&output.stdout).trim()
                );
            }
            Ok(output) => {
                log::warn!(
                    "pico4-lens set {target:.2}: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                );
            }
            Err(e) => log::warn!("pico4-lens: {e}"),
        }
    }
}
