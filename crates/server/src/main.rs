//! The server by itself, for running a world that players join over the network.
//!
//! ```sh
//! cargo run --release -p nice-voxels-server -- [flags]
//! ```
//!
//! Stopping it with Ctrl+C, `systemctl stop` or `docker stop` saves the world.

use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    num::NonZeroUsize,
    path::PathBuf,
    process::ExitCode,
    time::Duration,
};

use bevy::{app::TerminalCtrlCHandlerPlugin, log::LogPlugin, prelude::*};
use clap::Parser;
use nice_voxels_modding::registered_by;
use nice_voxels_multiplayer::{
    protocol::DEFAULT_PORT,
    save::worlds::Worlds,
    server::{self, ServerConfig},
    signals,
};

// The comments on the fields are also what `--help` shows.
/// Runs a Nice Voxels server.
#[derive(Parser)]
struct Flags {
    /// World to run, made if there is none
    #[arg(long, value_name = "NAME", default_value = "server")]
    world: String,
    /// Where worlds are saved [default: the same place as the game's]
    #[arg(long, value_name = "FOLDER")]
    worlds: Option<PathBuf>,
    /// UDP port to listen on
    #[arg(long, value_name = "NUMBER", default_value_t = DEFAULT_PORT)]
    port: u16,
    /// Address of this computer to listen on; :: for IPv6
    #[arg(long, value_name = "ADDRESS", default_value_t = Ipv4Addr::UNSPECIFIED.into())]
    bind: IpAddr,
    /// Most players at once
    #[arg(long, value_name = "NUMBER", default_value = "16")]
    max_players: NonZeroUsize,
    /// Players can only walk, and their movement is checked completely
    #[arg(long)]
    no_flying: bool,
    /// World seed [default: random]
    #[arg(long, value_name = "NUMBER", help_heading = "For a new world")]
    seed: Option<u64>,
    /// Metres between the lowest and highest ground [default: 300]
    #[arg(long, value_name = "METRES", help_heading = "For a new world")]
    relief: Option<f32>,
}

impl Flags {
    /// Finds or makes the world, and returns how to run it.
    fn into_config(self) -> Result<ServerConfig, String> {
        let mods = nice_voxels_mods::plugin;
        let root = self
            .worlds
            .or_else(Worlds::default_root)
            .ok_or("this computer has no data folder, so --worlds is needed")?;
        let folder = Worlds::new(root, registered_by(mods))
            .find_or_create(&self.world, self.seed, self.relief)
            .map_err(|error| error.to_string())?;

        Ok(ServerConfig {
            saved_world: Some(folder),
            max_players: self.max_players.get(),
            flying: !self.no_flying,
            listen: Some(SocketAddr::new(self.bind, self.port)),
            ..ServerConfig::new(mods)
        })
    }
}

fn main() -> ExitCode {
    let flags = Flags::parse();
    // Not with `add_plugins`, which no longer works once the app is ready. Loading the world may
    // already have something to say.
    LogPlugin::default().build(&mut App::new());
    let mut app = match start(flags) {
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

    if let Err(error) = saved {
        eprintln!("The last changes to the world weren't saved: {error}");
        return ExitCode::FAILURE;
    }
    info!("Stopped");
    ExitCode::SUCCESS
}

fn start(flags: Flags) -> Result<App, String> {
    let name = flags.world.clone();
    let config = flags.into_config()?;
    if let Some(folder) = &config.saved_world {
        info!("Loading \"{name}\" from {}", folder.display());
    }
    server::build(&config, [])
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    fn read(flags: &[&str]) -> Result<Flags, clap::Error> {
        Flags::try_parse_from(["server"].iter().chain(flags))
    }

    #[test]
    fn the_flags_are_consistent() {
        Flags::command().debug_assert();
    }

    #[test]
    fn flags_change_the_config() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().to_str().unwrap();

        let config = read(&["--worlds", folder]).unwrap().into_config().unwrap();
        assert!(config.flying);
        assert_eq!(config.max_players, 16);
        assert_eq!(config.listen.unwrap().to_string(), "0.0.0.0:24250");
        assert_eq!(config.saved_world.unwrap(), temp.path().join("server"));

        let flags = "--world Other --port 5 --bind ::1 --max-players 3 --no-flying --seed 7";
        let mut flags: Vec<_> = flags.split(' ').collect();
        flags.extend(["--worlds", folder]);
        let config = read(&flags).unwrap().into_config().unwrap();
        assert!(!config.flying);
        assert_eq!(config.max_players, 3);
        assert_eq!(config.listen.unwrap().to_string(), "[::1]:5");
        let other = config.saved_world.unwrap();

        // The world was made with that seed, and is found again.
        let again = |seed| {
            let flags = ["--worlds", folder, "--world", "Other", "--seed", seed];
            read(&flags).unwrap().into_config()
        };
        assert_eq!(again("7").unwrap().saved_world.unwrap(), other);
        assert!(again("8").is_err());
    }

    #[test]
    fn wrong_flags_are_refused() {
        for flags in [
            "--world --no-flying",
            "--world",
            "--prot 5",
            "--port 99999",
            "--max-players 0",
            "--bind localhost",
            "extra",
        ] {
            assert!(
                read(&flags.split(' ').collect::<Vec<_>>()).is_err(),
                "{flags}"
            );
        }
    }
}
