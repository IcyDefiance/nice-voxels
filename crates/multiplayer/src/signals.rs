//! Stopping properly when the system asks, so the world is saved.

use bevy::{app::TerminalCtrlCHandlerPlugin, prelude::*};

/// Exits the app when the system or a closed terminal ends the program: `systemctl stop`,
/// `docker stop`, logging out.
///
/// Add it next to Bevy's [`TerminalCtrlCHandlerPlugin`], which only handles Ctrl+C. The `ctrlc`
/// crate that uses could handle these too, but gives up on all of them if any is ignored, as when
/// a server is started with `nohup`.
pub fn plugin(_app: &mut App) {
    #[cfg(unix)]
    if let Err(error) = listen() {
        warn!("Being terminated won't save the last second: {error}");
    }
}

#[cfg(unix)]
fn listen() -> std::io::Result<()> {
    use nix::sys::signal::{SigHandler, Signal, signal};
    use signal_hook::{
        consts::{SIGHUP, SIGTERM},
        iterator::Signals,
    };

    let mut signals = Signals::new([SIGTERM])?;
    // `nohup` ignores this one, so that closing the terminal doesn't stop the program.
    // SAFETY: neither of these handlers runs any code.
    let before = unsafe { signal(Signal::SIGHUP, SigHandler::SigIgn) }?;
    if !matches!(before, SigHandler::SigIgn) {
        signals.add_signal(SIGHUP)?;
    }

    std::thread::Builder::new()
        .name("signals".into())
        .spawn(move || {
            // Only for the first signal: Bevy exits without saving when it's asked again, as when
            // logging out sends two signals.
            if signals.forever().next().is_some() {
                TerminalCtrlCHandlerPlugin::gracefully_exit();
            }
        })?;

    Ok(())
}
