//! The menus for going back to an earlier version of a world.

use std::mem;

use bevy::{prelude::*, ui_widgets::Activate};
use nice_voxels_multiplayer::save::{
    SaveError,
    backups::{Backup, Reason},
};

use super::{go_back_on_click, worlds::ChosenWorld};
use crate::{menus::Menu, session::SavedWorlds, theme::widget};

pub(super) fn plugin(app: &mut App) {
    app.init_resource::<ChosenBackup>();
    app.init_resource::<Outcome>();
    app.add_systems(OnEnter(Menu::Backups), spawn_backups_menu);
    app.add_systems(OnEnter(Menu::RestoreBackup), spawn_restore_menu);
}

/// The backup that the player is asked about.
#[derive(Resource, Default)]
struct ChosenBackup(Option<Backup>);

/// What the list says about the last restore the next time it's drawn.
#[derive(Resource, Default)]
struct Outcome(String);

fn spawn_backups_menu(
    mut commands: Commands,
    chosen: Res<ChosenWorld>,
    saved: Res<SavedWorlds>,
    mut outcome: ResMut<Outcome>,
) {
    let title = format!("Backups of \"{}\"", chosen.name);
    let (message, backups) = match saved.get() {
        Ok(worlds) => (mem::take(&mut outcome.0), worlds.backups(&chosen.folder)),
        Err(error) => (error, Vec::new()),
    };
    let rows: Vec<_> = backups
        .into_iter()
        .map(|(backup, header)| backup_row(backup, header.err()))
        .collect();
    commands.spawn_scene(bsn! {
        @widget::ui_root("Backups Menu")
        GlobalZIndex(2)
        DespawnOnExit<Menu>(Menu::Backups)
        Children [
            @widget::header(title)
            --
            @widget::label(message)
            --
            @widget::list()
            Children [ {rows} ]
            --
            @widget::button("Back", go_back_on_click)
        ]
    });
}

/// When and why a backup was made, and a button to restore it unless there's a problem with it.
fn backup_row(backup: Backup, problem: Option<SaveError>) -> impl Scene {
    let text = describe(&backup);
    let details: Vec<_> = problem
        .iter()
        .map(|error| widget::small_label(format!("Can't be restored: {error}")))
        .collect();
    let button = problem
        .is_none()
        .then(|| widget::button_medium("Restore", ask_to_restore(backup)));
    let button: Vec<_> = button.into_iter().collect();
    bsn! {
        @widget::list_row()
        Children [
            @widget::list_text()
            Children [
                @widget::label(text)
                --
                {details}
            ]
            --
            {button}
        ]
    }
}

fn describe(backup: &Backup) -> String {
    let time = backup.time_text();
    match backup.reason {
        Reason::HalfHour => time,
        Reason::MaterialsChanged => format!("{time}, before the game's materials changed"),
        Reason::Restoring => format!("{time}, before restoring a backup"),
    }
}

fn ask_to_restore(
    backup: Backup,
) -> impl Fn(On<Activate>, ResMut<ChosenBackup>, ResMut<NextState<Menu>>) + Clone {
    move |_, mut chosen, mut next_menu| {
        chosen.0 = Some(backup.clone());
        next_menu.set(Menu::RestoreBackup);
    }
}

fn spawn_restore_menu(mut commands: Commands, world: Res<ChosenWorld>, backup: Res<ChosenBackup>) {
    let question = format!("Restore this backup of \"{}\"?", world.name);
    let backup = backup.0.as_ref().map(describe).unwrap_or_default();
    commands.spawn_scene(bsn! {
        @widget::ui_root("Restore Backup Menu")
        GlobalZIndex(2)
        DespawnOnExit<Menu>(Menu::RestoreBackup)
        Children [
            @widget::header(question)
            --
            @widget::label(backup)
            --
            @widget::label("The world as it is now is kept as another backup.")
            --
            @widget::button("Restore", restore)
            --
            @widget::button("Back", go_back_on_click)
        ]
    });
}

/// Restores the backup, and returns to the list with what's there now.
fn restore(
    _: On<Activate>,
    mut world: ResMut<ChosenWorld>,
    backup: Res<ChosenBackup>,
    saved: Res<SavedWorlds>,
    mut outcome: ResMut<Outcome>,
    mut next_menu: ResMut<NextState<Menu>>,
) {
    let Some(backup) = &backup.0 else {
        return;
    };

    let restored = saved.get().and_then(|worlds| {
        let restored = worlds.restore(&world.folder, backup);
        restored.map_err(|e| e.to_string())
    });
    outcome.0 = match restored {
        Ok(header) => {
            // Until now, it may have been the folder's, as a damaged world's name can't be read.
            world.name = header.name;
            format!("Restored the backup from {}.", backup.time_text())
        }
        Err(reason) => format!("Restoring failed: {reason}"),
    };
    next_menu.set(Menu::Backups);
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::{
        menus::worlds::tests::{app_with_worlds, menu, shows, texts},
        screens::tests::{click, tap},
    };

    fn count(app: &mut App, text: &str) -> usize {
        texts(app).iter().filter(|found| *found == text).count()
    }

    #[test]
    fn a_broken_world_is_restored_from_a_backup() {
        let (mut app, _temp) = app_with_worlds();
        let worlds = app.world().resource::<SavedWorlds>().get().unwrap().clone();
        let folder = worlds.create("Island?", 42, 30.0).unwrap();
        worlds.create("No backups", 1, 30.0).unwrap();
        let save = folder.join("world.save");
        let good = fs::read(&save).unwrap();
        let backups = folder.join("backups");
        fs::create_dir(&backups).unwrap();
        let backup = backups.join("2026-03-02T12-00-00Z.save");
        fs::copy(&save, &backup).unwrap();
        fs::write(backups.join("2026-03-01T12-00-00Z.save"), "nonsense").unwrap();
        fs::write(&save, "nonsense").unwrap();
        tap(&mut app, KeyCode::Escape);
        click(&mut app, "Play");
        assert!(shows(&mut app, "Can't be played: "));
        assert_eq!(count(&mut app, "Backups"), 1);

        click(&mut app, "Backups");
        assert_eq!(menu(&app), Menu::Backups);
        assert!(shows(&mut app, "Backups of \"Island_\""), "its folder");
        assert!(shows(&mut app, "Can't be restored: "));
        assert_eq!(count(&mut app, "Restore"), 1);

        // It asks first.
        click(&mut app, "Restore");
        assert_eq!(menu(&app), Menu::RestoreBackup);
        assert!(shows(&mut app, "Restore this backup of \"Island_\"?"));
        click(&mut app, "Back");
        assert_eq!(menu(&app), Menu::Backups);
        assert_eq!(fs::read(&save).unwrap(), b"nonsense");
        click(&mut app, "Restore");
        click(&mut app, "Restore");
        assert_eq!(fs::read(&save).unwrap(), good);

        // The broken world is in the list too now.
        assert_eq!(menu(&app), Menu::Backups);
        assert!(shows(&mut app, "Backups of \"Island?\""));
        assert_eq!(count(&mut app, "Back"), 1);
        assert!(shows(&mut app, "Restored the backup from 2026-03-02 "));
        assert!(shows(&mut app, ", before restoring a backup"));
        assert_eq!(count(&mut app, "Restore"), 1);
        click(&mut app, "Restore");
        click(&mut app, "Restore");
        assert_eq!(count(&mut app, "Restore"), 2);

        // It says so if that fails, but not for ever. The newest is the first.
        let newest = fs::read_dir(&backups).unwrap().map(|e| e.unwrap().path());
        let newest = newest.filter(|path| path.is_dir());
        for path in newest {
            let _ = fs::remove_file(path.join("world.save"));
        }
        click(&mut app, "Restore");
        click(&mut app, "Restore");
        assert!(shows(&mut app, "Restoring failed: "));
        tap(&mut app, KeyCode::Escape);
        assert_eq!(menu(&app), Menu::Worlds);
        assert!(shows(&mut app, "Last played "));
        click(&mut app, "Backups");
        assert!(!shows(&mut app, "Restoring failed: "));
    }
}
