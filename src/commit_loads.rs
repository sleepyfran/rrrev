//! Reading commits off the main thread, for `gl`: their list, then each one
//! picked. One thread does it all and only bothers with the latest request,
//! so holding `j` down the list doesn't load every commit on the way.

use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use anyhow::Result;

use crate::diff::Diff;
use crate::diff::commits::CommitList;
use crate::diff::git::GitSource;

/// What to read, with the job to answer to.
pub enum Request {
    List { job: u64 },
    Commit { job: u64, id: String },
}

pub enum Loaded {
    List(u64, Result<CommitList>),
    Commit(u64, Result<Diff>),
}

/// The thread, which stops once this is dropped.
pub struct CommitLoads {
    requests: Sender<Request>,
    loaded: Receiver<Loaded>,
}

impl CommitLoads {
    /// Starts it on a repository handle of its own.
    pub fn start(source: &GitSource) -> Result<Self> {
        let source = source.reopen()?;
        let (requests, asked) = mpsc::channel::<Request>();
        let (done, loaded) = mpsc::channel();
        thread::spawn(move || {
            while let Ok(first) = asked.recv() {
                let latest = asked.try_iter().last().unwrap_or(first);
                let answer = match latest {
                    Request::List { job } => Loaded::List(job, source.commits()),
                    Request::Commit { job, id } => Loaded::Commit(job, source.load_commit(&id)),
                };
                if done.send(answer).is_err() {
                    return;
                }
            }
        });
        Ok(Self { requests, loaded })
    }

    pub fn ask(&self, request: Request) {
        let _ = self.requests.send(request);
    }

    /// The latest answer since the last call.
    pub fn latest(&self) -> Option<Loaded> {
        self.loaded.try_iter().last()
    }
}
