//! Running external tools without ever blocking the caller's thread on pipes,
//! with optional cancellation.

use std::io::Read;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

/// Cooperative cancellation flag shared between a job and its owner.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

#[derive(Debug)]
pub struct Output {
    pub status: ExitStatus,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    pub fn success(&self) -> bool {
        self.status.success()
    }
}

/// How long to keep collecting output after the child has exited. A grandchild
/// that inherited the pipes (ssh with ControlPersist, a daemonised helper) can
/// hold them open for ever; whatever it printed later is not part of the result.
const PIPE_GRACE: Duration = Duration::from_millis(300);

/// Collects a pipe on its own thread. `done` is signalled at end of file.
struct Drain {
    buf: Arc<Mutex<Vec<u8>>>,
    done: mpsc::Receiver<()>,
}

fn drain<R: Read + Send + 'static>(mut r: R) -> Drain {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let (tx, done) = mpsc::channel();
    let shared = Arc::clone(&buf);
    thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        while let Ok(n) = r.read(&mut chunk) {
            if n == 0 {
                break;
            }
            shared
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .extend_from_slice(&chunk[..n]);
        }
        let _ = tx.send(());
    });
    Drain { buf, done }
}

impl Drain {
    /// Wait until `deadline` for end of file, then return what was read.
    fn finish(self, deadline: Instant) -> String {
        let left = deadline.saturating_duration_since(Instant::now());
        let _ = self.done.recv_timeout(left);
        let bytes = self.buf.lock().unwrap_or_else(|p| p.into_inner()).clone();
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

/// The commands run while recording is on (the TUI's `@` log, spec §10): a
/// sequence number, the program and the command line (program name and
/// arguments; never stdin or the environment). Kept in memory only.
#[derive(Debug, Clone)]
pub struct Recorded {
    pub seq: u64,
    pub program: std::path::PathBuf,
    pub line: String,
}

static RECORDING: AtomicBool = AtomicBool::new(false);
static RECORDED: Mutex<std::collections::VecDeque<Recorded>> =
    Mutex::new(std::collections::VecDeque::new());
const RECORD_CAP: usize = 2000;

/// Keep the commands this process runs from now on (newest [`RECORD_CAP`]).
pub fn record_commands() {
    RECORDING.store(true, Ordering::SeqCst);
}

/// The recorded commands numbered after `seq`, oldest first.
pub fn recorded_since(seq: u64) -> Vec<Recorded> {
    let log = RECORDED.lock().unwrap_or_else(|p| p.into_inner());
    log.iter().filter(|r| r.seq > seq).cloned().collect()
}

/// Rewrite the recorded lines numbered up to `upto` (the TUI masks what it has
/// taken into its log when the vault locks).
pub fn rewrite_recorded(upto: u64, f: impl Fn(&str) -> String) {
    let mut log = RECORDED.lock().unwrap_or_else(|p| p.into_inner());
    for r in log.iter_mut().filter(|r| r.seq <= upto) {
        r.line = f(&r.line);
    }
}

fn record(cmd: &Command) {
    if !RECORDING.load(Ordering::SeqCst) {
        return;
    }
    let mut log = RECORDED.lock().unwrap_or_else(|p| p.into_inner());
    let seq = log.back().map_or(1, |r| r.seq + 1);
    if log.len() >= RECORD_CAP {
        log.pop_front();
    }
    log.push_back(Recorded {
        seq,
        program: cmd.get_program().into(),
        line: describe(cmd),
    });
}

/// With `DOTWARDEN_TRACE_EXEC` set, every external run is logged to stderr with
/// its duration, to find where time goes.
struct Trace(Option<(String, Instant)>);

impl Trace {
    fn start(cmd: &Command) -> Self {
        Self(std::env::var_os("DOTWARDEN_TRACE_EXEC").map(|_| {
            let d = describe(cmd);
            (d.chars().take(100).collect(), Instant::now())
        }))
    }
}

impl Drop for Trace {
    fn drop(&mut self) {
        if let Some((d, t)) = &self.0 {
            eprintln!("exec {:>7.1}ms {d}", t.elapsed().as_secs_f64() * 1e3);
        }
    }
}

/// Run `cmd` to completion, capturing output. When `cancel` fires the child is
/// killed and an error is returned. stdin is closed. Returns shortly after the
/// child exits even if a grandchild keeps its output pipes open.
pub fn run(cmd: Command, cancel: Option<&CancelToken>) -> Result<Output> {
    run_with_input(cmd, None, cancel)
}

/// Like [`run`] but feeds `input` to the child's stdin (from its own thread, so
/// a child that writes before it has read everything cannot deadlock).
pub fn run_with_input(
    mut cmd: Command,
    input: Option<Vec<u8>>,
    cancel: Option<&CancelToken>,
) -> Result<Output> {
    let desc = format!("{:?}", cmd.get_program());
    let _trace = Trace::start(&cmd);
    record(&cmd);
    let mut child = cmd
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("starting {desc}"))?;
    if let (Some(bytes), Some(mut stdin)) = (input, child.stdin.take()) {
        thread::spawn(move || {
            use std::io::Write;
            let _ = stdin.write_all(&bytes);
        });
    }
    let out = drain(child.stdout.take().expect("piped"));
    let err = drain(child.stderr.take().expect("piped"));
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if cancel.is_some_and(CancelToken::is_cancelled) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("cancelled");
        }
        thread::sleep(Duration::from_millis(5));
    };
    let deadline = Instant::now() + PIPE_GRACE;
    Ok(Output {
        status,
        stdout: out.finish(deadline),
        stderr: err.finish(deadline),
    })
}

/// Like [`run`] but turns a non-zero exit into an error carrying stderr.
pub fn run_ok(cmd: Command, cancel: Option<&CancelToken>) -> Result<Output> {
    let desc = describe(&cmd);
    let out = run(cmd, cancel)?;
    if !out.success() {
        bail!(
            "`{desc}` failed ({}): {}",
            out.status,
            out.stderr
                .trim()
                .lines()
                .last()
                .unwrap_or("no error output")
        );
    }
    Ok(out)
}

pub fn describe(cmd: &Command) -> String {
    let mut parts = vec![
        std::path::Path::new(cmd.get_program())
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
    ];
    parts.extend(cmd.get_args().map(|a| a.to_string_lossy().into_owned()));
    parts.join(" ")
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn captures_output_and_status() {
        let mut c = Command::new("sh");
        c.args(["-c", "echo out; echo err >&2; exit 3"]);
        let o = run(c, None).unwrap();
        assert_eq!(o.stdout.trim(), "out");
        assert_eq!(o.stderr.trim(), "err");
        assert_eq!(o.status.code(), Some(3));
    }

    #[test]
    fn run_ok_reports_stderr() {
        let mut c = Command::new("sh");
        c.args(["-c", "echo boom >&2; exit 1"]);
        let e = run_ok(c, None).unwrap_err().to_string();
        assert!(e.contains("boom"), "{e}");
    }

    #[test]
    fn returns_when_a_grandchild_keeps_the_pipes_open() {
        // `sleep` inherits stdout/stderr and outlives the shell, like ssh
        // with ControlPersist. run() must not wait for it.
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut c = Command::new("sh");
            c.args(["-c", "sleep 8 & echo hello; echo oops >&2"]);
            let start = Instant::now();
            let out = run(c, None);
            let _ = tx.send((out, start.elapsed()));
        });
        let (out, took) = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("run() hung on the grandchild's pipes");
        let out = out.unwrap();
        assert!(took < Duration::from_secs(3), "{took:?}");
        assert_eq!(out.stdout.trim(), "hello");
        assert_eq!(out.stderr.trim(), "oops");
    }

    #[test]
    fn cancellation_kills_the_child_promptly() {
        let token = CancelToken::new();
        let t2 = token.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            t2.cancel();
        });
        let mut c = Command::new("sleep");
        c.arg("10");
        let start = Instant::now();
        let e = run(c, Some(&token)).unwrap_err().to_string();
        assert_eq!(e, "cancelled");
        assert!(start.elapsed() < Duration::from_secs(3));
    }
}
