//! Writes a world's files on a thread of its own.

use std::{
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use bevy::log::error;
use jiff::Timestamp;
use nice_voxels_world::{EditCommand, Registry};

use super::{
    SaveError,
    files::{self, Loaded, WorldFiles},
    format::Batch,
};
use crate::protocol::PlayerPose;

/// How long edits are gathered before they are written together: about what a crash can lose.
const GATHER: Duration = Duration::from_secs(1);
/// How long to wait before trying again after writing failed.
const RETRY: Duration = Duration::from_secs(5);
/// The same for merging, which takes more work. The journal is safe in the meantime.
const RETRY_MERGE: Duration = Duration::from_secs(60);

/// Something to save.
enum Job {
    Edit(EditCommand),
    Owner(PlayerPose),
}

impl Job {
    fn add_to(self, batch: &mut Batch) {
        match self {
            Job::Edit(command) => batch.edits.push(command),
            Job::Owner(pose) => batch.owner = Some(pose),
        }
    }
}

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
    jobs: Option<Sender<Job>>,
    thread: Option<JoinHandle<Result<(), String>>>,
    problem: Problem,
}

impl Saver {
    /// Loads the world in `folder`, and starts saving what happens to it.
    pub fn open(folder: &Path, registry: &Arc<Registry>) -> Result<(Self, Loaded), SaveError> {
        let (files, loaded) = files::open(folder, registry)?;
        Ok((Self::start(files)?, loaded))
    }

    fn start(files: WorldFiles) -> Result<Self, SaveError> {
        let (sender, jobs) = mpsc::channel();
        let problem = Problem::default();
        let thread = std::thread::Builder::new().name("saver".into()).spawn({
            let problem = problem.clone();
            move || save_all(files, &jobs, &problem)
        });
        let thread = thread.map_err(|error| SaveError::Io {
            doing: "Starting to save".into(),
            error,
        })?;
        Ok(Self {
            jobs: Some(sender),
            thread: Some(thread),
            problem,
        })
    }

    /// Saves an edit that was just applied. Doesn't wait.
    pub fn edit(&self, command: EditCommand) {
        self.send(Job::Edit(command));
    }

    /// Saves where the world's owner is. Doesn't wait.
    pub fn owner(&self, pose: PlayerPose) {
        self.send(Job::Owner(pose));
    }

    fn send(&self, job: Job) {
        if let Some(jobs) = &self.jobs
            && jobs.send(job).is_err()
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
        self.jobs = None;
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

/// Saves until the sender of `jobs` is dropped and everything is written.
fn save_all(mut files: WorldFiles, jobs: &Receiver<Job>, problem: &Problem) -> Result<(), String> {
    let mut retry_merge = Instant::now();
    loop {
        let retry_in = retry_merge.saturating_duration_since(Instant::now());
        let merge_in = files
            .time_to_merge(Timestamp::now())
            .map(|t| t.max(retry_in));
        if merge_in == Some(Duration::ZERO) {
            let result = files.merge(Timestamp::now());
            if result.is_err() {
                retry_merge = Instant::now() + RETRY_MERGE;
            }
            problem.set_merging(result.err().map(|e| e.to_string()));
            continue;
        }

        // The merge may be due long after the last edit.
        let first = match merge_in {
            Some(wait) => jobs.recv_timeout(wait),
            None => jobs.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };

        match first {
            Ok(job) => write_soon(&mut files, jobs, job, problem)?,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}

/// Gathers what happens for a moment, starting with `first`, then writes it. Keeps trying until it
/// works, or fails if there's no more time because the server is stopping.
fn write_soon(
    files: &mut WorldFiles,
    jobs: &Receiver<Job>,
    first: Job,
    problem: &Problem,
) -> Result<(), String> {
    let mut batch = Batch::default();
    first.add_to(&mut batch);

    let mut wait = GATHER;
    loop {
        let until = Instant::now() + wait;
        let stopping = loop {
            match jobs.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(job) => job.add_to(&mut batch),
                Err(RecvTimeoutError::Timeout) => break false,
                Err(RecvTimeoutError::Disconnected) => break true,
            }
        };

        match files.write(&batch) {
            Ok(()) => {
                problem.set_writing(None);
                return Ok(());
            }
            Err(error) => {
                problem.set_writing(Some(error.to_string()));
                if stopping {
                    return Err(error.to_string());
                }
            }
        }
        wait = RETRY;
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::save::{
        backups,
        files::SAVE,
        format::{
            self,
            tests::{edit, registry},
        },
        worlds::Worlds,
    };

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

        let (saver, _) = Saver::open(&folder, &registry()).unwrap();
        let problem = saver.problem();
        saver.edit(edit(0));
        let merging = wait_for(&problem, |p| p.is_some()).unwrap();
        assert!(merging.starts_with("Your changes are saved"), "{merging}");

        saver.edit(edit(1));
        saver.finish().unwrap();
        assert_eq!(problem.get(), Some(merging));

        fs::remove_file(folder.join(backups::FOLDER)).unwrap();
        let (_saver, loaded) = Saver::open(&folder, &registry()).unwrap();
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
