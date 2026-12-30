//! Playing sound effects, and changing the volume of sounds that are already playing.

use bevy::prelude::*;

pub(super) fn plugin(app: &mut App) {
    app.add_systems(
        Update,
        apply_global_volume.run_if(resource_changed::<GlobalVolume>),
    );
}

/// Plays a sound once.
pub fn sound_effect(handle: Handle<AudioSource>) -> impl Scene {
    bsn! {
        AudioPlayer(handle)
        PlaybackSettings::DESPAWN
    }
}

/// Bevy only uses [`GlobalVolume`] when a sound starts. This updates those that are playing, except
/// for spatial ones, which have another kind of sink.
fn apply_global_volume(
    global_volume: Res<GlobalVolume>,
    mut playing: Query<(&PlaybackSettings, &mut AudioSink)>,
) {
    for (playback, mut sink) in &mut playing {
        sink.set_volume(global_volume.volume * playback.volume);
    }
}
