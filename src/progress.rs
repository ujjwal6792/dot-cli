//! The steps of a long read as they start and end, for whoever shows them
//! (the TUI's loading dialog). Without a sink it costs nothing.

use std::sync::Arc;
use std::time::{Duration, Instant};

/// Told a step's label when it starts (`None`) and when it ends (its time).
pub type Sink = Arc<dyn Fn(&'static str, Option<Duration>) + Send + Sync>;

#[derive(Clone, Default)]
pub struct Progress(Option<Sink>);

impl Progress {
    pub fn new(sink: Sink) -> Self {
        Self(Some(sink))
    }

    /// Run `f` as the step `label`.
    pub fn step<T>(&self, label: &'static str, f: impl FnOnce() -> T) -> T {
        let Some(sink) = &self.0 else { return f() };
        sink(label, None);
        let started = Instant::now();
        let out = f();
        sink(label, Some(started.elapsed()));
        out
    }
}
