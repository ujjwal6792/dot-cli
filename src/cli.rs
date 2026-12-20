//! Command-line interface (spec §9).

use std::io::{BufRead, IsTerminal, Write};
use std::process::ExitCode;

use anyhow::Result;
use clap::error::ErrorKind;
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use serde_json::json;

use crate::error::{self, DwError};
use crate::machine;
use crate::repo::{self, DEFAULT_BRANCH};
use crate::requests::Plan;
use crate::store::Store;
use crate::{cmds, doctor, onboard, remote, settings_cmds, status, tui, vault_cmds};

/// Dotfiles, secrets and variables in sync across your machines.
///
/// Exit codes: 0 ok, 1 error, 2 usage, 3 needs approval, 4 vault locked,
/// 5 conflict, 6 refused public remote, 7 stale. With --json, errors are printed
/// on stdout as {"error": {"kind", "code", "message"}}.
#[derive(Debug, Parser)]
#[command(version, about, long_about = None)]
pub struct Cli {
    /// Print machine-readable JSON instead of human output.
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub command: Option<Command>,
}

/// The commands under headings, in the order a person meets them (F3). A
/// command missing here fails `every_command_is_in_exactly_one_help_group`.
pub const GROUPS: &[(&str, &[&str])] = &[
    (
        "Everyday",
        &["sync", "status", "diff", "track", "untrack", "ls"],
    ),
    (
        "Set up",
        &[
            "init", "clone", "import", "remote", "vault", "hide", "settings",
        ],
    ),
    (
        "Pending items and agents",
        &["pending", "approve", "activity", "skill"],
    ),
    (
        "Changes, step by step",
        &[
            "stage", "unstage", "commit", "discard", "resolve", "apply", "pull", "push", "fetch",
        ],
    ),
    (
        "Machines and values",
        &["machine", "assign", "variant", "values", "encrypt"],
    ),
    (
        "History and recovery",
        &[
            "undo", "log", "show", "revert", "restore", "snapshot", "stash", "branch", "archive",
        ],
    ),
    (
        "Maintenance",
        &["doctor", "upgrade-templates", "self-update"],
    ),
    ("Rarely used", &["tui", "completions", "man", "help"]),
];

/// `Cli::command()` whose `--help` lists the commands under `GROUPS` with the
/// descriptions of their definitions, so the list cannot drift from them.
pub fn command() -> clap::Command {
    let cmd = Cli::command();
    let width = GROUPS
        .iter()
        .flat_map(|(_, names)| names.iter().map(|n| n.len()))
        .max()
        .unwrap_or(0);
    let mut groups = String::new();
    for (heading, names) in GROUPS {
        groups += &format!("{heading}:\n");
        for name in *names {
            let about = if *name == "help" {
                Some("Print this message or the help of a command".to_string())
            } else {
                cmd.find_subcommand(name)
                    .and_then(|c| c.get_about())
                    .map(|a| a.to_string())
            };
            groups += &format!("  {name:<width$}  {}\n", about.unwrap_or_default());
        }
        groups += "\n";
    }
    cmd.help_template(format!(
        "{{about-with-newline}}\n{{usage-heading}} {{usage}}\n\n{groups}Options:\n{{options}}"
    ))
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Create a repository and register this computer as a machine
    Init {
        /// Registry name for this machine (a-z, 0-9, '-'); prompted for when omitted.
        #[arg(long)]
        name: Option<String>,
        /// Name of the default branch of the new repository.
        #[arg(long, default_value = DEFAULT_BRANCH)]
        branch: String,
        /// Show exactly what would be created without changing anything.
        #[arg(long)]
        dry_run: bool,
        /// In a terminal, do not offer to set a vault passphrase.
        #[arg(long)]
        no_vault: bool,
        /// In a terminal, do not offer to add a remote.
        #[arg(long)]
        no_remote: bool,
    },
    /// Clone an existing repository and register this computer
    Clone {
        /// Location of the repository: an https:// or ssh URL, a file:// URL or a path.
        url: String,
        /// Registry name for this machine (a-z, 0-9, '-'); prompted for when omitted.
        #[arg(long)]
        name: Option<String>,
        /// Reuse an existing registry entry with this name (re-installing the same machine).
        #[arg(long)]
        adopt: bool,
        /// Show exactly what would be done without cloning or changing anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Show this machine, its backup state and what to do next
    Status,
    /// Check tool versions, paths, the machine and repository health
    Doctor,
    /// Add tracking of files or folders as pending items
    ///
    /// Paths are HOME paths: `~/x`, absolute, or relative to the current folder.
    /// A folder tracks its current files and is recorded as a tracked folder: new
    /// files that appear in it later show up as New, never added automatically.
    /// New tracked files apply to all machines. Hidden paths are refused.
    Track {
        /// Files, symlinks or folders to track.
        #[arg(required = true, num_args = 1..)]
        paths: Vec<String>,
        /// Store files holding detected secrets as they are (humans only; the
        /// default refuses, or moves the secret to the vault).
        #[arg(long)]
        allow_plaintext: bool,
        /// Apply immediately instead of leaving the items in the pending list.
        #[arg(long)]
        apply: bool,
        /// Show exactly what would change without adding or applying anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Track the files of an existing dotfiles setup
    ///
    /// Reads the file list of a bare git repository (read-only; it is never
    /// written) or a path list, and adds pending items to track the files as they
    /// are in HOME now; no history is carried over. A folder whose every non-hidden
    /// file was listed becomes a tracked folder. Missing, hidden and outside-HOME
    /// paths, and secrets without a vault, are skipped with reasons. Exits 1
    /// when nothing could be added.
    #[command(group(clap::ArgGroup::new("source").required(true).args(["bare", "from_file"])))]
    Import {
        /// A bare repository whose work tree is HOME (as in `git --git-dir=DIR --work-tree=$HOME`).
        #[arg(long, value_name = "DIR")]
        bare: Option<String>,
        /// A file with one HOME-relative path per line; `-` reads stdin.
        #[arg(long, value_name = "LIST")]
        from_file: Option<String>,
        /// Apply immediately instead of leaving the items in the pending list.
        #[arg(long)]
        apply: bool,
        /// Show the grouping, the items and the skips without adding anything.
        #[arg(long)]
        dry_run: bool,
        /// Print every path, item and skip instead of capped lists and groups.
        #[arg(long)]
        verbose: bool,
    },
    /// Add untracking of files or folders as pending items
    ///
    /// The files leave the repository (staged in git, not committed); every
    /// machine keeps its HOME copy.
    Untrack {
        /// Tracked files or folders to stop tracking.
        #[arg(required = true, num_args = 1..)]
        paths: Vec<String>,
        /// Apply immediately instead of leaving the items in the pending list.
        #[arg(long)]
        apply: bool,
        /// Show exactly what would change without adding or applying anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Choose which machines receive tracked files
    ///
    /// A target is `platform:darwin|linux`, `distribution:<id>`, `family:<id>`
    /// or `machine:<name>`. A file applies when it has no includes or any include
    /// matches, and no exclude matches (excludes win). A folder's assignment
    /// covers everything below it. The preview lists which tracked files stop or
    /// start applying on which registry machines. Without --include, --exclude
    /// or --unset, only --clear changes the assignment (back to all machines).
    Assign {
        /// Tracked files or folders.
        #[arg(required = true, num_args = 1..)]
        paths: Vec<String>,
        /// Add an include (repeatable).
        #[arg(long, value_name = "TARGET")]
        include: Vec<String>,
        /// Add an exclude (repeatable).
        #[arg(long, value_name = "TARGET")]
        exclude: Vec<String>,
        /// Take a target out of both lists (repeatable).
        #[arg(long, value_name = "TARGET")]
        unset: Vec<String>,
        /// Remove the existing assignment first (before --include and --exclude).
        #[arg(long)]
        clear: bool,
        /// Apply immediately instead of leaving the item in the pending list.
        #[arg(long)]
        apply: bool,
        /// Show exactly what would change without adding or applying anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Keep different content of one tracked file per target
    ///
    /// `add` stores the file's current HOME content as the variant for TARGET;
    /// the content stored so far becomes the default variant. A machine receives
    /// the most specific variant that matches it (machine > distribution >
    /// family > platform > default). Two matches at the same level block that
    /// file only. Each change is one pending item with an exact preview.
    Variant {
        #[command(subcommand)]
        action: VariantCmd,
    },
    /// Variables and secrets with per-target overrides
    ///
    /// A variable has a default and optional overrides per target; a machine
    /// receives the most specific match (machine > distribution > family >
    /// platform > default). `wire` replaces this machine's value in a tracked
    /// file by a reference, so the file renders the right value on every
    /// machine. Every change is one pending item with an exact preview.
    Values {
        #[command(subcommand)]
        action: ValuesCmd,
    },
    /// Create, unlock or lock the vault that holds secrets
    ///
    /// `init` creates the identity, wrapped by a passphrase and by a one-time
    /// recovery code. Passphrases are read only from an interactive terminal
    /// (never from arguments, the environment or a pipe), and only by a human.
    /// `unlock` keeps the identity in the OS keychain (or a 0600 runtime file)
    /// for a limited time (default 15 minutes); `lock` ends it.
    Vault {
        #[command(subcommand)]
        action: VaultCmd,
    },
    /// Upgrade the repository's fixed templates as a pending item
    UpgradeTemplates {
        /// Apply immediately instead of leaving the item in the pending list.
        #[arg(long)]
        apply: bool,
        /// Show exactly what would change without adding or applying anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Update dotwarden to the newest release (install.sh installs only)
    ///
    /// Reads the published releases, verifies the bundle's checksums and switches
    /// ~/.local/share/dotwarden/current to it, keeping the version it replaces for
    /// --rollback. Disabled for source builds and packages.
    SelfUpdate {
        /// Only report whether a newer release is available.
        #[arg(long, conflicts_with = "rollback")]
        check: bool,
        /// Include prereleases (-rc versions).
        #[arg(long, conflicts_with = "rollback")]
        pre: bool,
        /// Switch back to the version the last update replaced.
        #[arg(long)]
        rollback: bool,
        /// Show exactly what would change without downloading a release or switching anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Store a tracked file encrypted in the vault
    Encrypt {
        /// A tracked file.
        path: String,
        /// Apply immediately instead of leaving the item in the pending list.
        #[arg(long)]
        apply: bool,
        /// Show exactly what would change without adding or applying anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Internal: print a secret for chezmoi (needs dotwarden's per-run token).
    #[command(name = "__secret", hide = true)]
    HelperSecret {
        /// The secret's name.
        name: String,
        /// This machine's targets as a JSON list.
        targets: String,
    },
    /// Internal: print an encrypted file for chezmoi (needs dotwarden's per-run token).
    #[command(name = "__file", hide = true)]
    HelperFile {
        /// The encrypted file's id.
        id: String,
    },
    /// List, register, rename, retire or preview machines
    Machine {
        #[command(subcommand)]
        action: MachineCmd,
    },
    /// List, show, drop or apply pending items
    ///
    /// Lists when no subcommand is given.
    Pending {
        #[command(subcommand)]
        action: Option<PendingCmd>,
    },
    /// List, add or remove hide rules
    ///
    /// Lists when no subcommand is given. Hide rules use gitignore syntax relative to HOME, are shared by all
    /// machines, keep noise out of the file browser and refuse tracking. Changes
    /// go through the pending list.
    Hide {
        #[command(subcommand)]
        action: Option<HideCmd>,
    },
    /// Show and change preferences and repository-wide settings
    ///
    /// Lists when no subcommand is given. Preferences belong to this machine
    /// (~/.config/dotwarden/config.toml) and change at once; repository-wide
    /// settings reach every machine and change through pending items.
    Settings {
        #[command(subcommand)]
        action: Option<SettingsCmd>,
    },
    /// Show which files in a folder are tracked
    ///
    /// States: tracked, tracked-folder, contains-tracked, new (untracked file in a
    /// tracked folder), untracked, hidden.
    Ls {
        /// A HOME path (`~/x`, absolute or relative); the current folder inside HOME, else HOME.
        path: Option<String>,
        /// Include entries matched by hide rules.
        #[arg(long, short = 'a')]
        all: bool,
    },
    /// Stage changes and new files for the next commit
    ///
    /// Paths are HOME paths; a folder stages every change below it. Staging a
    /// new file inside a tracked folder starts tracking it. Incoming changes,
    /// conflicts, deleted files and templates are refused.
    Stage {
        /// Files or folders to stage.
        #[arg(num_args = 0..)]
        paths: Vec<String>,
        /// Stage every change that can be staged.
        #[arg(long, conflicts_with = "paths")]
        all: bool,
        /// Store files holding detected secrets as they are (humans only; the
        /// default refuses, or moves the secret to the vault).
        #[arg(long)]
        allow_plaintext: bool,
        /// Stage only this hunk of the one file (see `dw diff --hunks`); repeatable.
        #[arg(long = "hunk", value_name = "N", conflicts_with = "all")]
        hunk: Vec<usize>,
        /// Stage only this changed line of the one file (numbers from `dw diff --hunks`); repeatable.
        #[arg(long = "line", value_name = "N", conflicts_with = "all")]
        line: Vec<usize>,
        /// Show what would be staged without changing anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Unstage changes (HOME is not touched)
    ///
    /// HOME is not touched; the file shows as a local change again.
    Unstage {
        /// Files or folders to unstage.
        #[arg(num_args = 0..)]
        paths: Vec<String>,
        /// Unstage everything.
        #[arg(long, conflicts_with = "paths")]
        all: bool,
        /// Unstage only this hunk of the one file (see `dw diff --hunks --staged`); repeatable.
        #[arg(long = "hunk", value_name = "N", conflicts_with = "all")]
        hunk: Vec<usize>,
        /// Unstage only this changed line of the one file; repeatable.
        #[arg(long = "line", value_name = "N", conflicts_with = "all")]
        line: Vec<usize>,
        /// Show what would be unstaged without changing anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Commit the staged changes
    ///
    /// Without -m an editor ($VISUAL or $EDITOR) opens when run in a terminal.
    /// Commits made with DOTWARDEN_AGENT set carry an `Agent: <name>` trailer.
    Commit {
        /// Commit message; repeat for further paragraphs.
        #[arg(short, long = "message")]
        messages: Vec<String>,
        /// Replace the last commit (refused once it is on a remote branch).
        #[arg(long)]
        amend: bool,
        /// Show what would be committed without committing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Show local, new and staged changes as diffs
    ///
    /// In a terminal the diff goes through the bundled delta; --no-pager and
    /// --json (or a pipe) give plain unified diff.
    Diff {
        /// A HOME file or folder; everything when omitted.
        path: Option<String>,
        /// Print plain unified diff even in a terminal.
        #[arg(long)]
        no_pager: bool,
        /// List the hunks of one file with numbered changed lines, for
        /// `dw stage --hunk/--line`. Masked files are listed read-only.
        #[arg(long, requires = "path")]
        hunks: bool,
        /// With --hunks: the staged side (for `dw unstage --hunk/--line`).
        #[arg(long, requires = "hunks")]
        staged: bool,
    },
    /// Discard local changes: return files to their committed version
    ///
    /// A snapshot of the current files is taken first (`dw snapshot list`).
    /// Needs a human: from an agent (DOTWARDEN_AGENT) or without a terminal and
    /// without --yes the request goes to the pending list and the exit code is 3;
    /// a human approves it with `dw approve`.
    Discard {
        /// Files or folders with local changes.
        #[arg(required = true, num_args = 1..)]
        paths: Vec<String>,
        /// Do not ask for confirmation (ignored for agents).
        #[arg(long, short = 'y')]
        yes: bool,
        /// Show what would be overwritten without changing anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Resolve a conflict hunk by hunk
    ///
    /// `--take local` stages the HOME version; `--take incoming` writes the
    /// incoming version over HOME (a snapshot is taken first); `--merge` merges
    /// both line by line and, when edits overlap, opens $EDITOR on a private
    /// merge file (exit 5 without a terminal). Conflict markers never reach the
    /// live file. The result is staged. From an agent (DOTWARDEN_AGENT) taking
    /// the incoming version or merging goes to the pending list (exit 3).
    /// During `pull --merge`, resolves the stored repository form instead:
    /// local is this branch, incoming is the remote; HOME stays unchanged.
    Resolve {
        /// The conflicting file.
        path: String,
        /// Keep one whole side.
        #[arg(long, value_parser = ["local", "incoming"])]
        take: Option<String>,
        /// Merge both sides automatically.
        #[arg(long, conflicts_with = "take")]
        merge: bool,
        /// Show what would happen without changing anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Take back the last local action
    ///
    /// Undoes stage, unstage, track, untrack, assign and other applied items,
    /// a discard (from its snapshot) or the last commit while it is unpushed.
    /// Refused when the repository changed since the action, or, for a discard,
    /// when a HOME file it would write changed since. Never touches a remote.
    Undo {
        /// Show what would be undone without changing anything.
        #[arg(long, conflicts_with = "list")]
        dry_run: bool,
        /// Show the journal of actions that can be undone, newest first.
        #[arg(long)]
        list: bool,
    },
    /// Export or import an encrypted archive of the repository
    Archive {
        #[command(subcommand)]
        action: ArchiveCmd,
    },
    /// List or restore snapshots taken before HOME files were overwritten
    ///
    /// Lists when no subcommand is given.
    Snapshot {
        #[command(subcommand)]
        action: Option<SnapshotCmd>,
    },
    /// Manage the remotes this repository syncs with
    ///
    /// Public remotes are refused (exit 6): secret names, variables and the machine
    /// registry would be readable by anyone. Adding or removing a remote needs a
    /// human: from an agent, or without a terminal and without --yes, the request
    /// goes to the pending list (exit 3).
    Remote {
        #[command(subcommand)]
        action: RemoteCmd,
    },
    /// Download new commits from a remote
    ///
    /// Never changes HOME or the working tree.
    Fetch {
        /// Fetch every remote instead of only the default one.
        #[arg(long)]
        all: bool,
        /// Name the remotes that would be fetched without contacting them.
        #[arg(long)]
        dry_run: bool,
    },
    /// Take in the remote's commits; HOME is never touched
    ///
    /// Fast-forwards; when this machine has commits the remote lacks, they are
    /// replayed on top of the remote's (only commits not on any remote), and a
    /// conflict aborts leaving everything as before. `--merge` makes a merge
    /// commit instead; its conflicts stay in progress for `dw resolve`, then
    /// `--continue` or `--abort`. Changed files show as Incoming; `dw apply` writes them.
    Pull {
        /// Remote to pull from (default: the branch's remote, else origin).
        remote: Option<String>,
        /// Merge instead of rebasing when history has diverged.
        #[arg(long, conflicts_with_all = ["continue_merge", "abort"])]
        merge: bool,
        /// Finish a merge whose conflicts are resolved.
        #[arg(long = "continue", conflicts_with = "abort")]
        continue_merge: bool,
        /// Abandon a merge in progress.
        #[arg(long)]
        abort: bool,
        /// Show what pulling would do, from what was last fetched; no network, nothing changes.
        #[arg(long, conflicts_with_all = ["continue_merge", "abort"])]
        dry_run: bool,
    },
    /// List, create, switch or delete local branches
    ///
    /// Never writes HOME.
    Branch {
        #[command(subcommand)]
        action: BranchCmd,
    },
    /// Set local changes aside
    ///
    /// Stashes tracked HOME edits and the independent source index (untracked files excluded).
    Stash {
        #[command(subcommand)]
        action: StashCmd,
    },
    /// Review files as they were at a past commit
    ///
    /// Historical rendered files go through Incoming; HEAD and HOME stay unchanged.
    Restore {
        /// Commit or revision to restore from.
        #[arg(long, required_unless_present = "clear", conflicts_with = "clear")]
        at: Option<String>,
        /// HOME files or folders to restore.
        paths: Vec<String>,
        /// All files received in both historical and current assignments.
        #[arg(long, conflicts_with = "paths")]
        all: bool,
        /// Remove review candidates without writing HOME.
        #[arg(long)]
        clear: bool,
        /// Preview without saving candidates.
        #[arg(long)]
        dry_run: bool,
    },
    /// List commits, newest first
    ///
    /// Each commit shows the agent that made it.
    Log {
        /// Only commits touching this file (HOME path) or repository path.
        path: Option<String>,
        /// How many commits to list.
        #[arg(short = 'n', long, default_value_t = 20)]
        count: usize,
    },
    /// Show one commit's changes
    ///
    /// Secrets are masked; in a terminal the diff goes through delta.
    Show {
        /// Commit hash or revision (for example HEAD).
        commit: String,
        /// Only this file (HOME path or repository path).
        path: Option<String>,
    },
    /// Undo a commit with a new commit
    ///
    /// The revert is a normal local commit.
    Revert {
        /// Commit hash or revision to undo; merge commits use their first parent.
        commit: String,
        /// Show the files the revert would change without creating it.
        #[arg(long)]
        dry_run: bool,
    },
    /// Write incoming changes to HOME
    ///
    /// Only Incoming files are written. Files changed both here and in the
    /// repository (conflicts) are never overwritten: a conflict named explicitly
    /// exits 5, with --all it is skipped and listed.
    Apply {
        /// Files or folders to apply.
        #[arg(num_args = 0..)]
        paths: Vec<String>,
        /// Apply every incoming file.
        #[arg(long, conflicts_with = "paths")]
        all: bool,
        /// Show what would be written without changing anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Push committed changes to a remote
    ///
    /// Visibility is checked again before every push; a public remote exits 6.
    /// Needs a human: from an agent, or without a terminal and without --yes, the
    /// request goes to the pending list (exit 3) and a human approves it with
    /// `dw approve`. With nothing ahead of the remote nothing is pushed or added.
    Push {
        /// Remote to push to (default: the branch's remote, else origin).
        #[arg(conflicts_with = "all")]
        remote: Option<String>,
        /// Push to every remote.
        #[arg(long)]
        all: bool,
        /// Do not ask for confirmation (ignored for agents).
        #[arg(long, short = 'y')]
        yes: bool,
        /// Show what would be pushed without changing anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Take in other machines' changes, then share this machine's
    ///
    /// Fast-forward pulls only (diverged history stops with the `pull` hint);
    /// Incoming files without a Local edit are applied (snapshot first);
    /// conflicts (exit 5) and a locked vault (exit 4) stop before staging. Every
    /// Local and New file is staged (secrets without a vault, clashed variants
    /// and refused templates are skipped and listed) and everything staged is
    /// committed. In a terminal the plan is shown and confirmed first. Agents,
    /// and runs without a terminal and without --yes, commit locally and the
    /// push becomes a pending item (exit 3).
    Sync {
        /// Commit message; repeat for further paragraphs (default: generated).
        #[arg(short, long = "message", conflicts_with = "edit")]
        messages: Vec<String>,
        /// Write the commit message in $VISUAL or $EDITOR.
        #[arg(short, long)]
        edit: bool,
        /// Do not ask for confirmation (ignored for agents).
        #[arg(long, short = 'y')]
        yes: bool,
        /// Remote to pull from and push to (default: the branch's, else origin).
        #[arg(long)]
        remote: Option<String>,
        /// Show the plan from the last fetch; no network, nothing changes.
        #[arg(long)]
        dry_run: bool,
    },
    /// Approve pending items that need a human
    ///
    /// Without ids, walks the items waiting for a human (an agent's push,
    /// discard, remote change, ...) one at a time: each shows what it does now
    /// and asks y (approve), n (keep) or q (stop). Your own items stay with the
    /// review (`dw pending apply`). Without a terminal it lists them and exits 3;
    /// agents are refused and the request stays in the pending list.
    Approve {
        /// Item numbers (see `dw pending`); without them, every item waiting for a human.
        ids: Vec<u64>,
        /// Show what would be applied without asking or applying.
        #[arg(long)]
        dry_run: bool,
    },
    /// Show which commands ran, who ran them and how they ended
    ///
    /// Records hold command names only, never arguments, paths or values.
    Activity {
        /// How many of the newest records to show.
        #[arg(short = 'n', long, default_value_t = 20)]
        count: usize,
        /// Only records of this actor (`human` or an agent name).
        #[arg(long)]
        actor: Option<String>,
    },
    /// Print a shell completion script
    ///
    /// One script on stdout for SHELL, or with --dir the scripts of every supported shell.
    Completions {
        /// Shell to generate for (bash, elvish, fish, powershell or zsh).
        #[arg(required_unless_present = "dir", conflicts_with = "dir")]
        shell: Option<clap_complete::Shell>,
        /// Write the completion scripts of every supported shell into this directory.
        #[arg(long, value_name = "DIR")]
        dir: Option<std::path::PathBuf>,
    },
    /// Generate man pages
    ///
    /// dw(1) on stdout, or every page into a directory with --dir.
    Man {
        /// Write dw.1 and one page per command into this directory.
        #[arg(long)]
        dir: Option<std::path::PathBuf>,
    },
    /// Print or install the bundled agent skill
    ///
    /// The skill tells an agent how to use dw safely: what it may do, what needs
    /// a human, and how to read the exit codes.
    Skill {
        /// Write <DIR>/dotwarden/SKILL.md (for example ~/.claude/skills).
        #[arg(long, value_name = "DIR")]
        install: Option<std::path::PathBuf>,
        /// Replace an installed skill that differs.
        #[arg(long, requires = "install")]
        force: bool,
    },
    /// Open the terminal UI (the default with no command)
    Tui,
}

#[derive(Debug, Subcommand)]
pub enum VariantCmd {
    /// Store the current HOME content of a tracked file as the variant for a target.
    Add {
        /// A tracked file.
        path: String,
        /// platform:darwin|linux, distribution:<id>, family:<id> or machine:<name>.
        #[arg(long, value_name = "TARGET")]
        target: String,
        /// Apply immediately instead of leaving the item in the pending list.
        #[arg(long)]
        apply: bool,
        /// Show exactly what would change without adding or applying anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// List variant files, their targets and the variant this machine receives.
    List {
        /// Only this tracked file.
        path: Option<String>,
    },
    /// Remove the variant for a target; the last one turns the file back into a plain file.
    Remove {
        /// A tracked file with variants.
        path: String,
        /// The target whose variant is removed.
        #[arg(long, value_name = "TARGET")]
        target: String,
        /// Apply immediately instead of leaving the item in the pending list.
        #[arg(long)]
        apply: bool,
        /// Show exactly what would change without adding or applying anything.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum VaultCmd {
    /// Create the vault (identity, recipient, passphrase and recovery code).
    Init,
    /// Unlock with the passphrase (terminal only).
    Unlock,
    /// End the unlock session.
    Lock,
    /// Show whether the vault exists and is unlocked.
    Status,
    /// Change the passphrase (rewrites identity.age only).
    Passwd,
    /// Set a new passphrase using the recovery code.
    Recover,
}

#[derive(Debug, Subcommand)]
pub enum ValuesCmd {
    /// Set a secret's value (read from the terminal, never from arguments).
    ///
    /// A new secret needs only the vault's public recipient; changing an existing
    /// one needs an unlock. `--placeholder` adds the name only (agents may do
    /// this); a human sets the value later.
    AddSecret {
        /// Letters, digits, `_` and `-`.
        name: String,
        /// Set the override for this target instead of the default.
        #[arg(long, value_name = "TARGET")]
        target: Option<String>,
        /// Add the name only; no value.
        #[arg(long)]
        placeholder: bool,
        /// Apply immediately (the default: a value can never wait in the pending list).
        #[arg(long)]
        apply: bool,
        /// Show what would change without changing anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// List variables: default, overrides, the value this machine receives, files using them.
    List,
    /// Show one variable in full.
    Show {
        /// The variable's name.
        name: String,
    },
    /// Create a variable, or change its default or one override.
    SetVariable {
        /// Letters, digits, `_` and `-`.
        name: String,
        /// The value (one line). Use `--` before a value starting with `-`.
        value: String,
        /// Set the override for this target instead of the default
        /// (platform:<p>, distribution:<d>, family:<f> or machine:<name>).
        #[arg(long, value_name = "TARGET")]
        target: Option<String>,
        /// Apply immediately instead of leaving the item in the pending list.
        #[arg(long)]
        apply: bool,
        /// Show exactly what would change without adding or applying anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove one override, or the whole variable when no target is given.
    UnsetVariable {
        /// The variable's name.
        name: String,
        /// Remove only the override for this target.
        #[arg(long, value_name = "TARGET")]
        target: Option<String>,
        /// Apply immediately instead of leaving the item in the pending list.
        #[arg(long)]
        apply: bool,
        /// Show exactly what would change without adding or applying anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove a variable or secret (refused while files reference it, unless --force).
    Remove {
        /// The variable's or secret's name.
        name: String,
        /// Remove although files reference it (they stop rendering); needs a human's approval.
        #[arg(long)]
        force: bool,
        /// Apply immediately instead of leaving the item in the pending list.
        #[arg(long)]
        apply: bool,
        /// Show exactly what would change without adding or applying anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove one per-target override of a secret (needs an unlock).
    UnsetSecret {
        /// The secret's name.
        name: String,
        /// The override's target.
        #[arg(long, value_name = "TARGET")]
        target: String,
        /// Apply immediately (the default: this edits the encrypted secret).
        #[arg(long)]
        apply: bool,
        /// Show what would change without changing anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Replace this machine's value of a variable in a tracked file by references.
    Wire {
        /// A tracked file containing the variable's value.
        path: String,
        /// The variable to reference.
        name: String,
        /// For a placeholder secret: the stand-in text in the file that the reference
        /// replaces (rendered empty, with a warning, until a human sets the value).
        #[arg(long, value_name = "TEXT")]
        literal: Option<String>,
        /// Apply immediately instead of leaving the item in the pending list.
        #[arg(long)]
        apply: bool,
        /// Show exactly what would change without adding or applying anything.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum MachineCmd {
    /// List the registry: name, platform, distribution, families, retired.
    List,
    /// Register another machine in advance (through the pending list).
    Add {
        /// Registry name ([a-z0-9-]).
        name: String,
        /// darwin or linux.
        #[arg(long)]
        platform: String,
        /// The os-release ID, or macos.
        #[arg(long)]
        distribution: String,
        /// A distribution family such as arch-like or debian (repeatable).
        #[arg(long)]
        family: Vec<String>,
        /// Apply immediately instead of leaving the item in the pending list.
        #[arg(long)]
        apply: bool,
        /// Show exactly what would change without adding or applying anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Rename a machine in the registry, every assignment and every override.
    Rename {
        /// Current name.
        old: String,
        /// New name.
        new: String,
        /// Apply immediately instead of leaving the item in the pending list.
        #[arg(long)]
        apply: bool,
        /// Show exactly what would change without adding or applying anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Retire a machine: remove it from every assignment and mark it retired.
    ///
    /// Needs a human: from an agent, or without a terminal and without --yes,
    /// the request goes to the pending list (exit 3). This machine cannot be retired.
    Retire {
        /// Machine to retire.
        name: String,
        /// Do not ask for confirmation (ignored for agents).
        #[arg(long, short = 'y')]
        yes: bool,
        /// Show what would change without changing anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Point this computer at an existing registry machine (human only).
    ///
    /// For when the machine was renamed on another computer: its entry must
    /// match this computer's platform and distribution.
    Use {
        /// Registry machine this computer is.
        name: String,
        /// Check that this computer could be that machine without changing it.
        #[arg(long)]
        dry_run: bool,
    },
    /// List the tracked files a machine would receive.
    ///
    /// Uses a throwaway chezmoi state; nothing in HOME or the real state is written.
    Preview {
        /// Registry machine to preview.
        name: String,
        /// Also show the diff against this machine's HOME.
        #[arg(long)]
        diff: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum RemoteCmd {
    /// Add a remote after checking that it is not public.
    ///
    /// github.com, gitlab.com, codeberg.org and bitbucket.org are probed
    /// anonymously over HTTPS. Other hosts need you to confirm in a terminal that
    /// the repository is private; the answer is remembered for that URL.
    Add {
        /// Name of the remote, for example origin.
        name: String,
        /// Repository URL (https, ssh, scp-style, file or a path).
        url: String,
        /// Do not ask for confirmation (ignored for agents).
        #[arg(long, short = 'y')]
        yes: bool,
        /// Show what would change without changing anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove a remote.
    Remove {
        /// Name of the remote.
        name: String,
        /// Do not ask for confirmation (ignored for agents).
        #[arg(long, short = 'y')]
        yes: bool,
        /// Show what would change without changing anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// List the remotes and how their visibility is verified.
    List,
}

#[derive(Debug, Subcommand)]
pub enum BranchCmd {
    /// List local branches and mark the default/current branch.
    List,
    /// Create a branch at HEAD without switching.
    Create {
        /// New branch name.
        name: String,
        /// Preview without creating a branch.
        #[arg(long)]
        dry_run: bool,
    },
    /// Switch source/index only; refuse overlapping staged edits.
    Switch {
        /// Existing local branch name.
        name: String,
        /// Preview affected repository paths.
        #[arg(long)]
        dry_run: bool,
    },
    /// Delete a branch with human approval; agents queue a pending item.
    Delete {
        /// Existing local branch name.
        name: String,
        /// Explicitly allow deleting an unmerged branch after approval.
        #[arg(long)]
        force: bool,
        /// Confirm as a human (agents cannot approve themselves).
        #[arg(long, short = 'y')]
        yes: bool,
        /// Preview without deleting or queuing.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum StashCmd {
    /// List Dotwarden stashes, with HOME and index paths.
    List,
    /// Save tracked HOME and index independently, then clean those paths to HEAD.
    Push {
        /// Preview the HOME/index paths; nothing is written.
        #[arg(long)]
        dry_run: bool,
        /// Confirm overwriting HOME with HEAD after a safety snapshot.
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// Restore a stash only onto its unchanged base/index/HOME; conflicts retain it.
    Pop {
        /// Stash id (newest by default).
        id: Option<String>,
        /// Preview without applying or removing the stash.
        #[arg(long)]
        dry_run: bool,
        /// Confirm after previewing affected paths.
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// Delete a stash with human approval.
    Drop {
        /// Stash id (newest by default).
        id: Option<String>,
        /// Preview without deletion.
        #[arg(long)]
        dry_run: bool,
        /// Confirm as a human (agents queue a pending item).
        #[arg(long, short = 'y')]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum ArchiveCmd {
    /// Write a git bundle of the repository and this machine's registry name,
    /// encrypted with the vault passphrase (asked on the terminal).
    Export {
        /// File to write, for example `dotwarden.archive`.
        file: std::path::PathBuf,
        /// Replace the file when it exists.
        #[arg(long)]
        force: bool,
        /// Show what would be archived without writing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Restore a fresh machine from an archive, offline. Run on a computer
    /// without a dotwarden repository, then `dw apply --all`.
    Import {
        /// Archive written by `dw archive export`.
        file: std::path::PathBuf,
        /// Decrypt and describe the archive without restoring it.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum SnapshotCmd {
    /// List snapshots, newest first.
    List {
        /// Only snapshots holding this HOME path.
        path: Option<String>,
    },
    /// Put snapshotted files back in HOME; what is there now is snapshotted first.
    Restore {
        /// Snapshot id from `dw snapshot list`.
        id: String,
        /// Only these files or folders (default: everything in the snapshot).
        paths: Vec<String>,
        /// Show what would be restored without changing anything.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum PendingCmd {
    /// List pending items; stale ones are marked.
    List,
    /// Show everything one item will change.
    Show {
        /// Item number.
        id: u64,
    },
    /// Remove items from the list without applying them.
    Drop {
        /// Item numbers.
        ids: Vec<u64>,
        /// Drop every item.
        #[arg(long)]
        all: bool,
        /// Show what would be dropped without dropping it.
        #[arg(long)]
        dry_run: bool,
    },
    /// Apply items: each is all-or-nothing and staged in git (not committed).
    ///
    /// An item whose files or repository changed since it was added is stale: it
    /// is skipped and kept, and the exit code is 7.
    Apply {
        /// Item numbers.
        ids: Vec<u64>,
        /// Apply every item.
        #[arg(long)]
        all: bool,
        /// Show what would be applied (and which items are stale) without applying.
        #[arg(long)]
        dry_run: bool,
        /// Approve items that need a human without asking (never for agents).
        #[arg(long, short = 'y')]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum SettingsCmd {
    /// List every setting: value, default and where the value comes from.
    List,
    /// Print one setting's value (or a binding's keys: keys.<scope>.<action>).
    Get {
        /// A setting from `dw settings list`, or keys.<scope>.<action>.
        key: String,
    },
    /// Change a setting; a repository-wide one becomes a pending item.
    Set {
        /// A setting from `dw settings list`, or keys.<scope>.<action>.
        key: String,
        /// The new value; for a binding, one key or several separated by spaces.
        value: String,
        /// Show exactly what would change without changing anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove a setting so that its default applies again.
    Unset {
        /// A setting from `dw settings list`, or keys.<scope>.<action>.
        key: String,
        /// Show exactly what would change without changing anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// List every action of the TUI by scope with its default and current keys.
    Keys,
}

#[derive(Debug, Subcommand)]
pub enum HideCmd {
    /// List the hide rules.
    List,
    /// Add hide rules (gitignore syntax, e.g. `/.cache/` or `*.log`).
    Add {
        /// Rules to add.
        #[arg(required = true, num_args = 1..)]
        patterns: Vec<String>,
        /// Apply immediately instead of leaving the items in the pending list.
        #[arg(long)]
        apply: bool,
        /// Show exactly what would change without adding or applying anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove hide rules (exact text as listed).
    Remove {
        /// Rules to remove.
        #[arg(required = true, num_args = 1..)]
        patterns: Vec<String>,
        /// Apply immediately instead of leaving the items in the pending list.
        #[arg(long)]
        apply: bool,
        /// Show exactly what would change without adding or applying anything.
        #[arg(long)]
        dry_run: bool,
    },
}

pub fn main(bin_name: &'static str) -> ExitCode {
    quiet_broken_pipe();
    let json = std::env::args_os().any(|a| a == "--json");
    let matches = match command().name(bin_name).try_get_matches() {
        Ok(m) => m,
        Err(e) => {
            let informational =
                matches!(e.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion);
            if informational || !json {
                e.exit();
            }
            return report(error::Kind::Usage, &e.render().to_string(), true);
        }
    };
    let cli = match Cli::from_arg_matches(&matches) {
        Ok(c) => c,
        Err(e) => e.exit(),
    };
    let json = cli.json;
    cmds::set_json(json);
    let command = command_path(&matches);
    let code = match run(cli) {
        Ok(code) => code,
        Err(e) => {
            let (kind, message) = error::classify(&e);
            report(kind, &message, json)
        }
    };
    crate::render::forget();
    log_activity(&command, &code);
    code
}

/// The subcommand chain, e.g. `pending apply`; `tui` when none was given.
fn command_path(matches: &clap::ArgMatches) -> String {
    let mut names = Vec::new();
    let mut m = matches;
    while let Some((name, sub)) = m.subcommand() {
        names.push(name);
        m = sub;
    }
    if names.is_empty() {
        "tui".into()
    } else {
        names.join(" ")
    }
}

/// Record the command in the activity log, once the repository exists. Reads
/// and dry-runs are not logged (they write nothing, spec §9), nor are chezmoi's helper calls.
fn log_activity(command: &str, code: &ExitCode) {
    let check = command == "self-update" && std::env::args_os().any(|a| a == "--check");
    if is_read_only(command) || check || std::env::args_os().any(|a| a == "--dry-run") {
        return;
    }
    let env = crate::paths::process_env();
    let Ok(dirs) = crate::paths::Dirs::from_env(&env) else {
        return;
    };
    if !dirs.state_dir().is_dir() {
        return;
    }
    crate::agent::record(&dirs, &env, command, exit_number(*code));
}

fn is_read_only(command: &str) -> bool {
    let last = command.rsplit(' ').next().unwrap_or_default();
    matches!(last, "list" | "show" | "status" | "preview")
        || matches!(
            command,
            "status"
                | "doctor"
                | "ls"
                | "diff"
                | "log"
                | "pending"
                | "hide"
                | "settings"
                | "settings get"
                | "settings keys"
                | "tui"
                | "activity"
                | "helper-secret"
                | "helper-file"
                | "completions"
                | "man"
                | "skill"
        )
}

/// ExitCode has no accessor; every code dotwarden returns is 0..=7 (spec §9).
fn exit_number(code: ExitCode) -> u8 {
    (0..=7).find(|n| code == ExitCode::from(*n)).unwrap_or(1)
}

/// Rust ignores SIGPIPE, so printing into a closed pipe (`dw status | head`)
/// panics; exit quietly with the conventional 128+SIGPIPE status instead.
fn quiet_broken_pipe() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let text = info
            .payload()
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| info.payload().downcast_ref::<&str>().copied())
            .unwrap_or_default();
        if text.contains("Broken pipe") {
            std::process::exit(141);
        }
        default(info);
    }));
}

fn report(kind: error::Kind, message: &str, json: bool) -> ExitCode {
    if json {
        let mut v = error::to_json(kind, message);
        v["actor"] = cmds::actor().into();
        v["stop"] = cmds::stop_json(kind, message);
        let human = |c: &str| serde_json::json!([{"actor": "human", "command": c}]);
        v["next"] = match kind {
            error::Kind::NeedsApproval => human("dw approve"),
            error::Kind::VaultLocked => human("dw vault unlock"),
            _ => serde_json::json!([]),
        };
        println!("{v}");
    } else {
        eprintln!("error: {}", message.trim_end());
    }
    ExitCode::from(kind.code())
}

fn run(cli: Cli) -> Result<ExitCode> {
    if let Some(Command::SelfUpdate {
        check,
        pre,
        rollback,
        dry_run,
    }) = cli.command
    {
        let flags = crate::self_update::Flags {
            check,
            pre,
            rollback,
            dry_run,
        };
        return crate::self_update::run(&crate::paths::process_env(), flags);
    }
    let store = Store::from_process()?;
    let json = cmds::json();
    match cli.command.unwrap_or(Command::Tui) {
        Command::Init {
            name,
            branch,
            dry_run,
            no_vault,
            no_remote,
        } => {
            let name = resolve_name(&store, name, &[], dry_run)?;
            let ask = InitQuestions {
                vault: !no_vault,
                remote: !no_remote,
            };
            cmd_init(&store, name, &branch, dry_run, ask)?;
        }
        Command::Clone {
            url,
            name,
            adopt,
            dry_run,
        } => return cmd_clone(&store, &url, name, adopt, dry_run),
        Command::Status => {
            if store.dirs.repo_elsewhere().is_some() {
                cmds::require_initialised(&store)?;
            }
            let s = status::collect(&store, None)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&s)?);
            } else {
                print!(
                    "{}",
                    s.render_human(crate::changes::agent(&store).is_some())
                );
            }
        }
        Command::Doctor => {
            let report = doctor::run(&store);
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                print!("{}", report.render_human());
            }
            if !report.ok {
                return Ok(ExitCode::from(error::Kind::Error.code()));
            }
        }
        Command::Track {
            paths,
            allow_plaintext,
            apply,
            dry_run,
        } => {
            cmds::allow_plaintext(&store, allow_plaintext)?;
            return cmds::track_cmd(&store, Plan::Track, &paths, apply, dry_run);
        }
        Command::Import {
            bare,
            from_file,
            apply,
            dry_run,
            verbose,
        } => {
            let from = match (bare, from_file) {
                (Some(dir), _) => crate::import::From::Bare(dir),
                (None, Some(list)) => crate::import::From::List(list),
                (None, None) => unreachable!("clap requires one source"),
            };
            return cmds::import_cmd(&store, &from, apply, dry_run, verbose);
        }
        Command::Untrack {
            paths,
            apply,
            dry_run,
        } => return cmds::track_cmd(&store, Plan::Untrack, &paths, apply, dry_run),
        Command::Assign {
            paths,
            include,
            exclude,
            unset,
            clear,
            apply,
            dry_run,
        } => {
            let edits = cmds::AssignArgs {
                include,
                exclude,
                unset,
                clear,
            };
            return cmds::assign_cmd(&store, &paths, &edits, apply, dry_run);
        }
        Command::Variant { action } => {
            return match action {
                VariantCmd::Add {
                    path,
                    target,
                    apply,
                    dry_run,
                } => cmds::variant_edit(&store, true, &path, &target, apply, dry_run),
                VariantCmd::Remove {
                    path,
                    target,
                    apply,
                    dry_run,
                } => cmds::variant_edit(&store, false, &path, &target, apply, dry_run),
                VariantCmd::List { path } => cmds::variant_list(&store, path.as_deref()),
            };
        }
        Command::Vault { action } => {
            return match action {
                VaultCmd::Init => vault_cmds::init(&store),
                VaultCmd::Unlock => vault_cmds::unlock(&store),
                VaultCmd::Lock => vault_cmds::lock(&store),
                VaultCmd::Status => vault_cmds::status(&store),
                VaultCmd::Passwd => vault_cmds::passwd(&store),
                VaultCmd::Recover => vault_cmds::recover(&store),
            };
        }
        Command::UpgradeTemplates { apply, dry_run } => {
            return vault_cmds::upgrade_templates(&store, apply, dry_run);
        }
        Command::Encrypt {
            path,
            apply,
            dry_run,
        } => return vault_cmds::encrypt(&store, &path, apply, dry_run),
        Command::HelperSecret { name, targets } => {
            return vault_cmds::helper_secret(&store, &name, &targets);
        }
        Command::HelperFile { id } => return vault_cmds::helper_file(&store, &id),
        Command::SelfUpdate { .. } => unreachable!("self-update runs without a store"),
        Command::Values { action } => {
            return match action {
                ValuesCmd::AddSecret {
                    name,
                    target,
                    placeholder,
                    apply: _,
                    dry_run,
                } => vault_cmds::add_secret(&store, &name, target.as_deref(), placeholder, dry_run),
                ValuesCmd::List => cmds::values_list(&store),
                ValuesCmd::Show { name } => cmds::values_show(&store, &name),
                ValuesCmd::SetVariable {
                    name,
                    value,
                    target,
                    apply,
                    dry_run,
                } => cmds::values_set(&store, &name, &value, target.as_deref(), apply, dry_run),
                ValuesCmd::UnsetVariable {
                    name,
                    target,
                    apply,
                    dry_run,
                } => cmds::values_unset(&store, &name, target.as_deref(), apply, dry_run),
                ValuesCmd::Wire {
                    path,
                    name,
                    literal,
                    apply,
                    dry_run,
                } => cmds::values_wire(&store, &path, &name, literal.as_deref(), apply, dry_run),
                ValuesCmd::Remove {
                    name,
                    force,
                    apply,
                    dry_run,
                } => cmds::values_remove(&store, &name, force, apply, dry_run),
                ValuesCmd::UnsetSecret {
                    name,
                    target,
                    apply: _,
                    dry_run,
                } => vault_cmds::unset_secret(&store, &name, &target, dry_run),
            };
        }
        Command::Machine { action } => {
            return match action {
                MachineCmd::List => cmds::machine_list(&store),
                MachineCmd::Add {
                    name,
                    platform,
                    distribution,
                    family,
                    apply,
                    dry_run,
                } => cmds::machine_add(
                    &store,
                    crate::machine::Machine {
                        name,
                        platform,
                        distribution,
                        families: family,
                        retired: false,
                    },
                    apply,
                    dry_run,
                ),
                MachineCmd::Rename {
                    old,
                    new,
                    apply,
                    dry_run,
                } => cmds::machine_rename(&store, &old, &new, apply, dry_run),
                MachineCmd::Retire { name, yes, dry_run } => {
                    cmds::machine_retire(&store, &name, yes, dry_run)
                }
                MachineCmd::Use { name, dry_run } => cmds::machine_use(&store, &name, dry_run),
                MachineCmd::Preview { name, diff } => cmds::machine_preview(&store, &name, diff),
            };
        }
        Command::Pending { action } => {
            return match action.unwrap_or(PendingCmd::List) {
                PendingCmd::List => cmds::pending_list(&store),
                PendingCmd::Show { id } => cmds::pending_show(&store, id),
                PendingCmd::Drop { ids, all, dry_run } => {
                    cmds::pending_drop(&store, &ids, all, dry_run)
                }
                PendingCmd::Apply {
                    ids,
                    all,
                    dry_run,
                    yes,
                } => cmds::pending_apply(&store, &ids, all, dry_run, yes),
            };
        }
        Command::Settings { action } => {
            return match action.unwrap_or(SettingsCmd::List) {
                SettingsCmd::List => settings_cmds::list(&store),
                SettingsCmd::Get { key } => settings_cmds::get(&store, &key),
                SettingsCmd::Set {
                    key,
                    value,
                    dry_run,
                } => settings_cmds::set(&store, &key, &value, dry_run),
                SettingsCmd::Unset { key, dry_run } => settings_cmds::unset(&store, &key, dry_run),
                SettingsCmd::Keys => settings_cmds::keys(&store),
            };
        }
        Command::Hide { action } => {
            return match action.unwrap_or(HideCmd::List) {
                HideCmd::List => cmds::hide_list(&store),
                HideCmd::Add {
                    patterns,
                    apply,
                    dry_run,
                } => cmds::hide_cmd(&store, true, &patterns, apply, dry_run),
                HideCmd::Remove {
                    patterns,
                    apply,
                    dry_run,
                } => cmds::hide_cmd(&store, false, &patterns, apply, dry_run),
            };
        }
        Command::Stage {
            paths,
            all,
            allow_plaintext,
            hunk,
            line,
            dry_run,
        } => {
            cmds::allow_plaintext(&store, allow_plaintext)?;
            let by = crate::hunks::Selection {
                hunks: hunk,
                lines: line,
            };
            return cmds::stage_cmd(&store, true, &paths, all, &by, dry_run);
        }
        Command::Unstage {
            paths,
            all,
            hunk,
            line,
            dry_run,
        } => {
            let by = crate::hunks::Selection {
                hunks: hunk,
                lines: line,
            };
            return cmds::stage_cmd(&store, false, &paths, all, &by, dry_run);
        }
        Command::Commit {
            messages,
            amend,
            dry_run,
        } => return cmds::commit_cmd(&store, messages, amend, dry_run),
        Command::Diff {
            path,
            no_pager,
            hunks,
            staged,
        } => {
            if hunks {
                return cmds::hunks_cmd(&store, path.as_deref().unwrap_or_default(), staged);
            }
            return cmds::diff_cmd(&store, path.as_deref(), no_pager);
        }
        Command::Discard {
            paths,
            yes,
            dry_run,
        } => return cmds::discard_cmd(&store, &paths, yes, dry_run),
        Command::Resolve {
            path,
            take,
            merge,
            dry_run,
        } => return cmds::resolve_cmd(&store, &path, take.as_deref(), merge, dry_run),
        Command::Remote { action } => {
            return match action {
                RemoteCmd::Add {
                    name,
                    url,
                    yes,
                    dry_run,
                } => cmds::remote_add(&store, &name, &url, yes, dry_run),
                RemoteCmd::Remove { name, yes, dry_run } => {
                    cmds::remote_remove(&store, &name, yes, dry_run)
                }
                RemoteCmd::List => cmds::remote_list(&store),
            };
        }
        Command::Fetch { all, dry_run } => return cmds::fetch_cmd(&store, all, dry_run),
        Command::Pull {
            remote,
            merge,
            continue_merge,
            abort,
            dry_run,
        } => {
            let mode = if merge {
                crate::remote::PullMode::Merge
            } else {
                crate::remote::PullMode::Rebase
            };
            let action = if continue_merge {
                Some("continue")
            } else if abort {
                Some("abort")
            } else {
                None
            };
            return cmds::pull_cmd(&store, remote.as_deref(), mode, action, dry_run);
        }
        Command::Branch { action } => return cmds::branch_cmd(&store, action),
        Command::Stash { action } => return cmds::stash_cmd(&store, action),
        Command::Restore {
            at,
            paths,
            all,
            clear,
            dry_run,
        } => return cmds::restore_at_cmd(&store, at.as_deref(), &paths, all, clear, dry_run),
        Command::Log { path, count } => {
            return cmds::log_cmd(&store, path.as_deref(), count);
        }
        Command::Show { commit, path } => {
            return cmds::show_cmd(&store, &commit, path.as_deref());
        }
        Command::Revert { commit, dry_run } => {
            return cmds::revert_cmd(&store, &commit, dry_run);
        }
        Command::Apply {
            paths,
            all,
            dry_run,
        } => return cmds::apply_cmd(&store, &paths, all, dry_run),
        Command::Push {
            remote,
            all,
            yes,
            dry_run,
        } => return cmds::push_cmd(&store, remote.as_deref(), all, yes, dry_run),
        Command::Sync {
            messages,
            edit,
            yes,
            remote,
            dry_run,
        } => {
            let opts = crate::sync::Opts {
                messages,
                edit,
                remote,
            };
            return cmds::sync_cmd(&store, opts, yes, dry_run);
        }
        Command::Undo { dry_run, list } => {
            return if list {
                cmds::undo_list(&store)
            } else {
                cmds::undo_cmd(&store, dry_run)
            };
        }
        Command::Archive { action } => {
            return match action {
                ArchiveCmd::Export {
                    file,
                    force,
                    dry_run,
                } => cmds::archive_export(&store, &file, force, dry_run),
                ArchiveCmd::Import { file, dry_run } => {
                    cmds::archive_import(&store, &file, dry_run)
                }
            };
        }
        Command::Snapshot { action } => {
            return match action.unwrap_or(SnapshotCmd::List { path: None }) {
                SnapshotCmd::List { path } => cmds::snapshot_list(&store, path.as_deref()),
                SnapshotCmd::Restore { id, paths, dry_run } => {
                    cmds::snapshot_restore(&store, &id, &paths, dry_run)
                }
            };
        }
        Command::Ls { path, all } => return cmds::ls_cmd(&store, path.as_deref(), all),
        Command::Approve { ids, dry_run } => {
            return cmds::approve_cmd(&store, &ids, dry_run);
        }
        Command::Activity { count, actor } => {
            return cmds::activity_cmd(&store, count, actor.as_deref());
        }
        Command::Completions { shell, dir } => {
            return cmds::completions_cmd(shell, dir.as_deref());
        }
        Command::Man { dir } => return cmds::man_cmd(dir.as_deref()),
        Command::Skill { install, force } => {
            return cmds::skill_cmd(install.as_deref(), force);
        }
        Command::Tui => {
            if store.is_initialised() || store.dirs.repo_elsewhere().is_some() {
                cmds::require_initialised(&store)?;
            }
            tui::run(store)?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Use `--name` when given; otherwise prompt on a terminal, or fail. With
/// `dry_run` nothing is prompted: no name stays `None`.
fn resolve_name(
    store: &Store,
    given: Option<String>,
    taken: &[String],
    dry_run: bool,
) -> Result<Option<String>> {
    if let Some(n) = given {
        machine::validate_name(&n)?;
        return Ok(Some(n));
    }
    if dry_run {
        return Ok(None);
    }
    if !std::io::stdin().is_terminal() {
        return Err(DwError::usage(
            "no machine name given; pass --name <name> (stdin is not a terminal)",
        )
        .into());
    }
    prompt_name(store, taken).map(Some)
}

fn prompt_name(store: &Store, taken: &[String]) -> Result<String> {
    let suggestion = onboard::suggest_machine_name(store);
    if !taken.is_empty() {
        eprintln!("Machines already registered: {}", taken.join(", "));
    }
    let stdin = std::io::stdin();
    loop {
        eprint!("Name for this machine [{suggestion}]: ");
        std::io::stderr().flush()?;
        let mut line = String::new();
        if stdin.lock().read_line(&mut line)? == 0 {
            return Err(DwError::usage("no machine name given").into());
        }
        let name = match line.trim() {
            "" => suggestion.clone(),
            other => other.to_string(),
        };
        match machine::validate_name(&name) {
            Ok(()) => return Ok(name),
            Err(e) => eprintln!("{e}"),
        }
    }
}

/// What `dw clone` adds to the registration report.
struct Cloned<'a> {
    shared: &'a std::result::Result<(), String>,
    incoming: &'a crate::changes::Applied,
    /// Files that need the vault, which stayed locked.
    vault_locked: &'a [String],
}

fn report_registration(
    store: &Store,
    reg: &repo::Registration,
    verb: &str,
    cloned: Option<Cloned<'_>>,
    print_next: bool,
) -> Result<()> {
    let json = crate::cmds::json();
    let shared = cloned.as_ref().map(|c| c.shared);
    let incoming = cloned.as_ref().map(|c| c.incoming);
    let vault_locked = cloned.as_ref().map_or(&[][..], |c| c.vault_locked);
    let next = match incoming {
        _ if !vault_locked.is_empty() => {
            Some(crate::next::Step::new(store, "dw vault unlock", true))
        }
        None => Some(crate::next::first_track(store)),
        Some(a) if !a.applied.is_empty() => Some(crate::next::Step::new(store, "dw sync", false)),
        Some(_) => None,
    };
    if json {
        let mut out = json!({
            "repository": store.repo(),
            "machine": reg.machine,
            "registered": reg.created,
            "next": crate::next::Step::json(next.as_ref()),
        });
        if let Some(a) = incoming {
            out["incoming"] = json!(a.applied);
            out["replaced_existing"] = json!(a.replaced_existing);
        }
        if !vault_locked.is_empty() {
            out["vault_locked"] = json!(vault_locked);
        }
        if let Some(shared) = shared {
            out["pushed"] = json!(shared.is_ok());
            if let Err(why) = shared {
                out["push_note"] = json!(why);
                out["hint"] = json!("run dw push to share this machine with the others");
            }
        }
        println!("{}", serde_json::to_string_pretty(&out)?);
    } else {
        println!(
            "{verb} repository at {}",
            crate::paths::tilde(&store.dirs.home, &store.repo())
        );
        println!(
            "{} machine {}",
            if reg.created { "Registered" } else { "Adopted" },
            onboard::describe_machine(&reg.machine)
        );
        match shared {
            Some(Ok(())) => println!("Pushed the machine registration to origin"),
            Some(Err(why)) => {
                println!("Registration not pushed ({why})");
                println!("run dw push to share this machine with the others");
            }
            None => {}
        }
        if let Some(a) = incoming.filter(|a| !a.applied.is_empty()) {
            let replaced = match a.replaced_existing.len() {
                0 => String::new(),
                1 => " (1 replaces an existing file)".into(),
                n => format!(" ({n} replace existing files)"),
            };
            println!("{} incoming file(s){replaced}", a.applied.len());
        }
        if !vault_locked.is_empty() {
            let one = vault_locked.len() == 1;
            println!(
                "{} {} the vault, which is locked: after unlocking, `dw sync` applies {}",
                vault_locked.join(", "),
                if one { "needs" } else { "need" },
                if one { "it" } else { "them" }
            );
        }
        if let Some(n) = next.as_ref().filter(|_| print_next) {
            n.print(store);
        }
    }
    Ok(())
}

fn print_plan(plan: &serde_json::Value, human: &[String]) -> Result<()> {
    let json = crate::cmds::json();
    if json {
        println!("{}", serde_json::to_string_pretty(plan)?);
    } else {
        println!("Dry run: nothing was changed. Would:");
        for line in human {
            println!("  - {line}");
        }
    }
    Ok(())
}

/// Which of the onboarding questions `dw init` may ask in a terminal.
struct InitQuestions {
    vault: bool,
    remote: bool,
}

fn cmd_init(
    store: &Store,
    name: Option<String>,
    branch: &str,
    dry_run: bool,
    ask: InitQuestions,
) -> Result<()> {
    let json = crate::cmds::json();
    if dry_run {
        let human = onboard::create_preview(store, name.as_deref(), branch)?;
        let detected = machine::detect()?;
        let machine = name.as_deref().map(|n| detected.clone().into_machine(n));
        let plan = json!({
            "dry_run": true,
            "command": "init",
            "repository": store.repo(),
            "branch": branch,
            "files": repo::layout_paths(),
            "commits": ["Initialise Dotwarden repository", "Register machine"],
            "machine": machine,
            "machine_name": if machine.is_none() { json!("prompted for") } else { json!(null) },
            "writes": [store.dirs.chezmoi_config(), store.dirs.machine_toml()],
        });
        return print_plan(&plan, &human);
    }
    let name = name.expect("a name is always resolved outside dry runs");
    let reg = onboard::create(store, &name, branch)?;
    let interactive = !json
        && crate::changes::agent(store).is_none()
        && std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal();
    let asking = interactive && (ask.vault || ask.remote);
    report_registration(store, &reg, "Initialised", None, !asking)?;
    if !asking {
        return Ok(());
    }
    if ask.vault {
        init_vault(store)?;
    }
    if ask.remote {
        init_remote(store)?;
    }
    crate::next::first_track(store).print(store);
    Ok(())
}

/// One line from the terminal; `None` when the input ended.
fn read_answer(prompt: &str) -> Result<Option<String>> {
    print!("{prompt}");
    std::io::stdout().flush()?;
    let mut line = String::new();
    if std::io::stdin().lock().read_line(&mut line)? == 0 {
        println!();
        return Ok(None);
    }
    Ok(Some(line.trim().to_string()))
}

fn yes(answer: Option<&str>) -> bool {
    matches!(answer, Some("" | "y" | "Y" | "yes"))
}

/// `dw init`'s vault question: the `dw vault init` flow, writing nothing until
/// the recovery code is confirmed. A failure is reported and the init goes on.
fn init_vault(store: &Store) -> Result<()> {
    println!();
    let answer = read_answer("Set a vault passphrase now? [Y/n] ")?;
    if !yes(answer.as_deref()) {
        println!("No vault created; run `dw vault init` when you need one.");
        return Ok(());
    }
    let made = (|| -> Result<bool> {
        onboard::vault_preview(store)?
            .iter()
            .for_each(|l| println!("{l}"));
        let pass = crate::vault::read_secret(
            store,
            crate::vault::Prompt::NewPassphrase,
            "New vault passphrase",
        )?;
        crate::vault::check_new_passphrase(&pass, None)?;
        let repeated = crate::vault::read_secret(
            store,
            crate::vault::Prompt::NewPassphrase,
            "Repeat the passphrase",
        )?;
        let new = onboard::vault_prepare(store, &pass, &repeated)?;
        println!("Recovery code (shown once; store it somewhere safe, offline):");
        println!("  {}", new.code);
        if !vault_cmds::confirm_saved()? {
            return Ok(false);
        }
        onboard::vault_write(store, new)?;
        Ok(true)
    })();
    match made {
        Ok(true) => println!("Vault created and unlocked; its files are staged."),
        Ok(false) => println!(
            "The recovery code was not confirmed, so no vault was created; run `dw vault init` later."
        ),
        Err(e) => println!(
            "No vault created ({}); run `dw vault init` later.",
            format!("{e:#}").replace('\n', " ")
        ),
    }
    Ok(())
}

/// `dw init`'s remote question: `gh repo create` when gh is signed in, else
/// (or when it fails) an SSH URL. An empty answer skips the remote.
fn init_remote(store: &Store) -> Result<()> {
    println!();
    if onboard::gh_status(store) == onboard::Gh::Ready {
        let name = onboard::GH_DEFAULT_NAME;
        println!("gh is signed in, so a private GitHub repository can hold the backup.");
        let answer = read_answer(&format!(
            "Run `gh repo create {name} --private`? [Y/n, or another name] "
        ))?;
        let name = match answer.as_deref() {
            None => return skip_remote(),
            Some(a) if yes(Some(a)) => Some(name.to_string()),
            Some("n" | "N" | "no") => None,
            Some(other) => Some(other.to_string()),
        };
        if let Some(name) = name {
            match onboard::gh_create(store, &name) {
                Ok(url) => {
                    println!("Created the private GitHub repository {name}: {url}");
                    let answer = read_answer(&format!("Add {url} as remote origin? [Y/n] "))?;
                    if !yes(answer.as_deref()) {
                        println!("{}", onboard::remote_declined(&url));
                        return Ok(());
                    }
                    if add_remote_reporting(store, &url) {
                        return Ok(());
                    }
                }
                Err(e) => println!("{}", format!("{e:#}").replace('\n', " ")),
            }
        }
    }
    loop {
        let answer = read_answer(&format!(
            "Remote for backups: an SSH URL such as {} (Enter skips): ",
            onboard::REMOTE_EXAMPLE
        ))?;
        let url = match answer.as_deref() {
            None | Some("") => return skip_remote(),
            Some(u) => u.to_string(),
        };
        if add_remote_reporting(store, &url) {
            return Ok(());
        }
    }
}

fn skip_remote() -> Result<()> {
    println!("No remote added; add one later with `dw remote add origin URL`.");
    Ok(())
}

/// Add remote origin; true when it was added (errors are printed).
fn add_remote_reporting(store: &Store, url: &str) -> bool {
    let added = onboard::remote_preview(store, &onboard::RemoteChoice::Url(url.into()))
        .and_then(|_| onboard::remote_add(store, url, Some(&remote::ask_tty)));
    match added {
        Ok(warning) => {
            println!("Added remote origin ({url})");
            if let Some(w) = warning {
                println!("warning: {w}");
            }
            true
        }
        Err(e) => {
            println!("error: {}", format!("{e:#}").replace('\n', " "));
            false
        }
    }
}

fn cmd_clone(
    store: &Store,
    url: &str,
    name: Option<String>,
    adopt: bool,
    dry_run: bool,
) -> Result<ExitCode> {
    let json = crate::cmds::json();
    if let Some(n) = &name {
        machine::validate_name(n)?;
    } else if !dry_run && !std::io::stdin().is_terminal() {
        return Err(DwError::usage(
            "no machine name given; pass --name <name> (stdin is not a terminal)",
        )
        .into());
    }
    if dry_run {
        let human = onboard::clone_preview(store, url, name.as_deref(), adopt)?;
        let detected = machine::detect()?;
        let machine = name.as_deref().map(|n| detected.clone().into_machine(n));
        let plan = json!({
            "dry_run": true,
            "command": "clone",
            "url": url,
            "repository": store.repo(),
            "adopt": adopt,
            "machine": machine,
            "machine_name": if machine.is_none() { json!("prompted for") } else { json!(null) },
            "commits": ["Register machine"],
            "writes": [store.dirs.chezmoi_config(), store.dirs.machine_toml()],
            "note": "the registry of the remote is only known after cloning, so name conflicts are not checked",
        });
        print_plan(&plan, &human)?;
        return Ok(ExitCode::SUCCESS);
    }
    let (reg, shared) = onboard::clone(
        store,
        url,
        |taken| match name {
            Some(n) => Ok(n),
            None => Ok(resolve_name(store, None, taken, false)?.expect("prompted")),
        },
        adopt,
        Some(&remote::ask_tty),
    )?;
    // A vault: in a terminal ask for its passphrase as sync does, so the files
    // that need it are Incoming like the others (spec §10, Clone).
    let tty = !json && std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let mut locked = vault_locked_files(store);
    if tty && crate::changes::agent(store).is_none() && !locked.is_empty() {
        println!(
            "{} {} the vault, which is locked.",
            locked.join(", "),
            if locked.len() == 1 { "needs" } else { "need" }
        );
        if cmds::unlock_in_terminal(store) {
            locked = vault_locked_files(store);
        }
    }
    let incoming =
        onboard::incoming_summary(store).unwrap_or_else(|_| crate::changes::Applied::default());
    report_registration(
        store,
        &reg,
        "Cloned",
        Some(Cloned {
            shared: &shared,
            incoming: &incoming,
            vault_locked: &locked,
        }),
        true,
    )?;
    Ok(ExitCode::from(if locked.is_empty() {
        0
    } else {
        error::Kind::VaultLocked.code()
    }))
}

/// HOME paths (`~/x`) that need the vault while it is locked.
fn vault_locked_files(store: &Store) -> Vec<String> {
    crate::values::locked_files(store)
        .unwrap_or_default()
        .iter()
        .map(|p| format!("~/{p}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn walk(cmd: &clap::Command, path: String, problems: &mut Vec<String>) {
        for arg in cmd.get_arguments() {
            if arg.get_help().is_none() && arg.get_id() != "help" && arg.get_id() != "version" {
                problems.push(format!(
                    "{path}: argument `{}` has no help text",
                    arg.get_id()
                ));
            }
        }
        for sub in cmd.get_subcommands().filter(|s| s.get_name() != "help") {
            let p = format!("{path} {}", sub.get_name());
            if sub.get_about().is_none() {
                problems.push(format!("{p}: no description"));
            }
            walk(sub, p, problems);
        }
    }

    #[test]
    fn every_command_flag_and_argument_has_help_text() {
        let mut problems = Vec::new();
        walk(&Cli::command(), "dotwarden".into(), &mut problems);
        assert!(problems.is_empty(), "{problems:#?}");
    }

    #[test]
    fn help_shows_the_group_headings_and_every_command_exactly_once() {
        let help = command().render_long_help().to_string();
        for (heading, _) in GROUPS {
            assert!(
                help.contains(&format!("\n{heading}:\n")),
                "{heading}\n{help}"
            );
        }
        let listed = |name: &str| {
            help.lines()
                .filter(|l| l.starts_with("  ") && l.split_whitespace().next() == Some(name))
                .count()
        };
        let mut names: Vec<String> = Cli::command()
            .get_subcommands()
            .filter(|s| !s.is_hide_set())
            .map(|s| s.get_name().to_string())
            .collect();
        names.push("help".into());
        for name in &names {
            assert_eq!(
                listed(name),
                1,
                "`{name}` must be in exactly one group\n{help}"
            );
        }
        for (_, grouped) in GROUPS {
            for name in *grouped {
                assert!(
                    names.contains(&name.to_string()),
                    "`{name}` is not a command"
                );
            }
        }
    }

    #[test]
    fn json_is_accepted_after_the_subcommand() {
        let cli = Cli::try_parse_from(["dw", "status", "--json"]).unwrap();
        assert!(cli.json);
    }
}
