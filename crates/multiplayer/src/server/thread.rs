//! Runs a server next to the game, on a thread of its own.

use std::{
    net::SocketAddr,
    sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError},
    thread::JoinHandle,
};

use bevy::{platform::cell::SyncCell, prelude::*};

use super::{ServerConfig, ServerWorld, address, build, run};
use crate::{link::LocalEnd, save::saver::Problem};

/// What's known once a server is ready.
struct Started {
    address: Option<SocketAddr>,
    notice: Option<String>,
    /// Missing if the world isn't saved.
    problem: Option<Problem>,
}

/// A server on its own thread. Dropping it stops the server, which saves its world, and waits for
/// that.
pub struct ServerThread {
    stop: Option<mpsc::Sender<()>>,
    thread: Option<JoinHandle<Result<(), String>>>,
    /// Gets a message once the server is ready, or failed to start.
    starting: SyncCell<Receiver<Result<Started, String>>>,
    started: Option<Started>,
}

impl ServerThread {
    /// Starts a server. Loading a large world takes a while, so [`check_started`] says when it's
    /// ready. `local` connects this process's player.
    ///
    /// [`check_started`]: Self::check_started
    pub fn start(config: ServerConfig, local: LocalEnd) -> Result<Self, String> {
        let (stop, stopped) = mpsc::channel::<()>();
        let (ready, starting) = mpsc::channel();

        let thread = std::thread::Builder::new()
            .name("server".into())
            .spawn(move || {
                // The app has to be made on the thread that uses it.
                let app = match build(&config, [local]) {
                    Ok(app) => app,
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return Ok(());
                    }
                };

                let server = app.world().resource::<ServerWorld>();
                let _ = ready.send(Ok(Started {
                    address: address(&app),
                    notice: server.notice().map(Into::into),
                    problem: server.save_problem(),
                }));

                run(app, |wait| {
                    !matches!(stopped.recv_timeout(wait), Err(RecvTimeoutError::Timeout))
                })
            })
            .map_err(|e| e.to_string())?;

        Ok(Self {
            stop: Some(stop),
            thread: Some(thread),
            starting: SyncCell::new(starting),
            started: None,
        })
    }

    /// Whether the server is ready, or why it couldn't start. `None` if it's still starting.
    pub fn check_started(&mut self) -> Option<Result<(), String>> {
        if self.started.is_some() {
            return Some(Ok(()));
        }

        let result = match self.starting.get().try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err("the server crashed while starting".into()),
        };
        Some(result.map(|started| self.started = Some(started)))
    }

    /// Where it listens, if it's ready and open to the network.
    pub fn address(&self) -> Option<SocketAddr> {
        self.started.as_ref()?.address
    }

    /// Something about the world's files that the player should know.
    pub fn notice(&self) -> Option<String> {
        self.started.as_ref()?.notice.clone()
    }

    /// What the player should know if saving or making backups doesn't work at the moment.
    pub fn save_problem(&self) -> Option<String> {
        self.started.as_ref()?.problem.as_ref()?.get()
    }

    /// Stops the server and waits for it to save. If the last edits couldn't be saved, or the server
    /// had crashed, says so in whole sentences.
    pub fn stop(mut self) -> Result<(), String> {
        self.join()
    }

    fn join(&mut self) -> Result<(), String> {
        self.stop = None;
        match self.thread.take().map(JoinHandle::join) {
            Some(Ok(Err(error))) => Err(format!(
                "The last changes to the world weren't saved: {error}"
            )),
            Some(Err(_)) => {
                let mut error = "The server crashed.".to_string();
                // Its thread still wrote what it had started to save. The rest may be half done.
                let problem = self.started.as_ref().and_then(|s| s.problem.as_ref());
                if let Some(problem) = problem {
                    error += " ";
                    error += problem
                        .get()
                        .as_deref()
                        .unwrap_or("The world was saved, except for about the last second.");
                }
                Err(error)
            }
            Some(Ok(Ok(()))) | None => Ok(()),
        }
    }
}

impl Drop for ServerThread {
    fn drop(&mut self) {
        if let Err(error) = self.join() {
            error!("{error}");
        }
    }
}
