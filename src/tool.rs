//! What went wrong when a bundled tool failed, as a type instead of text
//! someone has to match again (T37). The classifier reads git's English
//! messages: every bundled git call runs with `LC_ALL=C`.

use std::fmt;
use std::process::Command;
use std::time::Duration;

/// Why a tool failed, as far as its output says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// The network or the host could not be reached.
    Offline,
    /// The server wanted credentials it did not get.
    Authentication,
    /// A push the remote refused (its history is ahead).
    RejectedPush,
    /// The path or URL is not a git repository.
    NotARepository,
    /// A branch, remote or reference name git does not accept.
    InvalidName,
    /// Dotwarden stopped the tool after its time limit.
    TimedOut,
    Other,
}

const OFFLINE: [&str; 8] = [
    "could not resolve",
    "failed to connect",
    "timed out",
    "network is unreachable",
    "connection refused",
    "couldn't connect",
    "name or service not known",
    "temporary failure in name resolution",
];

const AUTHENTICATION: [&str; 9] = [
    "authentication failed",
    "could not read username",
    "could not read password",
    "terminal prompts disabled",
    "invalid username or password",
    "returned error: 401",
    "returned error: 403",
    "http 401",
    "http 403",
];

const REJECTED: [&str; 4] = [
    "[rejected]",
    "[remote rejected]",
    "non-fast-forward",
    "fetch first",
];

const NOT_A_REPOSITORY: [&str; 3] = [
    "not a git repository",
    "does not appear to be a git repository",
    "repository not found",
];

const INVALID_NAME: [&str; 4] = [
    "is not a valid branch name",
    "is not a valid remote name",
    "invalid refspec",
    "invalid reference format",
];

impl Failure {
    /// Classify the error output of a tool that exited with a failure.
    pub fn from_stderr(stderr: &str) -> Failure {
        let e = stderr.to_lowercase();
        let has = |signs: &[&str]| signs.iter().any(|s| e.contains(s));
        if has(&AUTHENTICATION) {
            Failure::Authentication
        } else if has(&REJECTED) {
            Failure::RejectedPush
        } else if has(&NOT_A_REPOSITORY) {
            Failure::NotARepository
        } else if has(&INVALID_NAME) {
            Failure::InvalidName
        } else if has(&OFFLINE) {
            Failure::Offline
        } else {
            Failure::Other
        }
    }
}

/// A tool that failed: what ran, the kind of failure and the output lines
/// that explain it (not the command line).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolError {
    pub what: String,
    pub failure: Failure,
    pub detail: String,
}

impl ToolError {
    /// A tool that exited with a failure, from its error output.
    pub fn exited(what: String, stderr: &str) -> Self {
        Self {
            what,
            failure: Failure::from_stderr(stderr),
            detail: relevant(stderr),
        }
    }

    /// A tool stopped after `limit`.
    pub fn timed_out(what: String, limit: Duration) -> Self {
        Self {
            what,
            failure: Failure::TimedOut,
            detail: format!("no answer within {} s", limit.as_secs().max(1)),
        }
    }
}

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.failure {
            Failure::TimedOut => write!(f, "{} timed out: {}", self.what, self.detail),
            _ if self.detail.is_empty() => write!(f, "{} failed: no error output", self.what),
            _ => write!(f, "{} failed: {}", self.what, self.detail),
        }
    }
}

impl std::error::Error for ToolError {}

/// The failure an error carries, wherever in its context chain it sits.
pub fn failure_of(e: &anyhow::Error) -> Option<Failure> {
    e.chain()
        .find_map(|c| c.downcast_ref::<ToolError>())
        .map(|t| t.failure)
}

/// The tool and the subcommand that ran (`git push`, `chezmoi apply`), without
/// the isolation flags, paths and arguments around them.
pub fn what(cmd: &Command) -> String {
    let program = std::path::Path::new(cmd.get_program())
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let args: Vec<String> = cmd
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let valued: &[&str] = match program.as_str() {
        "git" => &["-c", "-C"],
        "chezmoi" => &[
            "--config",
            "--source",
            "--persistent-state",
            "--cache",
            "--destination",
        ],
        _ => return program,
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if valued.contains(&a.as_str()) {
            it.next();
        } else if !a.starts_with('-') {
            return format!("{program} {a}");
        }
    }
    program
}

const RELEVANT_LINES: usize = 4;

/// The fixed advice git prints after "Could not read from remote repository.".
const ADVICE: [&str; 2] = [
    "Please make sure you have the correct access rights",
    "and the repository exists.",
];

/// The lines of a tool's error output that say what happened: git's advice
/// (`hint:`) and the `To <url>` line of a push are left out, the rest is kept
/// (a rejected push keeps its `(fetch first)` line), and so is that fixed advice; joined on one line.
pub fn relevant(stderr: &str) -> String {
    stderr
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| {
            !l.is_empty()
                && !l.starts_with("hint:")
                && !l.starts_with("To ")
                && !ADVICE.contains(&l.as_str())
        })
        .take(RELEVANT_LINES)
        .collect::<Vec<_>>()
        .join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captured_git_output_is_classified() {
        let cases = [
            (
                "fatal: unable to access 'https://x.example/r.git/': Could not resolve host: x.example",
                Failure::Offline,
            ),
            (
                "ssh: connect to host h port 22: Connection timed out",
                Failure::Offline,
            ),
            (
                "fatal: could not read Username for 'https://github.com': terminal prompts disabled",
                Failure::Authentication,
            ),
            (
                "remote: Invalid username or password.\nfatal: Authentication failed for 'https://h/r.git/'",
                Failure::Authentication,
            ),
            (
                "To /srv/r.git\n ! [rejected]        main -> main (fetch first)\nerror: failed to push some refs to '/srv/r.git'",
                Failure::RejectedPush,
            ),
            (
                "! [rejected] main -> main (non-fast-forward)",
                Failure::RejectedPush,
            ),
            (
                "fatal: '/nowhere' does not appear to be a git repository\nfatal: Could not read from remote repository.",
                Failure::NotARepository,
            ),
            (
                "fatal: not a git repository (or any of the parent directories): .git",
                Failure::NotARepository,
            ),
            (
                "fatal: 'a b' is not a valid remote name",
                Failure::InvalidName,
            ),
            (
                "fatal: 'x..y' is not a valid branch name",
                Failure::InvalidName,
            ),
            (
                "error: pathspec 'nope' did not match any file(s) known to git",
                Failure::Other,
            ),
            ("", Failure::Other),
        ];
        for (stderr, want) in cases {
            assert_eq!(Failure::from_stderr(stderr), want, "{stderr}");
        }
    }

    #[test]
    fn an_error_names_what_failed_and_keeps_the_relevant_lines() {
        let mut cmd = Command::new("/opt/libexec/git/bin/git");
        cmd.args([
            "-c",
            "core.askPass=",
            "push",
            "--quiet",
            "--",
            "origin",
            "main",
        ]);
        let stderr = "To /srv/r.git\n ! [rejected]        main -> main (fetch first)\n\
                      error: failed to push some refs to '/srv/r.git'\n\
                      hint: Updates were rejected because the remote contains work\n";
        let e = ToolError::exited(what(&cmd), stderr);
        assert_eq!(e.failure, Failure::RejectedPush);
        assert_eq!(
            e.to_string(),
            "git push failed: ! [rejected] main -> main (fetch first); \
             error: failed to push some refs to '/srv/r.git'"
        );

        let gone = "fatal: '/nowhere' does not appear to be a git repository\n\
                    fatal: Could not read from remote repository.\n\n\
                    Please make sure you have the correct access rights\n\
                    and the repository exists.\n";
        assert_eq!(
            relevant(gone),
            "fatal: '/nowhere' does not appear to be a git repository; \
             fatal: Could not read from remote repository."
        );
    }

    #[test]
    fn chezmoi_is_named_by_its_subcommand_not_its_flags() {
        let mut cmd = Command::new("chezmoi");
        cmd.args([
            "--config", "/c", "--source", "/s", "--no-tty", "apply", "--force",
        ]);
        assert_eq!(what(&cmd), "chezmoi apply");
    }
}
