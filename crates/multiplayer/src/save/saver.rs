//! Writes a world's files on a thread of its own.

use std::{
    path::Path,
    sync::{
        Arc, Mutex,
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

/// Saves a world in the background. Dropping it writes what's left, and waits for that.
pub struct Saver {
    jobs: Option<Sender<Job>>,
    thread: Option<JoinHandle<Result<(), String>>>,
    problem: Problem,
}

enum Job {
    Edit(EditCommand),
    Owner(PlayerPose),
}

/// Why saving doesn't work at the moment, if it doesn't.
#[derive(Clone, Default)]
pub struct Problem(Arc<Mutex<Option<String>>>);

impl Problem {
    pub fn get(&self) -> Option<String> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn set(&self, problem: Option<String>) {
        let mut current = self.0.lock().unwrap_or_else(|e| e.into_inner());
        // Not every few seconds.
        if let Some(problem) = &problem
            && *current != Some(problem.clone())
        {
            error!("Couldn't save the world: {problem}");
        }
        *current = problem;
    }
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
        let shown = problem.clone();
        let thread = std::thread::Builder::new()
            .name("saver".into())
            .spawn(move || save_all(files, &jobs, &shown))
            .map_err(|error| SaveError::Io {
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
            self.problem.set(Some("the saving thread crashed".into()));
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

impl Batch {
    fn add(&mut self, job: Job) {
        match job {
            Job::Edit(command) => self.edits.push(command),
            Job::Owner(pose) => self.owner = Some(pose),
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
            problem.set(result.err().map(|e| e.to_string()));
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
    batch.add(first);
    let mut wait = GATHER;
    loop {
        let until = Instant::now() + wait;
        let stopping = loop {
            match jobs.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(job) => batch.add(job),
                Err(RecvTimeoutError::Timeout) => break false,
                Err(RecvTimeoutError::Disconnected) => break true,
            }
        };
        match files.write(&batch) {
            Ok(()) => {
                // A failed merge is still a problem; only this one is over.
                if wait == RETRY {
                    problem.set(None);
                }
                return Ok(());
            }
            Err(error) if stopping => return Err(error.to_string()),
            Err(error) => problem.set(Some(error.to_string())),
        }
        wait = RETRY;
    }
}
