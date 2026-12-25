//! The server by itself, for running a world that players join over the network.
//!
//! ```sh
//! cargo run --release -p nice-voxels-server -- [flags]
//! ```
//!
//! Stopping it with Ctrl+C, `systemctl stop` or `docker stop` saves the world.

use std::{net::IpAddr, path::PathBuf, process::ExitCode, str::FromStr, time::Duration};

use bevy::{app::TerminalCtrlCHandlerPlugin, log::LogPlugin, prelude::*};
use nice_voxels_modding::registered_by;
use nice_voxels_multiplayer::{
    protocol::MAX_RELIEF,
    save::worlds::Worlds,
    server::{self, ServerConfig},
    signals,
};

const USAGE: &str = "\
Runs a Nice Voxels server.

  --world <name>        World to run, made if there is none (default \"server\")
  --worlds <folder>     Where worlds are saved (default: the same place as the game's)
  --port <number>       UDP port to listen on (default 24250)
  --bind <address>      Address of this computer to listen on (default 0.0.0.0; :: for IPv6)
  --max-players <n>     Most players at once (default 16)
  --no-flying           Players can only walk, and their movement is checked completely
  --help                Show this

For a new world:

  --seed <number>       World seed (default: random)
  --relief <metres>     Height between the lowest and highest ground (default 300)";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    // Not with `add_plugins`, which no longer works once the app is ready. Loading the world may
    // already have something to say.
    LogPlugin::default().build(&mut App::new());
    let mut app = match parse(args).and_then(|config| server::build(&config, [])) {
        Ok(app) => app,
        Err(error) => {
            eprintln!("Couldn't start the server: {error}");
            return ExitCode::FAILURE;
        }
    };
    TerminalCtrlCHandlerPlugin.build(&mut app);
    signals::plugin(&mut app);
    info!("Ctrl+C stops the server and saves the world.");
    let saved = server::run(app, |wait: Duration| {
        std::thread::sleep(wait);
        false
    });
    match saved {
        Ok(()) => {
            info!("Stopped");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("The last changes to the world weren't saved: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Reads the flags, and finds or makes the world.
fn parse(args: Vec<String>) -> Result<ServerConfig, String> {
    let mut config = ServerConfig::new(nice_voxels_mods::plugin).open();
    let (mut world, mut worlds) = ("server".to_string(), None);
    let (mut seed, mut relief) = (None, None);
    let mut args = args.into_iter();
    while let Some(flag) = args.next() {
        if flag == "--no-flying" {
            config.flying = false;
            continue;
        }
        let value = args.next();
        let listen = config.listen.as_mut().expect("the server is open");
        match flag.as_str() {
            "--world" => world = parsed(&flag, value)?,
            "--worlds" => worlds = Some(parsed::<PathBuf>(&flag, value)?),
            "--port" => listen.set_port(parsed(&flag, value)?),
            "--bind" => listen.set_ip(parsed::<IpAddr>(&flag, value)?),
            "--max-players" => config.max_players = parsed(&flag, value)?,
            "--seed" => seed = Some(parsed(&flag, value)?),
            "--relief" => {
                let metres = parsed(&flag, value)?;
                if !(0.0..=MAX_RELIEF).contains(&metres) {
                    return Err(format!("--relief has to be from 0 to {MAX_RELIEF}"));
                }
                relief = Some(metres);
            }
            _ => return Err(format!("unknown flag {flag}\n\n{USAGE}")),
        }
    }
    let worlds = worlds
        .or_else(Worlds::default_root)
        .ok_or("this computer has no data folder, so --worlds is needed")?;
    let worlds = Worlds::new(worlds, registered_by(config.mods));
    let folder = worlds.find_or_create(&world, seed, relief)?;
    info!("Loading \"{world}\" from {}", folder.display());
    config.saved_world = Some(folder);
    Ok(config)
}

fn parsed<T: FromStr>(flag: &str, value: Option<String>) -> Result<T, String> {
    let value = value.ok_or_else(|| format!("{flag} needs a value"))?;
    let parsed = value.parse();
    parsed.map_err(|_| format!("{flag} can't be {value:?}"))
}
