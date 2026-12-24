//! The server by itself, for running a world that players join over the network.
//!
//! ```sh
//! cargo run --release -p nice-voxels-multiplayer --bin nice-voxels-server -- [flags]
//! ```
//!
//! The world is lost when the server stops, as there's no saving yet.

use std::{net::IpAddr, process::ExitCode, str::FromStr, time::Duration};

use bevy::{app::TerminalCtrlCHandlerPlugin, log::LogPlugin, prelude::*};
use nice_voxels_multiplayer::{
    protocol::MAX_RELIEF,
    server::{self, ServerConfig},
};

const USAGE: &str = "\
Runs a Nice Voxels server.

  --port <number>       UDP port to listen on (default 24250)
  --bind <address>      Address of this computer to listen on (default 0.0.0.0; :: for IPv6)
  --seed <number>       World seed (default 1)
  --relief <metres>     Height between the lowest and highest ground (default 300)
  --max-players <n>     Most players at once (default 16)
  --help                Show this";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let started = parse(args).and_then(|config| {
        let app = server::build(&config, [])?;
        Ok((config, app))
    });
    let (config, mut app) = match started {
        Ok(started) => started,
        Err(error) => {
            eprintln!("Couldn't start the server: {error}");
            return ExitCode::FAILURE;
        }
    };
    // Not with `add_plugins`, which no longer works once the app is ready.
    LogPlugin::default().build(&mut app);
    TerminalCtrlCHandlerPlugin.build(&mut app);
    if let Some(address) = server::address(&app) {
        info!(
            "Listening on {address} (UDP), seed {}, at most {} players. Ctrl+C stops it.",
            config.seed, config.max_players
        );
    }
    server::run(app, |wait: Duration| {
        std::thread::sleep(wait);
        false
    });
    ExitCode::SUCCESS
}

fn parse(args: Vec<String>) -> Result<ServerConfig, String> {
    let mut config = ServerConfig::default().open();
    let mut args = args.into_iter();
    while let Some(flag) = args.next() {
        let value = args.next();
        let listen = config.listen.as_mut().expect("the server is open");
        match flag.as_str() {
            "--port" => listen.set_port(number(&flag, value)?),
            "--bind" => listen.set_ip(number::<IpAddr>(&flag, value)?),
            "--seed" => config.seed = number(&flag, value)?,
            "--relief" => {
                config.relief = number(&flag, value)?;
                if !(0.0..=MAX_RELIEF).contains(&config.relief) {
                    return Err(format!("--relief has to be from 0 to {MAX_RELIEF}"));
                }
            }
            "--max-players" => config.max_players = number(&flag, value)?,
            _ => return Err(format!("unknown flag {flag}\n\n{USAGE}")),
        }
    }
    Ok(config)
}

fn number<T: FromStr>(flag: &str, value: Option<String>) -> Result<T, String> {
    let value = value.ok_or_else(|| format!("{flag} needs a value"))?;
    let parsed = value.parse();
    parsed.map_err(|_| format!("{flag} can't be {value:?}"))
}
