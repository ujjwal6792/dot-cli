//! Remotes, fetch, pull, apply and push with real git and chezmoi, local bare
//! remotes and a fake visibility probe (no network).

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use common::TestEnv;

struct Run {
    code: i32,
    out: String,
    err: String,
}

fn run_with(t: &TestEnv, agent: bool, args: &[&str]) -> Run {
    let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_dotwarden"));
    c.args(args)
        .env_clear()
        .envs(&t.env)
        .current_dir(&t.home)
        .stdin(std::process::Stdio::null());
    if agent {
        c.env("DOTWARDEN_AGENT", "claude");
    }
    let o = c.output().unwrap();
    Run {
        code: o.status.code().unwrap(),
        out: String::from_utf8_lossy(&o.stdout).into_owned(),
        err: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

fn dw(t: &TestEnv, args: &[&str]) -> Run {
    run_with(t, false, args)
}

fn write(t: &TestEnv, rel: &str, content: &str) {
    fs::write(t.home.join(rel), content).unwrap();
}

fn read(t: &TestEnv, rel: &str) -> String {
    fs::read_to_string(t.home.join(rel)).unwrap()
}

fn repo(t: &TestEnv) -> PathBuf {
    t.dirs().repo()
}

fn bare(t: &TestEnv, name: &str) -> PathBuf {
    let p = t.root.path().join(name);
    t.git(
        &t.home,
        &[
            "init",
            "--bare",
            "--quiet",
            "--initial-branch=main",
            p.to_str().unwrap(),
        ],
    );
    p
}

/// A probe script that logs the URL it was asked about and exits with `code`.
fn fake_probe(t: &mut TestEnv, code: i32) -> PathBuf {
    let log = t.root.path().join("probe.log");
    let script = t.root.path().join("probe.sh");
    fs::write(
        &script,
        format!("#!/bin/sh\necho \"$1\" >> {}\nexit {code}\n", log.display()),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    t.set("DOTWARDEN_VISIBILITY_PROBE", script);
    log
}

/// Machine A with `.a` and `.b` tracked, committed and pushed to a new bare remote.
fn machine_a() -> (TestEnv, PathBuf) {
    let a = TestEnv::new();
    a.dw_ok(&["init", "--name", "alpha"]);
    write(&a, ".a", "one\n");
    write(&a, ".b", "bee\n");
    a.dw_ok(&["track", ".a", ".b", "--apply"]);
    a.dw_ok(&["commit", "-m", "base"]);
    let remote = bare(&a, "remote.git");
    a.dw_ok(&["remote", "add", "origin", remote.to_str().unwrap(), "--yes"]);
    a.dw_ok(&["push", "--yes"]);
    (a, remote)
}

/// Machine B cloned from `remote`, registered, pushed (so histories stay linear)
/// and applied once.
fn machine_b(remote: &std::path::Path) -> TestEnv {
    let b = TestEnv::new();
    b.dw_ok(&["clone", remote.to_str().unwrap(), "--name", "beta"]);
    b.dw_ok(&["push", "--yes"]);
    b.dw_ok(&["apply", "--all"]);
    b
}

fn incoming(t: &TestEnv) -> Vec<String> {
    states(t, "incoming")
}

fn states(t: &TestEnv, state: &str) -> Vec<String> {
    t.dw_json(&["status"])["changes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["state"] == state)
        .map(|c| c["path"].as_str().unwrap().to_string())
        .collect()
}

fn edit_commit_push(t: &TestEnv, rel: &str, content: &str) {
    t.dw_ok(&["pull"]);
    write(t, rel, content);
    t.dw_ok(&["stage", rel]);
    t.dw_ok(&["commit", "-m", "edit"]);
    t.dw_ok(&["push", "--yes"]);
}

fn remotes(t: &TestEnv) -> Vec<String> {
    t.dw_json(&["remote", "list"])["remotes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["name"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn remotes_are_added_listed_and_removed() {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    let b = bare(&t, "r.git");
    t.dw_ok(&["remote", "add", "origin", b.to_str().unwrap(), "--yes"]);
    let v = t.dw_json(&["remote", "list"]);
    assert_eq!(v["remotes"][0]["visibility"], "local");
    let again = dw(&t, &["remote", "add", "origin", "/elsewhere", "--yes"]);
    assert_eq!(again.code, 1, "{}", again.err);
    t.dw_ok(&["remote", "remove", "origin", "--yes"]);
    assert!(remotes(&t).is_empty());
}

#[test]
fn a_local_remote_is_written_strictly_and_must_be_a_git_repository() {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    let r = dw(&t, &["remote", "add", "origin", "nonsense", "--yes"]);
    assert_eq!(r.code, 2, "{}{}", r.out, r.err);
    assert!(
        r.err.contains("neither a URL nor a local path"),
        "{}",
        r.err
    );
    let empty = t.root.path().join("not-a-repo");
    fs::create_dir(&empty).unwrap();
    let r = dw(
        &t,
        &["remote", "add", "origin", empty.to_str().unwrap(), "--yes"],
    );
    assert_eq!(r.code, 2, "{}", r.err);
    assert!(r.err.contains("is not a git repository"), "{}", r.err);
    assert!(remotes(&t).is_empty());
}

#[test]
fn a_dot_slash_remote_is_where_the_command_runs_and_stored_absolute() {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    let b = bare(&t, "r.git");
    fs::rename(&b, t.home.join("r.git")).unwrap();
    // A queued request carries the absolute path, so approving it elsewhere adds the same remote.
    let queued = run_with(&t, true, &["remote", "add", "q", "./r.git", "--yes"]);
    assert_eq!(queued.code, 3, "{}{}", queued.out, queued.err);
    let want = format!("{}/r.git", t.home.display());
    let items = t.dw_json(&["pending", "list"]);
    assert!(
        items["items"][0]["summary"]
            .as_str()
            .unwrap()
            .contains(&want),
        "{items}"
    );
    let r = dw(&t, &["remote", "add", "origin", "./r.git", "--yes"]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let list = t.dw_json(&["remote", "list"]);
    let urls: Vec<&str> = list["remotes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["url"].as_str().unwrap())
        .collect();
    assert_eq!(urls, [want.as_str()]);
}

#[test]
fn a_rejected_push_keeps_its_fetch_first_line_and_not_the_command_line() {
    let (a, remote) = machine_a();
    let b = machine_b(&remote);
    edit_commit_push(&b, ".a", "from b\n");
    write(&a, ".b", "from a\n");
    a.dw_ok(&["stage", ".b"]);
    a.dw_ok(&["commit", "-m", "from a"]);
    let r = dw(&a, &["push", "--yes"]);
    assert_eq!(r.code, 1, "{}{}", r.out, r.err);
    assert!(r.err.contains("(fetch first)"), "{}", r.err);
    assert!(r.err.contains("git push failed"), "{}", r.err);
    assert!(!r.err.contains("--quiet"), "{}", r.err);
}

#[test]
fn a_remote_under_the_home_directory_is_stored_with_its_path() {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    let b = bare(&t, "r.git");
    fs::rename(&b, t.home.join("r.git")).unwrap();
    t.dw_ok(&["remote", "add", "origin", "~/r.git", "--yes"]);
    let url = t.dw_json(&["remote", "list"])["remotes"][0]["url"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(url, format!("{}/r.git", t.home.display()));
}

#[test]
fn a_public_remote_is_refused_and_the_probe_gets_the_https_url() {
    let mut t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    let log = fake_probe(&mut t, 0);
    let r = dw(
        &t,
        &[
            "remote",
            "add",
            "origin",
            "git@github.com:me/dots.git",
            "--yes",
        ],
    );
    assert_eq!(r.code, 6, "{}{}", r.out, r.err);
    assert!(r.err.contains("public"), "{}", r.err);
    assert!(remotes(&t).is_empty());
    assert_eq!(
        fs::read_to_string(log).unwrap().trim(),
        "https://github.com/me/dots.git"
    );
}

#[test]
fn an_https_remote_warns_only_when_no_credential_helper_applies() {
    let mut t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    fake_probe(&mut t, 1);
    let url = "https://github.com/me/dots.git";
    let out = t.dw_ok(&["remote", "add", "origin", url, "--yes"]);
    assert!(out.contains("no git credential helper"), "{out}");
    assert!(
        t.dw_ok(&["doctor"])
            .contains("no credential helper applies")
    );

    let cfg = t.home.join(".gitconfig");
    let mut text = fs::read_to_string(&cfg).unwrap_or_default();
    text.push_str(
        "[credential \"https://github.com\"]\n\thelper =\n\thelper = !gh auth git-credential\n",
    );
    fs::write(&cfg, text).unwrap();
    let out = t.dw_ok(&[
        "remote",
        "add",
        "two",
        "https://github.com/me/other.git",
        "--yes",
    ]);
    assert!(!out.contains("credential helper"), "{out}");
    assert!(
        t.dw_ok(&["doctor"])
            .contains("a credential helper from the global git config applies")
    );
}

#[test]
fn a_private_known_host_is_added_and_an_unreachable_one_only_warns() {
    let mut t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    fake_probe(&mut t, 1);
    t.dw_ok(&["remote", "add", "one", "git@gitlab.com:me/a.git", "--yes"]);
    fake_probe(&mut t, 2);
    let out = t.dw_ok(&["remote", "add", "two", "git@gitlab.com:me/b.git", "--yes"]);
    assert!(out.contains("warning") && out.contains("skipped"), "{out}");
    assert_eq!(remotes(&t), ["one", "two"]);
}

#[test]
fn an_unverifiable_host_needs_a_human_confirmation_stored_per_url() {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    let url = "git@git.example.org:me/dots.git";
    let r = dw(&t, &["remote", "add", "origin", url, "--yes"]);
    assert_eq!(r.code, 3, "{}{}", r.out, r.err);
    assert!(remotes(&t).is_empty());
    assert_eq!(
        t.dw_json(&["pending", "list"])["items"][0]["kind"],
        "remote_add"
    );

    dotwarden::remote::confirm_private(&t.store(), url).unwrap();
    let out = t.dw_ok(&["remote", "add", "origin", url, "--yes"]);
    assert_eq!(remotes(&t), ["origin"]);
    // The queued request for the same remote is done now, not left stale.
    assert!(out.contains("removed pending #1"), "{out}");
    assert!(
        t.dw_json(&["pending", "list"])["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    // Another repository on the same host is not covered, and the machine name survived.
    let other = dw(
        &t,
        &[
            "remote",
            "add",
            "two",
            "git@git.example.org:me/other.git",
            "--yes",
        ],
    );
    assert_eq!(other.code, 3);
    assert_eq!(
        t.store().local_machine_name().unwrap().as_deref(),
        Some("alpha")
    );
}

#[test]
fn an_agent_cannot_add_remove_or_push_but_a_human_can_approve_the_push() {
    let (a, remote) = machine_a();
    let head = a.git(&repo(&a), &["rev-parse", "HEAD"]);
    write(&a, ".a", "two\n");
    a.dw_ok(&["stage", ".a"]);
    a.dw_ok(&["commit", "-m", "second"]);

    assert_eq!(
        run_with(&a, true, &["remote", "add", "x", "/tmp/x", "--yes"]).code,
        3
    );
    assert_eq!(
        run_with(&a, true, &["remote", "remove", "origin", "--yes"]).code,
        3
    );
    assert_eq!(run_with(&a, true, &["push", "--yes"]).code, 3);
    assert_eq!(remotes(&a), ["origin"]);
    assert_eq!(
        a.git(&remote, &["rev-parse", "main"]),
        head,
        "nothing was pushed"
    );

    let items = a.dw_json(&["pending", "list"]);
    let id = items["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["kind"] == "push")
        .unwrap()["id"]
        .to_string();
    let r = run_with(&a, true, &["pending", "apply", &id, "--yes"]);
    assert_eq!(r.code, 3, "an agent cannot approve its own push");
    a.dw_ok(&["pending", "apply", &id, "--yes"]);
    assert_eq!(
        a.git(&remote, &["rev-parse", "main"]),
        a.git(&repo(&a), &["rev-parse", "HEAD"])
    );
}

#[test]
fn push_refuses_a_public_remote_before_anything_is_sent() {
    let (mut a, remote) = machine_a();
    let spare = bare(&a, "spare.git");
    // A GitHub-looking remote that really lands in `spare`, so a push that got
    // through would be visible there. The probe says it is public.
    let repo_dir = repo(&a);
    a.git(
        &repo_dir,
        &["remote", "add", "pub", "git@github.com:me/dots.git"],
    );
    a.git(
        &repo_dir,
        &[
            "config",
            &format!("url.{}.insteadOf", spare.display()),
            "git@github.com:me/dots.git",
        ],
    );
    fake_probe(&mut a, 0);
    write(&a, ".a", "two\n");
    a.dw_ok(&["stage", ".a"]);
    a.dw_ok(&["commit", "-m", "second"]);
    let before = a.git(&remote, &["rev-parse", "main"]);

    let r = dw(&a, &["push", "--all", "--yes"]);
    assert_eq!(r.code, 6, "{}{}", r.out, r.err);
    assert_eq!(
        a.git(&remote, &["rev-parse", "main"]),
        before,
        "the private remote was spared too"
    );
    assert!(
        std::process::Command::new("ls")
            .arg(spare.join("refs/heads/main"))
            .output()
            .unwrap()
            .status
            .code()
            != Some(0),
        "nothing reached the public remote"
    );
}

#[test]
fn push_with_an_unreachable_probe_warns_and_goes_ahead() {
    let (mut a, remote) = machine_a();
    let repo_dir = repo(&a);
    a.git(
        &repo_dir,
        &["remote", "add", "gh", "git@github.com:me/dots.git"],
    );
    a.git(
        &repo_dir,
        &[
            "config",
            &format!("url.{}.insteadOf", remote.display()),
            "git@github.com:me/dots.git",
        ],
    );
    fake_probe(&mut a, 2);
    write(&a, ".a", "two\n");
    a.dw_ok(&["stage", ".a"]);
    a.dw_ok(&["commit", "-m", "second"]);
    let out = a.dw_ok(&["push", "gh", "--yes"]);
    assert!(out.contains("warning"), "{out}");
    assert_eq!(
        a.git(&remote, &["rev-parse", "main"]),
        a.git(&repo_dir, &["rev-parse", "HEAD"])
    );
}

#[test]
fn fetch_reports_behind_but_changes_neither_home_nor_the_repository() {
    let (a, remote) = machine_a();
    let b = machine_b(&remote);
    edit_commit_push(&a, ".a", "from a\n");

    let head = b.git(&repo(&b), &["rev-parse", "HEAD"]);
    b.dw_ok(&["fetch"]);
    let s = b.dw_json(&["status"]);
    assert_eq!(s["repo"]["behind"], 1);
    assert_eq!(s["repo"]["ahead"], 0);
    assert!(
        incoming(&b).is_empty(),
        "fetch alone brings nothing incoming"
    );
    assert_eq!(b.git(&repo(&b), &["rev-parse", "HEAD"]), head);
    assert_eq!(read(&b, ".a"), "one\n");
}

#[test]
fn a_pull_makes_incoming_and_apply_writes_only_those_files_after_a_snapshot() {
    let (a, remote) = machine_a();
    let b = machine_b(&remote);
    assert!(
        incoming(&b).is_empty(),
        "nothing incoming right after the first apply"
    );
    edit_commit_push(&a, ".a", "from a\n");
    // B has its own unrelated local change.
    write(&b, ".b", "mine\n");

    let p = b.dw_ok(&["pull"]);
    assert!(p.contains("1 incoming"), "{p}");
    assert_eq!(incoming(&b), [".a"]);
    assert_eq!(read(&b, ".a"), "one\n", "pull never writes HOME");

    let dry = b.dw_ok(&["apply", "--all", "--dry-run"]);
    assert!(dry.contains("would apply ~/.a"), "{dry}");
    assert_eq!(read(&b, ".a"), "one\n");

    b.dw_ok(&["apply", "--all"]);
    assert_eq!(read(&b, ".a"), "from a\n");
    assert_eq!(read(&b, ".b"), "mine\n", "only incoming files are written");
    assert!(incoming(&b).is_empty());
    assert_eq!(states(&b, "local"), [".b"]);
    let snaps = b.dw_json(&["snapshot", "list", ".a"]);
    assert_eq!(snaps[0]["reason"], "apply");

    let none = dw(&b, &["apply", ".a"]);
    assert_eq!(none.code, 1);
    assert!(none.err.contains("nothing incoming"), "{}", none.err);
}

#[test]
fn a_file_changed_on_both_machines_is_a_conflict_that_apply_refuses() {
    let (a, remote) = machine_a();
    let b = machine_b(&remote);
    write(&b, ".a", "b edit\n");
    edit_commit_push(&a, ".a", "a edit\n");
    edit_commit_push(&a, ".b", "a bee\n");

    b.dw_ok(&["pull"]);
    assert_eq!(states(&b, "conflict"), [".a"]);
    assert_eq!(incoming(&b), [".b"]);

    let r = dw(&b, &["apply", ".a"]);
    assert_eq!(r.code, 5, "{}{}", r.out, r.err);
    assert_eq!(read(&b, ".a"), "b edit\n");
    let agent = run_with(&b, true, &["apply", ".a"]);
    assert_eq!(agent.code, 5);

    let all = b.dw_ok(&["apply", "--all"]);
    assert!(all.contains("skipped ~/.a: conflict"), "{all}");
    assert_eq!(read(&b, ".a"), "b edit\n");
    assert_eq!(read(&b, ".b"), "a bee\n");
}

#[test]
fn pull_rebases_diverged_non_overlapping_commits_and_pushes() {
    let (a, remote) = machine_a();
    let b = machine_b(&remote);
    write(&b, ".b", "b side\n");
    b.dw_ok(&["stage", ".b"]);
    b.dw_ok(&["commit", "-m", "b local"]);
    edit_commit_push(&a, ".a", "a side\n");
    let head = b.git(&repo(&b), &["rev-parse", "HEAD"]);

    let r = dw(&b, &["pull"]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert_ne!(b.git(&repo(&b), &["rev-parse", "HEAD"]), head);
    assert_eq!(read(&b, ".a"), "one\n");
    let s = b.dw_json(&["status"]);
    assert_eq!(
        (s["repo"]["ahead"].as_u64(), s["repo"]["behind"].as_u64()),
        (Some(1), Some(0))
    );
    b.dw_ok(&["push", "--yes"]);
}

fn diverged_overlap() -> (TestEnv, TestEnv, PathBuf) {
    let (a, remote) = machine_a();
    let b = machine_b(&remote);
    write(&b, ".a", "beta\n");
    b.dw_ok(&["stage", ".a"]);
    b.dw_ok(&["commit", "-m", "beta edit"]);
    edit_commit_push(&a, ".a", "alpha\n");
    (a, b, remote)
}

#[test]
fn overlapping_rebase_aborts_restoring_head_index_worktree_and_home() {
    let (_a, b, _remote) = diverged_overlap();
    let head = b.git(&repo(&b), &["rev-parse", "HEAD"]);
    let tree = b.git(&repo(&b), &["write-tree"]);
    write(&b, ".a", "uncommitted HOME edit\n");
    let before = fs::read(repo(&b).join("home/dot_a")).unwrap();
    let r = dw(&b, &["pull"]);
    assert_eq!(r.code, 5, "{}{}", r.out, r.err);
    assert!(r.err.contains("home/dot_a"));
    assert_eq!(b.git(&repo(&b), &["rev-parse", "HEAD"]), head);
    assert_eq!(b.git(&repo(&b), &["write-tree"]), tree);
    assert_eq!(fs::read(repo(&b).join("home/dot_a")).unwrap(), before);
    assert!(b.git(&repo(&b), &["status", "--porcelain"]).is_empty());
    assert_eq!(read(&b, ".a"), "uncommitted HOME edit\n");
    assert!(!repo(&b).join(".git/rebase-merge").exists());
}

#[test]
fn merge_conflicts_resolve_continue_and_push_without_touching_home() {
    let (_a, b, _remote) = diverged_overlap();
    let r = dw(&b, &["pull", "--merge"]);
    assert_eq!(r.code, 5, "{}{}", r.out, r.err);
    assert_eq!(states(&b, "conflict"), ["home/dot_a"]);
    assert_eq!(dw(&b, &["pull", "--continue"]).code, 5);
    b.dw_ok(&["resolve", ".a", "--take", "incoming"]);
    assert_eq!(read(&b, ".a"), "beta\n");
    // No conflict is left, but the merge is still in progress.
    let status = b.dw_ok(&["status"]);
    assert!(status.contains("dw pull --continue"), "{status}");
    assert!(!status.contains("Nothing tracked"), "{status}");
    b.dw_ok(&["pull", "--continue"]);
    assert_eq!(
        b.git(&repo(&b), &["rev-list", "--parents", "-n1", "HEAD"])
            .split_whitespace()
            .count(),
        3
    );
    assert_eq!(read(&b, ".a"), "beta\n");
    b.dw_ok(&["push", "--yes"]);
}

#[test]
fn abort_restores_even_after_resolving_a_merge_file() {
    let (_a, b, _remote) = diverged_overlap();
    let head = b.git(&repo(&b), &["rev-parse", "HEAD"]);
    let tree = b.git(&repo(&b), &["write-tree"]);
    assert_eq!(dw(&b, &["pull", "--merge"]).code, 5);
    b.dw_ok(&["resolve", "home/dot_a", "--take", "incoming"]);
    b.dw_ok(&["pull", "--abort"]);
    assert_eq!(b.git(&repo(&b), &["rev-parse", "HEAD"]), head);
    assert_eq!(b.git(&repo(&b), &["write-tree"]), tree);
    assert_eq!(
        fs::read_to_string(repo(&b).join("home/dot_a")).unwrap(),
        "beta\n"
    );
    assert_eq!(read(&b, ".a"), "beta\n");
}

#[test]
fn commits_pushed_to_another_remote_are_not_rewritten() {
    let (_a, b, _remote) = diverged_overlap();
    let backup = bare(&b, "backup.git");
    b.dw_ok(&["remote", "add", "backup", backup.to_str().unwrap(), "--yes"]);
    b.dw_ok(&["push", "backup", "--yes"]);
    let head = b.git(&repo(&b), &["rev-parse", "HEAD"]);
    let r = dw(&b, &["pull", "origin"]);
    assert_eq!(r.code, 1);
    assert!(r.err.contains("not rewritten"), "{}", r.err);
    assert_eq!(b.git(&repo(&b), &["rev-parse", "HEAD"]), head);
}

#[test]
fn conflicting_registry_data_remains_visible_and_resolvable() {
    let (a, remote) = machine_a();
    let b = machine_b(&remote);
    a.dw_ok(&["pull"]);
    let path = "home/.chezmoidata/dotwarden.toml";
    for (t, comment) in [(&a, "alpha"), (&b, "beta")] {
        let original = fs::read_to_string(repo(t).join(path)).unwrap();
        fs::write(repo(t).join(path), format!("# {comment}\n{original}")).unwrap();
        t.git(&repo(t), &["add", path]);
        t.git(&repo(t), &["commit", "-m", comment]);
    }
    a.dw_ok(&["push", "--yes"]);
    assert_eq!(dw(&b, &["pull", "--merge"]).code, 5);
    assert_eq!(states(&b, "conflict"), [path]);
    b.dw_ok(&["resolve", path, "--take", "local"]);
    b.dw_ok(&["pull", "--continue"]);
    b.dw_ok(&["push", "--yes"]);
}

#[test]
fn a_committed_line_leaves_the_rest_local_while_a_two_machine_conflict_stays() {
    let (a, remote) = machine_a();
    let b = machine_b(&remote);
    edit_commit_push(&a, ".b", "alpha bee\n");
    write(&b, ".a", "one\nkept\nleft\n");
    b.dw_ok(&["stage", ".a", "--line", "1"]);
    b.dw_ok(&["commit", "-m", "one line"]);
    write(&b, ".b", "beta bee\n");
    b.dw_ok(&["pull"]);
    assert_eq!(states(&b, "local"), [".a"]);
    assert_eq!(states(&b, "conflict"), [".b"]);
    assert!(states(&b, "staged").is_empty());
}

#[test]
fn clean_merge_has_two_parents_and_incoming_files() {
    let (a, remote) = machine_a();
    let b = machine_b(&remote);
    write(&b, ".b", "beta\n");
    b.dw_ok(&["stage", ".b"]);
    b.dw_ok(&["commit", "-m", "beta"]);
    edit_commit_push(&a, ".a", "alpha\n");
    b.dw_ok(&["pull", "--merge"]);
    assert_eq!(
        b.git(&repo(&b), &["rev-list", "--parents", "-n1", "HEAD"])
            .split_whitespace()
            .count(),
        3
    );
    assert!(incoming(&b).contains(&".a".into()));
    b.dw_ok(&["push", "--yes"]);
}

#[test]
fn a_cloned_machine_pulls_after_another_pushed_and_both_are_registered() {
    let (a, remote) = machine_a();
    let b = TestEnv::new();
    b.dw_ok(&["clone", remote.to_str().unwrap(), "--name", "beta"]);
    // B's registration is already on the remote: A pulls it, then pushes new work.
    a.dw_ok(&["pull"]);
    write(&a, ".c", "see\n");
    a.dw_ok(&["track", ".c", "--apply"]);
    a.dw_ok(&["commit", "-m", "add c"]);
    a.dw_ok(&["push", "--yes"]);

    let p = b.dw_ok(&["pull"]);
    assert!(p.contains("1 commit"), "{p}");
    let names: Vec<String> = dotwarden::repo::read_registry(&repo(&a))
        .unwrap()
        .into_iter()
        .map(|m| m.name)
        .collect();
    assert_eq!(names, ["alpha", "beta"]);

    // The new file is labelled as incoming, not as a New file.
    let status = b.dw_ok(&["status"]);
    assert!(status.contains("Incoming: 3\n  new file "), "{status}");
}

#[test]
fn a_public_remote_exits_6_without_leaving_a_pending_item() {
    let mut t = TestEnv::new();
    t.dw_ok(&["init", "--name", "alpha"]);
    fake_probe(&mut t, 0);
    let r = dw(
        &t,
        &["remote", "add", "origin", "git@github.com:me/dots.git"],
    );
    assert_eq!(r.code, 6, "{}{}", r.out, r.err);
    let r = run_with(
        &t,
        true,
        &["remote", "add", "origin", "git@github.com:me/dots.git"],
    );
    assert_eq!(r.code, 6);
    assert!(
        t.dw_json(&["pending", "list"])["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}
