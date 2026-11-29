use std::{
    fs,
    thread,
    time::{Duration, Instant},
};

/// Written by the unprivileged shell. The root `frame-shell-network-guard`
/// service consumes it and applies or removes the nftables rule.
const REQUEST_FILE: &str = "/run/frame-shell-network-guard/request";
const STATE_FILE: &str = "/run/frame-shell-network-guard/state";

/// Requests the system-wide external-network block and waits briefly for the
/// root guard to acknowledge it. The guard's persistent marker is what survives
/// a reboot, so a missing service only delays enforcement, it does not lose it.
pub fn apply(block_external: bool) {
    let request = if block_external { "enable\n" } else { "disable\n" };
    let wanted = if block_external { "enabled" } else { "disabled" };

    if let Err(error) = fs::write(REQUEST_FILE, request) {
        log::warn!("Network privacy request could not be written: {error}");
        return;
    }

    let deadline = Instant::now() + Duration::from_millis(1500);
    while Instant::now() < deadline {
        if fs::read_to_string(STATE_FILE)
            .is_ok_and(|state| state.trim() == wanted)
        {
            log::info!("Network privacy: external internet {wanted}");
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }

    log::warn!("Network privacy guard did not acknowledge the {wanted} request");
}
