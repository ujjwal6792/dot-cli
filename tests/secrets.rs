//! T29: no secret value reaches the repository, whichever way a file gets
//! there (import, track, stage, sync), with real chezmoi and git. Values are
//! AWS's published example keys or made-up strings.

mod common;

use std::fs;
use std::path::PathBuf;
use std::process::Stdio;

use common::TestEnv;

const PASS: &str = "correct horse battery";
const KEY_ID: &str = "AKIAIOSFODNN7EXAMPLE";
const KEY: &str = "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY";

struct Run {
    code: i32,
    out: String,
    err: String,
}

impl Run {
    fn all(&self) -> String {
        format!("{}{}", self.out, self.err)
    }
}

fn run(t: &TestEnv, args: &[&str]) -> Run {
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_dotwarden"))
        .args(args)
        .env_clear()
        .envs(&t.env)
        .current_dir(&t.home)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    Run {
        code: o.status.code().unwrap(),
        out: String::from_utf8_lossy(&o.stdout).into_owned(),
        err: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

fn env() -> TestEnv {
    let mut t = TestEnv::new();
    let rt = t.root.path().canonicalize().unwrap().join("rt");
    fs::create_dir_all(&rt).unwrap();
    t.set("XDG_RUNTIME_DIR", rt);
    t.set("DOTWARDEN_TEST_WORK_FACTOR", "4");
    t
}

fn repo(t: &TestEnv) -> PathBuf {
    t.dirs().repo()
}

fn write(t: &TestEnv, rel: &str, content: &str) {
    let p = t.home.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, content).unwrap();
}

fn read(t: &TestEnv, rel: &str) -> String {
    fs::read_to_string(t.home.join(rel)).unwrap()
}

/// A machine with a vault, unlocked.
fn with_vault() -> TestEnv {
    let mut t = env();
    t.dw_ok(&["init", "--name", "mac"]);
    t.set("DOTWARDEN_TEST_NEW_PASSPHRASE", PASS);
    t.dw_ok(&["vault", "init"]);
    t.env
        .remove(std::ffi::OsStr::new("DOTWARDEN_TEST_NEW_PASSPHRASE"));
    t.dw_ok(&["commit", "-m", "vault"]);
    t
}

fn bare_remote(t: &TestEnv) -> PathBuf {
    let p = t.root.path().join("remote.git");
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

/// `value` is in none of the repository's working files, the index (staged
/// blobs and the staged diff) or any commit (`git log -p --all`).
fn assert_nowhere(t: &TestEnv, value: &str) {
    let repo = repo(t);
    let mut dirs = vec![repo.clone()];
    while let Some(p) = dirs.pop() {
        if p.file_name().is_some_and(|n| n == ".git") {
            continue;
        }
        if let Ok(rd) = fs::read_dir(&p) {
            dirs.extend(rd.flatten().map(|e| e.path()));
        } else if fs::read(&p).is_ok_and(|b| String::from_utf8_lossy(&b).contains(value)) {
            panic!("{value:?} in the working file {}", p.display());
        }
    }
    for line in t.git(&repo, &["ls-files", "-s"]).lines() {
        let blob = line.split_whitespace().nth(1).unwrap();
        assert!(
            !t.git(&repo, &["cat-file", "-p", blob]).contains(value),
            "{value:?} in the index: {line}"
        );
    }
    assert!(
        !t.git(&repo, &["diff", "--cached"]).contains(value),
        "{value:?} in the staged diff"
    );
    assert!(
        !t.git(&repo, &["log", "-p", "--all"]).contains(value),
        "{value:?} in a commit"
    );
}

fn aws_credentials() -> String {
    format!(
        "[default]\naws_access_key_id = {KEY_ID}\naws_secret_access_key = {KEY}\nregion = eu-west-1\n"
    )
}

/// The committed file renders back to HOME's content: both values come out
/// of the vault (discard writes the committed version).
fn assert_renders_back(t: &TestEnv, rel: &str, content: &str) {
    write(t, rel, "changed\n");
    t.dw_ok(&["discard", rel, "--yes"]);
    assert_eq!(read(t, rel), content);
}

#[test]
fn import_of_aws_credentials_moves_both_keys_to_the_vault() {
    let t = with_vault();
    write(&t, ".aws/credentials", &aws_credentials());
    let old = t.home.join(".cfg");
    t.git(
        &t.home,
        &["init", "--bare", "--quiet", old.to_str().unwrap()],
    );
    let gd = format!("--git-dir={}", old.display());
    let wt = format!("--work-tree={}", t.home.display());
    t.git(&t.home, &[&gd, &wt, "add", ".aws/credentials"]);
    t.git(&t.home, &[&gd, &wt, "commit", "--quiet", "-m", "old"]);
    let r = run(&t, &["import", "--bare", "~/.cfg", "--apply"]);
    assert_eq!(r.code, 0, "{}", r.all());
    assert!(
        !r.all().contains(KEY) && !r.all().contains(KEY_ID),
        "{}",
        r.all()
    );
    t.dw_ok(&["commit", "-m", "import"]);
    for v in [KEY_ID, KEY] {
        assert_nowhere(&t, v);
    }
    assert_eq!(read(&t, ".aws/credentials"), aws_credentials());
    assert_renders_back(&t, ".aws/credentials", &aws_credentials());
}

#[test]
fn track_of_a_file_with_two_secrets_moves_both_to_the_vault() {
    let t = with_vault();
    write(&t, ".aws/credentials", &aws_credentials());
    t.dw_ok(&["track", ".aws/credentials", "--apply"]);
    t.dw_ok(&["commit", "-m", "aws"]);
    for v in [KEY_ID, KEY] {
        assert_nowhere(&t, v);
    }
    assert_eq!(read(&t, ".aws/credentials"), aws_credentials());
    assert_renders_back(&t, ".aws/credentials", &aws_credentials());
}

const API: &str = "Zq8x7Lm2Pq9wRt5vYb3nKd6HfJs1AaGc";

fn zshrc_with_secret() -> String {
    format!("export EDITOR=vim\nexport API_KEY={API}\n")
}

/// `.zshrc` tracked and committed while it was clean.
fn tracked_zshrc(t: &TestEnv) {
    write(t, ".zshrc", "export EDITOR=vim\n");
    t.dw_ok(&["track", ".zshrc", "--apply"]);
    t.dw_ok(&["commit", "-m", "zshrc"]);
}

#[test]
fn stage_of_a_file_that_gained_a_secret_moves_it_to_the_vault() {
    let t = with_vault();
    tracked_zshrc(&t);
    write(&t, ".zshrc", &zshrc_with_secret());
    let r = run(&t, &["stage", ".zshrc"]);
    assert_eq!(r.code, 0, "{}", r.all());
    assert!(!r.all().contains(API));
    assert_nowhere(&t, API);
    t.dw_ok(&["commit", "-m", "key"]);
    assert_nowhere(&t, API);
    assert_renders_back(&t, ".zshrc", &zshrc_with_secret());
}

#[test]
fn stage_without_a_vault_refuses_naming_the_line_and_the_command() {
    let t = env();
    t.dw_ok(&["init", "--name", "mac"]);
    tracked_zshrc(&t);
    write(&t, ".zshrc", &zshrc_with_secret());
    let r = run(&t, &["stage", ".zshrc"]);
    assert_eq!(r.code, 1, "{}", r.all());
    assert!(
        r.all().contains("~/.zshrc (line 2") && r.all().contains("dw vault init"),
        "{}",
        r.all()
    );
    assert!(!r.all().contains(API));
    assert_nowhere(&t, API);
}

/// A tracked `.zshrc` and `.vimrc` pushed to a bare remote; `.zshrc` then
/// gains a secret and `.vimrc` an ordinary edit.
fn synced_with_a_new_secret(t: &TestEnv) {
    tracked_zshrc(t);
    write(t, ".vimrc", "set nu\n");
    t.dw_ok(&["track", ".vimrc", "--apply"]);
    t.dw_ok(&["commit", "-m", "vimrc"]);
    let remote = bare_remote(t);
    t.dw_ok(&["remote", "add", "origin", remote.to_str().unwrap(), "--yes"]);
    t.dw_ok(&["push", "--yes"]);
    write(t, ".zshrc", &zshrc_with_secret());
    write(t, ".vimrc", "set nu\nset rnu\n");
}

#[test]
fn sync_of_a_file_that_gained_a_secret_moves_it_to_the_vault() {
    let t = with_vault();
    synced_with_a_new_secret(&t);
    let r = run(&t, &["sync", "--yes"]);
    assert_eq!(r.code, 0, "{}", r.all());
    assert!(!r.all().contains(API));
    assert_nowhere(&t, API);
    assert!(
        t.git(&repo(&t), &["show", "HEAD:home/dot_vimrc"])
            .contains("rnu")
    );
}

#[test]
fn sync_without_a_vault_skips_the_file_naming_the_line_and_the_command() {
    let t = env();
    t.dw_ok(&["init", "--name", "mac"]);
    synced_with_a_new_secret(&t);
    let r = run(&t, &["sync", "--yes"]);
    assert_eq!(r.code, 0, "{}", r.all());
    assert!(
        r.out.contains("skipped ~/.zshrc")
            && r.out.contains("line 2")
            && r.out.contains("dw vault init"),
        "{}",
        r.out
    );
    assert!(!r.all().contains(API));
    assert_nowhere(&t, API);
    assert!(
        t.git(&repo(&t), &["show", "HEAD:home/dot_vimrc"])
            .contains("rnu")
    );
}

#[test]
fn a_json_credential_file_is_stored_whole_as_an_encrypted_file() {
    let t = with_vault();
    let auth = "dXNlcjpaeDlRdzNFcjdUeTE=";
    let body =
        format!("{{\n  \"auths\": {{\n    \"ghcr.io\": {{ \"auth\": \"{auth}\" }}\n  }}\n}}\n");
    write(&t, ".docker/config.json", &body);
    let dry = t.dw_ok(&["track", ".docker/config.json", "--dry-run"]);
    assert!(
        dry.contains("stores the whole file encrypted in the vault"),
        "{dry}"
    );
    t.dw_ok(&["track", ".docker/config.json", "--apply"]);
    t.dw_ok(&["commit", "-m", "docker"]);
    assert_nowhere(&t, auth);
    assert_nowhere(&t, "ghcr.io");
    assert_renders_back(&t, ".docker/config.json", &body);
}

#[test]
fn a_file_with_references_that_gains_a_secret_keeps_both_out_of_the_index() {
    let t = with_vault();
    write(&t, ".zshrc", &zshrc_with_secret());
    t.dw_ok(&["track", ".zshrc", "--apply"]);
    t.dw_ok(&["commit", "-m", "zshrc"]);
    let gh = "ghp_abcdefghijklmnopqrstuvwxyz0123456789";
    let content = format!("{}export GH_TOKEN={gh}\n", zshrc_with_secret());
    write(&t, ".zshrc", &content);
    t.dw_ok(&["stage", ".zshrc"]);
    t.dw_ok(&["commit", "-m", "gh"]);
    assert_nowhere(&t, API);
    assert_nowhere(&t, gh);
    assert_renders_back(&t, ".zshrc", &content);
}

#[test]
fn a_variant_never_copies_a_secret_into_the_repository() {
    let t = with_vault();
    tracked_zshrc(&t);
    write(&t, ".zshrc", &zshrc_with_secret());
    t.dw_ok(&[
        "variant",
        "add",
        ".zshrc",
        "--target",
        "machine:mac",
        "--apply",
    ]);
    assert_nowhere(&t, API);
    let gh = "ghp_abcdefghijklmnopqrstuvwxyz0123456789";
    let content = format!("{}export GH_TOKEN={gh}\n", zshrc_with_secret());
    write(&t, ".zshrc", &content);
    t.dw_ok(&["stage", ".zshrc"]);
    t.dw_ok(&["commit", "-m", "variant"]);
    assert_nowhere(&t, API);
    assert_nowhere(&t, gh);
    assert_renders_back(&t, ".zshrc", &content);
}

#[test]
fn without_a_vault_a_variant_of_a_file_with_a_secret_is_refused() {
    let t = env();
    t.dw_ok(&["init", "--name", "mac"]);
    tracked_zshrc(&t);
    write(&t, ".zshrc", &zshrc_with_secret());
    let r = run(
        &t,
        &[
            "variant",
            "add",
            ".zshrc",
            "--target",
            "machine:mac",
            "--apply",
        ],
    );
    assert_ne!(r.code, 0, "{}", r.all());
    assert!(
        r.all().contains("dw vault init") && !r.all().contains(API),
        "{}",
        r.all()
    );
    assert_nowhere(&t, API);
}

#[test]
fn wiring_a_secret_only_in_home_names_a_sequence_that_works() {
    let mut t = with_vault();
    tracked_zshrc(&t);
    let value = "Hunter2Horse9";
    t.set("DOTWARDEN_TEST_SECRET_VALUE", value);
    t.dw_ok(&["values", "add-secret", "DEPLOY"]);
    t.env
        .remove(std::ffi::OsStr::new("DOTWARDEN_TEST_SECRET_VALUE"));
    let content = format!("export EDITOR=vim\nalias deploy='deploy --pw {value}'\n");
    write(&t, ".zshrc", &content);
    let r = run(&t, &["values", "wire", ".zshrc", "DEPLOY"]);
    assert_eq!(r.code, 1, "{}", r.all());
    assert!(
        r.all()
            .contains("run `dw vault unlock`, then `dw stage ~/.zshrc`")
            && !r.all().contains(value),
        "{}",
        r.all()
    );
    t.dw_ok(&["stage", ".zshrc"]);
    assert_nowhere(&t, value);
    let stored = fs::read_to_string(repo(&t).join("home/dot_zshrc.tmpl")).unwrap();
    assert!(stored.contains("\"DEPLOY\""), "{stored}");
}

#[test]
fn a_locked_unattended_sync_still_moves_a_new_secret_to_the_vault() {
    let t = with_vault();
    synced_with_a_new_secret(&t);
    t.dw_ok(&["vault", "lock"]);
    let r = run(&t, &["sync", "--yes"]);
    assert!(!r.all().contains(API), "{}", r.all());
    assert_nowhere(&t, API);
    assert!(
        t.git(&repo(&t), &["show", "HEAD:home/dot_vimrc"])
            .contains("rnu")
    );
    assert_eq!(r.code, 0, "{}", r.all());
}

const KEY_FILE: &str = "-----BEGIN OPENSSH PRIVATE KEY-----\nAAAAC3NzaC1lZDI1NTE5key0001\n-----END OPENSSH PRIVATE KEY-----\n";

/// A machine with a vault and an encrypted SSH key, pushed to a bare remote.
fn pushed_with_a_vault_file() -> (TestEnv, PathBuf) {
    let a = with_vault();
    write(&a, ".ssh/id_test", KEY_FILE);
    a.dw_ok(&["track", ".ssh/id_test", "--apply"]);
    a.dw_ok(&["commit", "-m", "key"]);
    let remote = bare_remote(&a);
    a.dw_ok(&["remote", "add", "origin", remote.to_str().unwrap(), "--yes"]);
    a.dw_ok(&["push", "--yes"]);
    (a, remote)
}

#[test]
fn clone_in_a_terminal_asks_for_the_passphrase_so_the_vault_file_arrives() {
    let (_a, remote) = pushed_with_a_vault_file();
    let mut b = env();
    b.set("DOTWARDEN_TEST_PASSPHRASE", PASS);
    let (code, out) = b.dw_tty(&["clone", remote.to_str().unwrap(), "--name", "srv"], "");
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("~/.ssh/id_test needs the vault, which is locked.")
            && out.contains("Vault unlocked"),
        "{out}"
    );
    assert!(
        out.contains("1 incoming file(s)") && out.contains("next: dw sync"),
        "{out}"
    );
    b.env
        .remove(std::ffi::OsStr::new("DOTWARDEN_TEST_PASSPHRASE"));
    let r = run(&b, &["sync", "--yes"]);
    assert_eq!(r.code, 0, "{}", r.all());
    assert_eq!(read(&b, ".ssh/id_test"), KEY_FILE);
}

#[test]
fn clone_without_a_terminal_lists_the_vault_files_and_exits_4() {
    let (_a, remote) = pushed_with_a_vault_file();
    let b = env();
    let r = run(&b, &["clone", remote.to_str().unwrap(), "--name", "srv"]);
    assert_eq!(r.code, 4, "{}", r.all());
    assert!(
        r.out
            .contains("~/.ssh/id_test needs the vault, which is locked")
            && r.out.contains("next: dw vault unlock"),
        "{}",
        r.out
    );
    assert!(b.dirs().repo().join(".git").exists(), "the clone is kept");
}

#[test]
fn a_passphrase_change_reaches_a_new_clone_after_a_locked_sync() {
    let (mut a, remote) = pushed_with_a_vault_file();
    a.set("DOTWARDEN_TEST_PASSPHRASE", PASS);
    a.set("DOTWARDEN_TEST_NEW_PASSPHRASE", "second passphrase");
    let out = a.dw_ok(&["vault", "passwd"]);
    assert!(
        out.contains("keep using the old passphrase until this change is backed up")
            && out.trim_end().ends_with("next: dw sync"),
        "{out}"
    );
    for k in ["DOTWARDEN_TEST_PASSPHRASE", "DOTWARDEN_TEST_NEW_PASSPHRASE"] {
        a.env.remove(std::ffi::OsStr::new(k));
    }
    a.dw_ok(&["vault", "lock"]);
    let r = run(&a, &["sync", "--yes"]);
    // T28 counts a change to the vault identity as a change of every vault file.
    assert_eq!(r.code, 4, "{}", r.all());
    let identity = "home/.dotwarden/vault/identity.age";
    assert_eq!(
        a.git(&remote, &["rev-parse", &format!("main:{identity}")]),
        a.git(&repo(&a), &["hash-object", identity]),
        "the new identity is on the remote: {}",
        r.all()
    );
    assert_eq!(read(&a, ".ssh/id_test"), KEY_FILE, "HOME is untouched");

    let mut b = env();
    b.set("DOTWARDEN_TEST_PASSPHRASE", "second passphrase");
    let (code, out) = b.dw_tty(&["clone", remote.to_str().unwrap(), "--name", "srv"], "");
    assert_eq!(code, 0, "{out}");
    b.env
        .remove(std::ffi::OsStr::new("DOTWARDEN_TEST_PASSPHRASE"));
    b.dw_ok(&["sync", "--yes"]);
    assert_eq!(read(&b, ".ssh/id_test"), KEY_FILE);
}

#[test]
fn the_track_note_of_a_private_key_says_the_file_is_encrypted() {
    let t = with_vault();
    write(&t, ".ssh/id_test", KEY_FILE);
    let dry = t.dw_ok(&["track", ".ssh/id_test", "--dry-run"]);
    assert!(
        dry.contains("stores the whole file encrypted in the vault") && !dry.contains("reference"),
        "{dry}"
    );
}

#[test]
fn a_variable_never_takes_a_value_that_looks_like_a_secret() {
    let t = with_vault();
    let gh = "ghp_abcdefghijklmnopqrstuvwxyz0123456789";
    let r = run(&t, &["values", "set-variable", "LOGIN", gh, "--apply"]);
    assert_eq!(r.code, 1, "{}", r.all());
    assert!(r.all().contains("dw values add-secret"), "{}", r.all());
    write(&t, ".conf", "user = someone\n");
    t.dw_ok(&["track", ".conf", "--apply"]);
    t.dw_ok(&["values", "set-variable", "LOGIN", "someone", "--apply"]);
    t.dw_ok(&["values", "wire", ".conf", "LOGIN", "--apply"]);
    t.dw_ok(&["commit", "-m", "wire"]);
    write(&t, ".conf", &format!("user = {gh}\n"));
    let s = run(&t, &["status"]);
    assert!(!s.all().contains(gh), "{}", s.all());
    let r = run(&t, &["stage", ".conf"]);
    assert_eq!(r.code, 1, "{}", r.all());
    assert!(
        r.all().contains("variable LOGIN looks like a secret") && !r.all().contains(gh),
        "{}",
        r.all()
    );
    assert_nowhere(&t, gh);
}
