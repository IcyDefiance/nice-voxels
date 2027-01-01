//! Writes a world's files on a thread of its own, so the server never waits for the disk.

use super::{
    SaveError,
    components::SavedTypes,
    files::{self, Loaded, WorldFiles},
    format::Batch,
};
use bevy::log::error;
use nice_voxels_world::Registry;
use std::{
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

/// How long to wait before trying again after writing failed.
const RETRY: Duration = Duration::from_secs(5);
/// The same for merging, which takes more work. The journal is safe in the meantime.
const RETRY_MERGE: Duration = Duration::from_secs(60);

/// What doesn't work at the moment, in words for the player.
#[derive(Default)]
struct Failing {
    /// What just happened can't be saved.
    writing: Option<String>,
    /// Everything is in the journal, but there's no new save or backup.
    merging: Option<String>,
}

/// Tells other threads whether saving works.
#[derive(Clone, Default)]
pub struct Problem(Arc<Mutex<Failing>>);

impl Problem {
    /// What the player should know, if anything doesn't work at the moment.
    pub fn get(&self) -> Option<String> {
        let failing = self.lock();
        failing.writing.clone().or_else(|| failing.merging.clone())
    }

    fn set_writing(&self, error: Option<String>) {
        let problem = error.map(|e| format!("The world isn't being saved: {e}"));
        replace_and_log(&mut self.lock().writing, problem);
    }

    fn set_merging(&self, error: Option<String>) {
        let problem = error.map(|e| {
            format!("Your changes are saved, but making a new save or backup failed: {e}")
        });
        replace_and_log(&mut self.lock().merging, problem);
    }

    fn lock(&self) -> MutexGuard<'_, Failing> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Logs a problem when it's new, not every time that trying again fails.
fn replace_and_log(current: &mut Option<String>, new: Option<String>) {
    if let Some(problem) = &new
        && *current != new
    {
        error!("{problem}");
    }
    *current = new;
}

/// Saves a world in the background. Dropping it writes what's left, and waits for that.
pub struct Saver {
    batches: Option<Sender<Batch>>,
    thread: Option<JoinHandle<Result<(), String>>>,
    problem: Problem,
}

impl Saver {
    /// Loads the world in `folder`, and starts saving what happens to it.
    pub fn open(
        folder: &Path,
        registry: &Registry,
        types: &SavedTypes,
    ) -> Result<(Self, Loaded), SaveError> {
        let (files, loaded) = files::open(folder, registry, types)?;
        Ok((Self::start(files)?, loaded))
    }

    fn start(files: WorldFiles) -> Result<Self, SaveError> {
        let (sender, batches) = mpsc::channel();
        let problem = Problem::default();
        let thread = std::thread::Builder::new().name("saver".into()).spawn({
            let problem = problem.clone();
            move || save_all(files, &batches, &problem)
        });
        let thread = thread.map_err(|error| SaveError::Io {
            doing: "Starting to save".into(),
            error,
        })?;
        Ok(Self {
            batches: Some(sender),
            thread: Some(thread),
            problem,
        })
    }

    /// Saves what happened. Doesn't wait. After a crash, either all of it is there or nothing.
    pub fn save(&self, batch: Batch) {
        if let Some(batches) = &self.batches
            && batches.send(batch).is_err()
        {
            self.problem
                .set_writing(Some("the saving thread crashed".into()));
        }
    }

    pub fn problem(&self) -> Problem {
        self.problem.clone()
    }

    /// Writes what's left. If that fails, says why.
    pub fn finish(mut self) -> Result<(), String> {
        self.stop()
    }

    fn stop(&mut self) -> Result<(), String> {
        self.batches = None;
        match self.thread.take().map(JoinHandle::join) {
            Some(Ok(result)) => result,
            Some(Err(_)) => Err("the saving thread crashed".into()),
            None => Ok(()),
        }
    }
}

impl Drop for Saver {
    fn drop(&mut self) {
        if let Err(problem) = self.stop() {
            error!("The world wasn't fully saved: {problem}");
        }
    }
}

/// Saves until the sender of `batches` is dropped and everything is written.
fn save_all(
    mut files: WorldFiles,
    batches: &Receiver<Batch>,
    problem: &Problem,
) -> Result<(), String> {
    let mut retry_merge = Instant::now();
    loop {
        let retry_in = retry_merge.saturating_duration_since(Instant::now());
        let merge_in = files.time_to_merge().map(|t| t.max(retry_in));
        if merge_in == Some(Duration::ZERO) {
            let result = files.merge();
            if result.is_err() {
                retry_merge = Instant::now() + RETRY_MERGE;
            }
            problem.set_merging(result.err().map(|e| e.to_string()));
            continue;
        }

        // The merge may be due long after the last batch.
        let next = match merge_in {
            Some(wait) => batches.recv_timeout(wait),
            None => batches.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };

        match next {
            Ok(batch) => write(&mut files, batches, batch, problem)?,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}

/// Writes a batch. Keeps trying until it works, together with what happens in the meantime. Fails if
/// there's no more time because the server is stopping.
fn write(
    files: &mut WorldFiles,
    batches: &Receiver<Batch>,
    mut batch: Batch,
    problem: &Problem,
) -> Result<(), String> {
    let mut stopping = false;
    while let Err(error) = files.write(&batch) {
        problem.set_writing(Some(error.to_string()));
        if stopping {
            return Err(error.to_string());
        }

        let until = Instant::now() + RETRY;
        stopping = loop {
            match batches.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(later) => batch.add(later),
                Err(RecvTimeoutError::Timeout) => break false,
                Err(RecvTimeoutError::Disconnected) => break true,
            }
        };
    }

    problem.set_writing(None);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::save::{
        backups,
        components::tests::types,
        files::SAVE,
        format::{
            self,
            tests::{batch, edit, registry},
        },
        worlds::Worlds,
    };
    use std::fs;

    fn wait_for(problem: &Problem, wanted: impl Fn(Option<&str>) -> bool) -> Option<String> {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let current = problem.get();
            if wanted(current.as_deref()) {
                return current;
            }
            assert!(Instant::now() < until, "still {current:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Neither the player nor the log may say that edits are lost when only the backup is missing.
    #[test]
    fn a_failed_backup_doesnt_sound_like_lost_edits() {
        let temp = tempfile::tempdir().unwrap();
        let worlds = Worlds::new(temp.path(), registry());
        let folder = worlds.create("Test", 7, 30.0).unwrap();
        // The last save was long ago, so the first edit is merged at once.
        let bytes = fs::read(folder.join(SAVE)).unwrap();
        let mut save = format::read_save(&bytes, &registry()).unwrap();
        save.header.saved_at = 0;
        fs::write(folder.join(SAVE), format::write_save(&save)).unwrap();
        fs::write(folder.join(backups::FOLDER), "in the way").unwrap();

        let (saver, _) = Saver::open(&folder, &registry(), &types()).unwrap();
        let problem = saver.problem();
        saver.save(batch(0..1));
        let merging = wait_for(&problem, |p| p.is_some()).unwrap();
        assert!(merging.starts_with("Your changes are saved"), "{merging}");

        saver.save(batch(1..2));
        saver.finish().unwrap();
        assert_eq!(problem.get(), Some(merging));

        fs::remove_file(folder.join(backups::FOLDER)).unwrap();
        let (_saver, loaded) = Saver::open(&folder, &registry(), &types()).unwrap();
        for edit in [edit(0), edit(1)] {
            assert!(loaded.world.apply(&edit).is_empty(), "it was saved");
        }
    }

    #[test]
    fn writing_again_doesnt_hide_a_failed_backup() {
        let problem = Problem::default();
        problem.set_merging(Some("no backup".into()));
        problem.set_writing(Some("disk full".into()));
        assert!(problem.get().unwrap().ends_with("disk full"));
        problem.set_writing(None);
        assert!(problem.get().unwrap().ends_with("no backup"));
        problem.set_merging(None);
        assert_eq!(problem.get(), None);
    }
}
