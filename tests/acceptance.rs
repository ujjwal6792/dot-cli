//! Multi-machine acceptance (spec §13): three isolated HOMEs registered as a
//! macOS, an Ubuntu and a CachyOS machine share one bare remote, with real
//! chezmoi and git. All three run on one computer: like the variant, value and
//! vault tests, each rewrites its own registry entry (the data chezmoi targets
//! by) to what detection gives on its OS, since detection reads the real computer.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use common::TestEnv;

const PASS: &str = "correct horse battery";

struct Fleet {
    mac: TestEnv,
    ubuntu: TestEnv,
    cachy: TestEnv,
    remote: PathBuf,
}

fn env() -> TestEnv {
    let mut t = TestEnv::new();
    let rt = t.root.path().canonicalize().unwrap().join("rt");
    fs::create_dir_all(&rt).unwrap();
    t.set("XDG_RUNTIME_DIR", rt);
    t.set("DOTWARDEN_TEST_WORK_FACTOR", "4");
    t.set("DOTWARDEN_TEST_PASSPHRASE", PASS);
    t
}

/// Runs dw with extra variables; returns (exit code, stdout + stderr).
fn with(t: &TestEnv, extra: &[(&str, &str)], args: &[&str]) -> (i32, String) {
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_dotwarden"))
        .args(args)
        .env_clear()
        .envs(&t.env)
        .envs(extra.iter().copied())
        .current_dir(&t.home)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    (o.status.code().unwrap_or(-1), all)
}

fn ok_with(t: &TestEnv, extra: &[(&str, &str)], args: &[&str]) -> String {
    let (code, out) = with(t, extra, args);
    assert_eq!(code, 0, "{args:?}: {out}");
    out
}

fn write(t: &TestEnv, rel: &str, content: &str) {
    let p = t.home.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, content).unwrap();
}

fn read(t: &TestEnv, rel: &str) -> String {
    fs::read_to_string(t.home.join(rel)).unwrap_or_else(|e| panic!("~/{rel}: {e}"))
}

fn head(t: &TestEnv) -> String {
    t.git(&t.dirs().repo(), &["rev-parse", "HEAD"])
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

/// Clones the remote as `name` and registers it as the Linux that `os_release`
/// describes, as detection would on that machine.
fn join(remote: &Path, name: &str, os_release: &str) -> TestEnv {
    let t = env();
    t.dw_ok(&["clone", remote.to_str().unwrap(), "--name", name]);
    if register_as(&t, name, "linux", Some(os_release)) {
        t.dw_ok(&["commit", "-m", &format!("{name} is Linux")]);
    }
    t.dw_ok(&["push", "--yes"]);
    t
}

/// Rewrites `name`'s registry entry to what detection gives on `os`, whatever
/// computer the test runs on, and stages it. False when it already said so.
fn register_as(t: &TestEnv, name: &str, os: &str, os_release: Option<&str>) -> bool {
    let repo = t.dirs().repo();
    let mut machines = dotwarden::repo::read_registry(&repo).unwrap();
    let m = machines.iter_mut().find(|m| m.name == name).unwrap();
    *m = dotwarden::machine::detect_from(os, os_release)
        .unwrap()
        .into_machine(name);
    dotwarden::repo::write_registry(&repo, &machines).unwrap();
    t.git(&repo, &["add", "-A"]);
    !t.git(&repo, &["status", "--porcelain"]).is_empty()
}

/// mac (vault created, `.zshrc` tracked) with ubuntu and cachy cloned and
/// registered, all three up to date with the remote.
fn fleet() -> Fleet {
    let mac = env();
    mac.dw_ok(&["init", "--name", "mac"]);
    register_as(&mac, "mac", "macos", None);
    ok_with(
        &mac,
        &[("DOTWARDEN_TEST_NEW_PASSPHRASE", PASS)],
        &["vault", "init"],
    );
    write(&mac, ".zshrc", "export EDITOR=nvim\n");
    mac.dw_ok(&["track", ".zshrc", "--apply"]);
    mac.dw_ok(&["commit", "-m", "start"]);
    let remote = mac.root.path().join("remote.git");
    mac.git(
        &mac.home,
        &[
            "init",
            "--bare",
            "--quiet",
            "--initial-branch=main",
            remote.to_str().unwrap(),
        ],
    );
    mac.dw_ok(&["remote", "add", "origin", remote.to_str().unwrap(), "--yes"]);
    mac.dw_ok(&["push", "--yes"]);
    let ubuntu = join(&remote, "ubuntu", "ID=ubuntu\nID_LIKE=debian\n");
    let cachy = join(&remote, "cachy", "ID=cachyos\nID_LIKE=arch\n");
    for t in [&mac, &ubuntu] {
        t.dw_ok(&["pull"]);
    }
    for t in [&ubuntu, &cachy] {
        t.dw_ok(&["vault", "unlock"]);
        t.dw_ok(&["apply", "--all"]);
    }
    let names: Vec<_> = mac.dw_json(&["machine", "list"])["machines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            format!(
                "{}/{}",
                m["name"].as_str().unwrap(),
                m["distribution"].as_str().unwrap()
            )
        })
        .collect();
    assert_eq!(names.len(), 3, "{names:?}");
    for n in ["mac/macos", "ubuntu/ubuntu", "cachy/cachyos"] {
        assert!(names.iter().any(|x| x == n), "{names:?}");
    }
    Fleet {
        mac,
        ubuntu,
        cachy,
        remote,
    }
}

fn sync(from: &TestEnv, to: &[&TestEnv]) {
    from.dw_ok(&["push", "--yes"]);
    for t in to {
        t.dw_ok(&["pull"]);
        t.dw_ok(&["apply", "--all"]);
    }
}

#[test]
fn each_machine_receives_its_own_files_variants_values_and_secrets() {
    let Fleet {
        mac, ubuntu, cachy, ..
    } = fleet();

    // Assignments: a Linux-only and a Mac-only file.
    write(&mac, ".linuxrc", "linux only\n");
    write(&mac, ".macrc", "mac only\n");
    mac.dw_ok(&["track", ".linuxrc", ".macrc", "--apply"]);
    mac.dw_ok(&[
        "assign",
        ".linuxrc",
        "--include",
        "platform:linux",
        "--apply",
    ]);
    mac.dw_ok(&["assign", ".macrc", "--exclude", "platform:linux", "--apply"]);

    // Variants: arch-like machines and the Mac each get their own `.conf`.
    write(&mac, ".conf", "base\n");
    mac.dw_ok(&["track", ".conf", "--apply"]);
    write(&mac, ".conf", "arch\n");
    mac.dw_ok(&[
        "variant",
        "add",
        ".conf",
        "--target",
        "family:arch-like",
        "--apply",
    ]);
    write(&mac, ".conf", "mac\n");
    mac.dw_ok(&[
        "variant",
        "add",
        ".conf",
        "--target",
        "platform:darwin",
        "--apply",
    ]);

    // Values: CachyOS overrides the font.
    write(&mac, ".theme", "font = Menlo\n");
    mac.dw_ok(&["track", ".theme", "--apply"]);
    mac.dw_ok(&["values", "set-variable", "FONT", "Menlo", "--apply"]);
    mac.dw_ok(&[
        "values",
        "set-variable",
        "FONT",
        "Hack",
        "--target",
        "distribution:cachyos",
        "--apply",
    ]);
    mac.dw_ok(&["values", "wire", ".theme", "FONT", "--apply"]);

    // The vault: one secret, with its own value on ubuntu.
    const DEFAULT_T: &str = "Default-Tok-5e6f7a8b";
    const UBUNTU_T: &str = "Ubuntu-Tok-1a2b3c4d";
    write(&mac, ".apirc", &format!("key = {DEFAULT_T}\n"));
    mac.dw_ok(&["track", ".apirc", "--apply"]);
    let secret = |target: Option<&str>, value: &str| {
        let mut a = vec!["values", "add-secret", "API"];
        a.extend(target.map(|t| ["--target", t]).iter().flatten());
        ok_with(&mac, &[("DOTWARDEN_TEST_SECRET_VALUE", value)], &a);
    };
    secret(None, DEFAULT_T);
    mac.dw_ok(&["values", "wire", ".apirc", "API", "--apply"]);
    secret(Some("machine:ubuntu"), UBUNTU_T);
    mac.dw_ok(&["commit", "-m", "fleet"]);
    let stored = fs::read_to_string(mac.dirs().repo().join("home/dot_apirc.tmpl")).unwrap();
    assert!(
        !stored.contains(DEFAULT_T) && !stored.contains(UBUNTU_T),
        "{stored}"
    );
    sync(&mac, &[&ubuntu, &cachy]);
    mac.dw_ok(&["apply", "--all"]);

    for (t, conf, font, token) in [
        (&mac, "mac\n", "Menlo", DEFAULT_T),
        (&ubuntu, "base\n", "Menlo", UBUNTU_T),
        (&cachy, "arch\n", "Hack", DEFAULT_T),
    ] {
        assert_eq!(read(t, ".conf"), conf);
        assert_eq!(read(t, ".theme"), format!("font = {font}\n"));
        assert_eq!(read(t, ".apirc"), format!("key = {token}\n"));
        let st = t.dw_ok(&["status"]);
        assert!(!st.contains("Local"), "each holds what it receives: {st}");
    }
    for t in [&ubuntu, &cachy] {
        assert_eq!(read(t, ".linuxrc"), "linux only\n");
        assert!(!t.home.join(".macrc").exists());
    }
    let preview = mac.dw_json(&["machine", "preview", "mac"])["files"].to_string();
    assert!(
        preview.contains(".macrc") && !preview.contains(".linuxrc"),
        "{preview}"
    );
    assert_eq!(head(&mac), head(&ubuntu));
    assert_eq!(head(&mac), head(&cachy));
}

#[test]
fn incoming_conflicts_import_retire_sync_and_archive_restore_across_the_fleet() {
    let Fleet {
        mac,
        ubuntu,
        cachy,
        remote,
    } = fleet();

    // Incoming: cachy pulls mac's edit and sees it before applying it.
    write(&mac, ".zshrc", "export EDITOR=hx\n");
    mac.dw_ok(&["sync", "--yes"]);
    cachy.dw_ok(&["pull"]);
    assert_eq!(states(&cachy, "incoming"), [".zshrc"]);
    assert_eq!(read(&cachy, ".zshrc"), "export EDITOR=nvim\n");
    cachy.dw_ok(&["apply", "--all"]);
    assert_eq!(read(&cachy, ".zshrc"), "export EDITOR=hx\n");
    assert!(states(&cachy, "incoming").is_empty());

    // A conflict: ubuntu edited the same file; it takes the incoming side.
    write(&ubuntu, ".zshrc", "export EDITOR=nano\n");
    let (code, out) = with(&ubuntu, &[], &["sync", "--yes"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("`dw resolve ~/.zshrc`"), "{out}");
    assert_eq!(states(&ubuntu, "conflict"), [".zshrc"]);
    ubuntu.dw_ok(&["resolve", ".zshrc", "--take", "incoming"]);
    assert_eq!(read(&ubuntu, ".zshrc"), "export EDITOR=hx\n");
    assert!(states(&ubuntu, "conflict").is_empty());

    // Import from a list of old dotfiles on cachy, synced to the others.
    write(&cachy, ".config/fish/config.fish", "set -x A 1\n");
    write(&cachy, "list.txt", ".config/fish/config.fish\n");
    cachy.dw_ok(&["import", "--from-file", "list.txt", "--apply"]);
    cachy.dw_ok(&["sync", "--yes"]);
    for t in [&mac, &ubuntu] {
        t.dw_ok(&["sync", "--yes"]);
        assert_eq!(read(t, ".config/fish/config.fish"), "set -x A 1\n");
    }

    // Retire cachy from mac: the registry keeps it, marked retired, everywhere.
    mac.dw_ok(&["machine", "retire", "cachy", "--yes"]);
    mac.dw_ok(&["sync", "--yes"]);
    ubuntu.dw_ok(&["sync", "--yes"]);
    let list = ubuntu.dw_json(&["machine", "list"]);
    let cachy_entry = list["machines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == "cachy")
        .cloned()
        .unwrap();
    assert_eq!(cachy_entry["retired"], true, "{list}");
    // cachy, now retired, has no targets: its sync fails and says why (§3).
    let (code, out) = with(&cachy, &[], &["sync", "--yes"]);
    assert_ne!(code, 0, "{out}");
    assert!(
        out.contains("machine \"cachy\" is retired and has no targets"),
        "{out}"
    );
    let remote_head = mac.git(&remote, &["rev-parse", "main"]);
    assert_eq!(head(&mac), remote_head);
    assert_eq!(head(&ubuntu), remote_head);

    // A sealed archive of mac restores a fresh Mac without the remote.
    let file = mac.root.path().join("mac.archive");
    let f = file.to_str().unwrap();
    mac.dw_ok(&["archive", "export", f]);
    let fresh = env();
    fresh.dw_ok(&["archive", "import", f]);
    assert_eq!(head(&fresh), remote_head);
    assert_eq!(fresh.dw_json(&["status"])["machine"]["name"], "mac");
    fresh.dw_ok(&["vault", "unlock"]);
    fresh.dw_ok(&["apply", "--all"]);
    assert_eq!(read(&fresh, ".zshrc"), "export EDITOR=hx\n");
    assert_eq!(read(&fresh, ".config/fish/config.fish"), "set -x A 1\n");
}
