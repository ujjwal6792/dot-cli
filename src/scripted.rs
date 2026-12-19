//! The scripted adapter of the tool seam (T37): answers a tool run by its
//! arguments, can delay the answer and can fail, so a test needs no real
//! program and no network.

use std::process::ExitStatus;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};

use crate::exec::{Call, CancelToken, Output, Runner};
use crate::tool::{self, ToolError};

/// What a matching run answers.
#[derive(Debug, Clone, Default)]
pub struct Reply {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
    pub delay: Duration,
    /// The program cannot be started at all.
    pub cannot_start: bool,
}

impl Reply {
    pub fn ok(stdout: &str) -> Self {
        Self {
            stdout: stdout.into(),
            ..Self::default()
        }
    }

    pub fn fail(code: i32, stderr: &str) -> Self {
        Self {
            code,
            stderr: stderr.into(),
            ..Self::default()
        }
    }

    pub fn missing() -> Self {
        Self {
            cannot_start: true,
            ..Self::default()
        }
    }

    pub fn after(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }
}

#[derive(Clone, Default)]
pub struct Script {
    rules: Vec<(Vec<String>, Reply)>,
    calls: Arc<Mutex<Vec<String>>>,
}

impl Script {
    pub fn new() -> Self {
        Self::default()
    }

    /// A run whose arguments contain every one of `words` gets `reply`; the
    /// first rule that matches wins.
    pub fn on(mut self, words: &[&str], reply: Reply) -> Self {
        self.rules
            .push((words.iter().map(|w| w.to_string()).collect(), reply));
        self
    }

    /// The runs so far, as `program args`.
    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

#[cfg(unix)]
fn status(code: i32) -> ExitStatus {
    std::os::unix::process::ExitStatusExt::from_raw(code << 8)
}

impl Runner for Script {
    fn run(&self, call: Call<'_>) -> Result<Output> {
        let line = crate::exec::describe(&call.cmd);
        self.calls.lock().unwrap().push(line.clone());
        let args: Vec<String> = call
            .cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let Some((_, reply)) = self
            .rules
            .iter()
            .find(|(words, _)| words.iter().all(|w| args.contains(w)))
        else {
            return Err(anyhow!("no scripted answer for `{line}`"));
        };
        if reply.cannot_start {
            bail!("starting {:?}: not found", call.cmd.get_program());
        }
        let started = Instant::now();
        while started.elapsed() < reply.delay {
            if call.cancel.is_some_and(CancelToken::is_cancelled) {
                bail!("cancelled");
            }
            if let Some(limit) = call.timeout.filter(|l| started.elapsed() >= *l) {
                return Err(ToolError::timed_out(tool::what(&call.cmd), limit).into());
            }
            thread::sleep(Duration::from_millis(5));
        }
        Ok(Output {
            status: status(reply.code),
            stdout: reply.stdout.clone(),
            stderr: reply.stderr.clone(),
        })
    }
}
