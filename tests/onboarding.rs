//! Onboarding (T19): `dw init`'s vault and remote questions in a terminal with
//! a fake `gh`, and the step module the TUI calls, without a terminal.

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use common::TestEnv;
use dotwarden::onboard::{self, RemoteChoice, Start, Step};

const SSH_URL: &str = "git@github.com:you/dotfiles.git";

/// A fake `gh` first on `PATH`, signed in. It records its arguments in the
/// returned log; `repo create` fails with gh's message when `create_fails`.
fn fake_gh(t: &mut TestEnv, create_fails: bool) -> PathBuf {
    let bin = t.root.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let log = t.root.path().join("gh.log");
    let create = if create_fails {
        "echo 'GraphQL: Name already exists on this account (createRepository)' >&2; exit 1"
    } else {
        "echo https://github.com/you/$3; exit 0"
    };
    let script = format!(
        "#!/bin/sh\necho \"$*\" >> {log}\ncase \"$1 $2\" in\n\
         'auth status') exit 0 ;;\n\
         'repo create') {create} ;;\n\
         'repo view') echo '{{\"sshUrl\":\"{SSH_URL}\"}}'; exit 0 ;;\n\
         esac\nexit 2\n",
        log = log.display()
    );
    fs::write(bin.join("gh"), script).unwrap();
    fs::set_permissions(bin.join("gh"), fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        t.env[std::ffi::OsStr::new("PATH")].to_string_lossy()
    );
    t.set("PATH", path);
    not_public(t);
    log
}

/// `PATH` without any directory holding a `gh`.
fn without_gh(t: &mut TestEnv) {
    let path = t.env[std::ffi::OsStr::new("PATH")].clone();
    let kept: Vec<PathBuf> = std::env::split_paths(&path)
        .filter(|d| !d.join("gh").exists())
        .collect();
    t.set("PATH", std::env::join_paths(kept).unwrap());
}

/// The visibility probe answers "not public" without the network.
fn not_public(t: &mut TestEnv) {
    let probe = t.root.path().join("probe.sh");
    fs::write(&probe, "#!/bin/sh\nexit 1\n").unwrap();
    fs::set_permissions(&probe, fs::Permissions::from_mode(0o755)).unwrap();
    t.set("DOTWARDEN_VISIBILITY_PROBE", probe);
}

fn with_vault_answers(t: &mut TestEnv) {
    t.set("DOTWARDEN_TEST_WORK_FACTOR", "4");
    t.set("DOTWARDEN_TEST_NEW_PASSPHRASE", "correct horse battery");
}

fn origin(t: &TestEnv) -> Option<String> {
    let mut c = t.store().git_command(&t.dirs().repo());
    c.args(["config", "--get", "remote.origin.url"]);
    let o = c.output().unwrap();
    o.status
        .success()
        .then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

fn has_vault(t: &TestEnv) -> bool {
    t.dw_json(&["vault", "status"])["exists"] == true
}

fn bare_remote(t: &TestEnv) -> PathBuf {
    let p = t.root.path().join("remote.git");
    t.git(&t.home, &["init", "--bare", "--quiet", p.to_str().unwrap()]);
    p
}

#[test]
fn init_yes_to_both_questions_leaves_a_vault_and_the_gh_remote() {
    let mut t = TestEnv::new();
    with_vault_answers(&mut t);
    let log = fake_gh(&mut t, false);
    let (code, out) = t.dw_tty(&["init", "--name", "mac"], "y\nI saved it\ny\ny\n");
    assert_eq!(code, 0, "{out}");
    assert!(has_vault(&t), "{out}");
    assert_eq!(origin(&t).as_deref(), Some(SSH_URL), "{out}");
    let calls = fs::read_to_string(&log).unwrap();
    assert!(
        calls.lines().any(|l| l == "repo create dotfiles --private"),
        "{calls}"
    );
    assert!(out.contains("next: dw track ~/.gitconfig"), "{out}");
    assert!(!out.contains("next: dw remote add"), "{out}");
    assert!(out.contains("Initialised repository at ~/"), "{out}");
    assert!(
        !out.contains(&format!("repository at {}", t.dirs().repo().display())),
        "{out}"
    );
}

#[test]
fn declining_to_add_the_gh_repository_leaves_no_remote_and_says_how_to_add_it() {
    let mut t = TestEnv::new();
    let log = fake_gh(&mut t, false);
    let (code, out) = t.dw_tty(&["init", "--name", "mac", "--no-vault"], "y\nn\n");
    assert_eq!(code, 0, "{out}");
    assert_eq!(origin(&t), None, "{out}");
    let calls = fs::read_to_string(&log).unwrap();
    assert!(calls.lines().any(|l| l == "repo create dotfiles --private"));
    assert!(
        out.contains(&format!("exists on GitHub at {SSH_URL}")),
        "{out}"
    );
    assert!(
        out.contains(&format!("`dw remote add origin {SSH_URL}`")),
        "{out}"
    );
}

#[test]
fn creating_with_gh_and_adding_the_remote_are_two_questions() {
    let mut t = TestEnv::new();
    fake_gh(&mut t, false);
    let (code, out) = t.dw_tty(&["init", "--name", "mac", "--no-vault"], "y\n\n");
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("Run `gh repo create dotfiles --private`? [Y/n"),
        "{out}"
    );
    assert!(
        out.contains(&format!("Add {SSH_URL} as remote origin? [Y/n]")),
        "{out}"
    );
    assert_eq!(origin(&t).as_deref(), Some(SSH_URL), "{out}");
}

#[test]
fn init_without_gh_asks_for_a_url_with_an_example_and_enter_skips() {
    let mut t = TestEnv::new();
    without_gh(&mut t);
    let (code, out) = t.dw_tty(&["init", "--name", "mac", "--no-vault"], "\n");
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("an SSH URL such as git@github.com:you/dotfiles.git"),
        "{out}"
    );
    assert_eq!(origin(&t), None, "{out}");
}

#[test]
fn init_with_no_vault_and_no_remote_asks_nothing() {
    let mut t = TestEnv::new();
    let log = fake_gh(&mut t, false);
    let (code, out) = t.dw_tty(&["init", "--name", "mac", "--no-vault", "--no-remote"], "");
    assert_eq!(code, 0, "{out}");
    assert!(!out.contains("[Y/n"), "{out}");
    assert!(!out.contains("Remote for backups"), "{out}");
    assert!(!log.exists(), "gh was not run");
}

#[test]
fn init_without_a_terminal_or_as_an_agent_asks_nothing() {
    let mut t = TestEnv::new();
    let log = fake_gh(&mut t, false);
    let out = t.dw_ok(&["init", "--name", "mac"]);
    assert!(!out.contains("[Y/n"), "{out}");
    assert!(out.contains("next: dw track"), "{out}");

    let mut a = TestEnv::new();
    fake_gh(&mut a, false);
    a.set("DOTWARDEN_AGENT", "fable");
    let (code, out) = a.dw_tty(&["init", "--name", "mac"], "");
    assert_eq!(code, 0, "{out}");
    assert!(!out.contains("[Y/n"), "{out}");
    assert!(!log.exists(), "gh was not run");
}

#[test]
fn declining_the_vault_question_writes_no_vault() {
    let mut t = TestEnv::new();
    with_vault_answers(&mut t);
    let (code, out) = t.dw_tty(&["init", "--name", "mac", "--no-remote"], "n\n");
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Set a vault passphrase now? [Y/n]"), "{out}");
    assert!(!has_vault(&t), "{out}");
    assert!(!t.dirs().repo().join("vault").exists(), "{out}");
}

#[test]
fn a_failing_gh_repo_create_falls_back_to_the_url_question() {
    let mut t = TestEnv::new();
    fake_gh(&mut t, true);
    let remote = bare_remote(&t);
    let (code, out) = t.dw_tty(
        &["init", "--name", "mac", "--no-vault"],
        &format!("y\n{}\n", remote.display()),
    );
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("gh repo create failed: GraphQL: Name already exists"),
        "{out}"
    );
    assert!(out.contains("Remote for backups"), "{out}");
    assert_eq!(origin(&t), Some(remote.display().to_string()), "{out}");
}

// ---- the step module, without a terminal --------------------------------------

const TOKEN: &str = "gho_16C7e42F292c6912E7710c838347Ae178B4a";

/// HOME with an old bare repository `~/.cfg` listing `.zshrc` and a gh folder
/// whose `hosts.yml` holds a token.
fn old_bare(t: &TestEnv) {
    for (rel, body) in [
        (".zshrc", "export EDITOR=nvim\n".to_string()),
        (
            ".config/gh/hosts.yml",
            format!("github.com:\n    oauth_token: {TOKEN}\n    user: someone\n"),
        ),
        (".config/gh/config.yml", "editor: nvim\n".into()),
    ] {
        let p = t.home.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, body).unwrap();
    }
    let bare = t.home.join(".cfg");
    t.git(
        &t.home,
        &["init", "--bare", "--quiet", bare.to_str().unwrap()],
    );
    let git_dir = format!("--git-dir={}", bare.display());
    let work_tree = format!("--work-tree={}", t.home.display());
    t.git(
        &t.home,
        &[
            &git_dir,
            &work_tree,
            "add",
            ".zshrc",
            ".config/gh/hosts.yml",
            ".config/gh/config.yml",
        ],
    );
    // No detached auto-maintenance that could write after the commit returns.
    t.git(
        &t.home,
        &[
            "-c",
            "maintenance.auto=false",
            "-c",
            "gc.auto=0",
            &git_dir,
            &work_tree,
            "commit",
            "--quiet",
            "-m",
            "old",
        ],
    );
}

#[test]
fn the_import_path_creates_the_vault_before_the_preview_so_secrets_move_into_it() {
    let mut t = TestEnv::new();
    with_vault_answers(&mut t);
    old_bare(&t);
    let store = t.store();
    assert_eq!(
        onboard::steps(Start::Import),
        [
            Step::Source,
            Step::Machine,
            Step::Vault,
            Step::Import,
            Step::Remote
        ]
    );
    let dir = onboard::import_default_dir(&store);
    assert_eq!(dir, "~/.cfg");
    let mut skipped = Vec::new();
    for step in onboard::steps(Start::Import) {
        match step {
            Step::Source => onboard::import_check_source(&store, &dir).unwrap(),
            Step::Machine => {
                onboard::create(&store, "mac", "main").unwrap();
            }
            Step::Vault => {
                let pass = "correct horse battery";
                let new = onboard::vault_prepare(&store, pass, pass).unwrap();
                onboard::vault_write(&store, new).unwrap();
            }
            Step::Import => {
                let plan = onboard::import_preview(&store, &dir).unwrap();
                skipped = plan
                    .planned
                    .skipped
                    .iter()
                    .map(|s| s.path.clone())
                    .collect();
                onboard::import_run(&store, &plan).unwrap();
            }
            Step::Remote => {
                let remote = bare_remote(&t);
                onboard::remote_add(&store, remote.to_str().unwrap(), None).unwrap();
            }
            other => panic!("unexpected step {other:?}"),
        }
    }
    assert!(
        !skipped.iter().any(|p| p.contains("hosts.yml")),
        "the flagged file moved into the vault instead of being skipped: {skipped:?}"
    );
    let tracked = t.dw_ok(&["ls", ".config/gh"]);
    assert!(tracked.contains("hosts.yml"), "{tracked}");
    assert!(origin(&t).is_some());
}

#[test]
fn every_step_preview_writes_nothing() {
    let mut t = TestEnv::new();
    with_vault_answers(&mut t);
    old_bare(&t);
    fs::write(t.home.join(".vimrc"), "set nu\n").unwrap();
    let store = t.store();
    let root = t.root.path().to_path_buf();

    let before = common::snapshot(&root);
    onboard::create_preview(&store, Some("mac"), "main").unwrap();
    onboard::clone_preview(&store, "file:///nowhere.git", Some("mac"), false).unwrap();
    onboard::import_check_source(&store, "~/.cfg").unwrap();
    assert_eq!(common::snapshot(&root), before, "before the repository");

    onboard::create(&store, "mac", "main").unwrap();
    let before = common::snapshot(&root);
    onboard::vault_preview(&store).unwrap();
    let pass = "correct horse battery";
    let _in_memory = onboard::vault_prepare(&store, pass, pass).unwrap();
    onboard::remote_preview(&store, &RemoteChoice::Gh("dotfiles".into())).unwrap();
    onboard::remote_preview(&store, &RemoteChoice::Url(SSH_URL.into())).unwrap();
    let suggested = onboard::track_suggestions(&store);
    assert!(suggested.contains(&"~/.vimrc".to_string()), "{suggested:?}");
    let planned = onboard::track_preview(&store, &suggested).unwrap();
    assert!(!planned.items.is_empty());
    let plan = onboard::import_preview(&store, "~/.cfg").unwrap();
    assert!(!plan.planned.items.is_empty());
    assert_eq!(common::snapshot(&root), before, "after the repository");
}
