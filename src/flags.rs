//! The game's command line, which can skip the title screen. That helps when testing with two
//! windows. `--help` lists the flags.

use bevy::prelude::*;
use clap::Parser;
use nice_voxels_multiplayer::protocol::DEFAULT_PORT;

use crate::session::{self, LocalServerConfig, Notice, Play, WorldChoice};

/// Does what the flags say. If they're wrong, the title screen says why, as on Windows the game has
/// no console.
pub(super) fn plugin(app: &mut App) {
    match Flags::try_parse() {
        Ok(flags) => flags.apply(app),
        Err(error) if error.use_stderr() => {
            eprintln!("{error}");
            app.insert_resource(Notice(Some(error.to_string())));
        }
        // `--help` isn't a mistake.
        Err(help) => help.exit(),
    }
}

// The comments on the fields are also what `--help` shows.
/// Nice Voxels. Without flags, it starts with the title screen.
#[derive(Parser)]
struct Flags {
    /// Play in this saved world, made if there is none
    #[arg(long, value_name = "NAME")]
    world: Option<String>,
    /// Let others join, on this UDP port [default: 24250]
    #[arg(long, value_name = "PORT")]
    host: Option<Option<u16>>,
    /// Join the server at this address
    #[arg(long, value_name = "ADDRESS", conflicts_with_all = ["world", "host"])]
    join: Option<String>,
    /// Players can only walk in the worlds that this game runs
    #[arg(long)]
    no_flying: bool,
}

impl Flags {
    fn apply(self, app: &mut App) {
        let mut config = app.world_mut().resource_mut::<LocalServerConfig>();
        config.0.flying = !self.no_flying;
        if let Some(how) = self.play() {
            app.add_systems(PostStartup, move |world: &mut World| {
                session::play(world, how.clone());
            });
        }
    }

    /// How to play right away, if that was asked for.
    fn play(self) -> Option<Play> {
        if let Some(address) = self.join {
            return Some(Play::Join(address));
        }
        if self.world.is_none() && self.host.is_none() {
            return None;
        }
        let choice = WorldChoice::Named(self.world.unwrap_or_else(|| "default".into()));
        Some(match self.host {
            Some(port) => Play::Host(choice, port.unwrap_or(DEFAULT_PORT)),
            None => Play::Alone(choice),
        })
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    fn read(flags: &str) -> Result<Flags, clap::Error> {
        Flags::try_parse_from(["game"].into_iter().chain(flags.split_whitespace()))
    }

    #[test]
    fn the_flags_are_consistent() {
        Flags::command().debug_assert();
    }

    #[test]
    fn flags_choose_how_to_play() {
        let named = |name: &str| WorldChoice::Named(name.into());
        for (flags, expected) in [
            ("", None),
            ("--no-flying", None),
            ("--host", Some(Play::Host(named("default"), DEFAULT_PORT))),
            ("--host 5", Some(Play::Host(named("default"), 5))),
            (
                "--host --world a",
                Some(Play::Host(named("a"), DEFAULT_PORT)),
            ),
            (
                "--world a --host",
                Some(Play::Host(named("a"), DEFAULT_PORT)),
            ),
            ("--world a --host 5", Some(Play::Host(named("a"), 5))),
            ("--world a", Some(Play::Alone(named("a")))),
            ("--join a:5", Some(Play::Join("a:5".into()))),
        ] {
            assert_eq!(read(flags).unwrap().play(), expected, "{flags}");
        }
    }

    #[test]
    fn wrong_flags_are_refused() {
        for flags in [
            "--world",
            "--world --host",
            "--host 99999",
            "--host abc",
            "--join",
            "--join a --world b",
            "--wrold a",
        ] {
            assert!(read(flags).is_err(), "{flags}");
        }
    }

    #[test]
    fn flying_can_be_forbidden() {
        for (flags, flying) in [("", true), ("--no-flying", false)] {
            let mut app = App::new();
            app.init_resource::<LocalServerConfig>();
            read(flags).unwrap().apply(&mut app);
            assert_eq!(app.world().resource::<LocalServerConfig>().0.flying, flying);
        }
    }
}
