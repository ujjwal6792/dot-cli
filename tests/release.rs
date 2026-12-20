//! Release bundles (`scripts/bundle`), spec §2.

mod common;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

use common::{TestEnv, libexec};

fn platform() -> String {
    fs::read_to_string(libexec().join(".platform"))
        .unwrap()
        .trim()
        .to_string()
}

/// Build a bundle of the test binary into `out`; the archive's path.
fn bundle(out: &Path) -> PathBuf {
    let o = Command::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/bundle"))
        .args(["--bin", env!("CARGO_BIN_EXE_dotwarden"), "--out"])
        .arg(out)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let stdout = String::from_utf8(o.stdout).unwrap();
    PathBuf::from(stdout.lines().last().unwrap())
}

fn sha256_hex(path: &Path) -> String {
    Sha256::digest(fs::read(path).unwrap())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Every file and symlink under `dir`, relative, `/`-separated.
fn walk(dir: &Path) -> BTreeSet<String> {
    fn go(base: &Path, p: &Path, out: &mut BTreeSet<String>) {
        for e in fs::read_dir(p).unwrap() {
            let e = e.unwrap();
            let t = e.file_type().unwrap();
            if t.is_dir() {
                go(base, &e.path(), out);
            } else {
                let rel = e.path().strip_prefix(base).unwrap().to_owned();
                out.insert(rel.to_string_lossy().into_owned());
            }
        }
    }
    let mut out = BTreeSet::new();
    go(dir, dir, &mut out);
    out
}

/// `name version` of every crate built into dotwarden: `cargo tree`'s normal
/// dependencies for the host. (`cargo metadata` would over-count: its resolve
/// unifies the features dev-dependencies enable, which resolver 3 keeps out of
/// the binary.)
fn linked_crates() -> BTreeSet<String> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let o = Command::new(cargo)
        .args([
            "tree",
            "--frozen",
            "--offline",
            "-e",
            "normal",
            "--prefix",
            "none",
        ])
        .arg("--manifest-path")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout)
        .unwrap()
        .lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            let (name, ver) = (w.next()?, w.next()?.strip_prefix('v')?);
            (name != "dotwarden").then(|| format!("{name} {ver}"))
        })
        .collect()
}

#[test]
fn a_bundle_has_the_spec_layout_a_matching_manifest_and_finds_its_own_tools() {
    let t = TestEnv::new();
    let out = t.root.path().canonicalize().unwrap().join("out");
    let archive = bundle(&out);
    let name = format!("dotwarden-{}-{}", env!("CARGO_PKG_VERSION"), platform());
    assert_eq!(archive, out.join(format!("{name}.tar.gz")));
    assert!(archive.is_file());
    let dir = out.join(&name);

    for p in [
        "bin/dotwarden",
        "libexec/chezmoi",
        "libexec/git/bin/git",
        "libexec/delta",
        "share/man/man1/dw.1",
        "share/completions/_dw",
        "share/completions/dw.bash",
        "share/completions/dw.fish",
        "share/licenses/dotwarden/LICENSE",
        "share/licenses/chezmoi/LICENSE",
        "share/licenses/delta/LICENSE",
        "share/licenses/git/COPYING",
        "share/licenses/git/SOURCE",
    ] {
        assert!(dir.join(p).is_file(), "{p} missing");
    }
    assert_eq!(
        fs::read_link(dir.join("bin/dw")).unwrap(),
        Path::new("dotwarden")
    );
    let gpl = fs::read_to_string(dir.join("share/licenses/git/COPYING")).unwrap();
    assert!(gpl.contains("GNU GENERAL PUBLIC LICENSE") && gpl.contains("Version 2, June 1991"));

    // THIRD-PARTY names every crate the binary is built from.
    let third = fs::read_to_string(dir.join("share/licenses/dotwarden/THIRD-PARTY")).unwrap();
    let crates = linked_crates();
    let manifest = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"));
    let direct: toml::Table = toml::from_str(&manifest.unwrap()).unwrap();
    for dep in direct["dependencies"].as_table().unwrap().keys() {
        assert!(
            crates.iter().any(|c| c.split(' ').next() == Some(dep)),
            "{dep}"
        );
    }
    for c in &crates {
        assert!(third.contains(&format!("\n{c}: ")), "THIRD-PARTY lacks {c}");
    }
    assert!(third.contains("Permission is hereby granted"));
    for text in ["MIT", "Apache-2.0"] {
        let header = format!("=== The {text} licence ===");
        assert_eq!(third.matches(&header).count(), 1, "{header}");
    }
    assert!(third.contains("TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION"));

    // The manifest lists exactly the other files, each with its SHA-256.
    let manifest = fs::read_to_string(dir.join("SHA256SUMS")).unwrap();
    let mut listed = BTreeSet::new();
    for line in manifest.lines() {
        let (sum, path) = line.split_once("  ").expect("sha256sum format");
        assert_eq!(sum, sha256_hex(&dir.join(path)), "{path}");
        listed.insert(path.to_string());
    }
    let mut files = walk(&dir);
    files.remove("SHA256SUMS");
    assert_eq!(listed, files);

    // The archive holds the bundle directory.
    let o = Command::new("tar")
        .arg("-tzf")
        .arg(&archive)
        .output()
        .unwrap();
    let members = String::from_utf8(o.stdout).unwrap();
    assert!(members.lines().all(|m| m.starts_with(&format!("{name}/"))));

    // Run from the bundle (no libexec override), it uses the bundle's own tools.
    let mut t = t;
    t.env.remove(std::ffi::OsStr::new("DOTWARDEN_LIBEXEC"));
    let o = t.run(dir.join("bin/dw").to_str().unwrap(), &["doctor", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let detail = v["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "libexec")
        .unwrap()["detail"]
        .clone();
    assert_eq!(detail, dir.join("libexec").to_str().unwrap());
}

/// `scripts/install.sh` as the release workflow fills it in.
fn install_sh(dir: &Path, version: &str, prerelease: &str) -> PathBuf {
    let template =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/install.sh"))
            .unwrap();
    let p = dir.join("install.sh");
    fs::write(
        &p,
        template
            .replace("@VERSION@", version)
            .replace("@PRERELEASE@", prerelease),
    )
    .unwrap();
    p
}

/// A release directory holding `archives` and their `SHA256SUMS`.
fn release(dir: &Path, archives: &[&Path]) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let mut sums = String::new();
    for a in archives {
        let name = a.file_name().unwrap().to_str().unwrap();
        fs::copy(a, dir.join(name)).unwrap();
        sums += &format!("{}  {name}\n", sha256_hex(a));
    }
    fs::write(dir.join("SHA256SUMS"), sums).unwrap();
    dir.to_path_buf()
}

/// Build a bundle into `out`; its directory, named for the crate's version.
fn built(out: &Path) -> PathBuf {
    let archive = bundle(out);
    archive.with_file_name(format!(
        "dotwarden-{}-{}",
        env!("CARGO_PKG_VERSION"),
        platform()
    ))
}

/// `bundle` (a bundle directory) re-archived as `version`.
fn repack(bundle: &Path, version: &str) -> PathBuf {
    let out = bundle.parent().unwrap();
    let name = format!("dotwarden-{version}-{}", platform());
    let renamed = out.join(&name);
    fs::rename(bundle, &renamed).unwrap();
    let archive = out.join(format!("{name}.tar.gz"));
    let ok = Command::new("tar")
        .arg("-czf")
        .arg(&archive)
        .arg("-C")
        .arg(out)
        .arg(&name)
        .status()
        .unwrap();
    fs::rename(&renamed, bundle).unwrap();
    assert!(ok.success());
    archive
}

/// Run an install script with `shell` in a clean environment: `home`, a
/// system PATH plus `extra_path`, downloads from `from`.
fn run_install(
    shell: &str,
    script: &Path,
    home: &Path,
    from: &Path,
    extra_path: &str,
) -> (bool, String) {
    let o = Command::new(shell)
        .arg(script)
        .env_clear()
        .env("HOME", home)
        .env("PATH", format!("{extra_path}/usr/bin:/bin:/usr/sbin:/sbin"))
        .env("TMPDIR", home.parent().unwrap())
        .env(
            "DOTWARDEN_DOWNLOAD_URL",
            format!("file://{}", from.display()),
        )
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
    (o.status.success(), text)
}

fn link(p: &Path) -> String {
    fs::read_link(p).unwrap().to_string_lossy().into_owned()
}

#[test]
fn install_sh_verifies_installs_versioned_links_and_upgrades_keeping_the_previous() {
    let t = TestEnv::new();
    let base = t.root.path().canonicalize().unwrap();
    let bundle_dir = built(&base.join("out"));
    let v1 = release(&base.join("v1"), &[&repack(&bundle_dir, "1.0.0")]);
    let script = install_sh(&v1, "1.0.0", "1.0.0-rc.2");

    // macOS's sh, and dash (Ubuntu's sh) to keep it POSIX.
    for shell in ["/bin/sh", "/bin/dash"] {
        let home = base.join(format!("home{}", shell.replace('/', "-")));
        fs::create_dir_all(&home).unwrap();
        let (ok, out) = run_install(shell, &script, &home, &v1, "");
        assert!(ok, "{shell}: {out}");
        let root = home.join(".local/share/dotwarden");
        assert!(root.join("releases/1.0.0/bin/dotwarden").is_file());
        assert_eq!(link(&root.join("current")), "releases/1.0.0");
        assert!(!root.join("previous").exists());
        let dw = home.join(".local/bin/dw");
        assert_eq!(link(&dw), root.join("current/bin/dw").to_str().unwrap());
        assert!(
            out.contains("is not on your PATH") && out.contains("export PATH="),
            "{out}"
        );
        let o = Command::new(&dw).arg("--version").output().unwrap();
        assert_eq!(
            String::from_utf8_lossy(&o.stdout).trim(),
            format!("dotwarden {}", env!("CARGO_PKG_VERSION"))
        );

        // Re-running keeps the verified release; with ~/.local/bin on PATH, no advice.
        let bin = format!("{}:", home.join(".local/bin").display());
        let (ok, out) = run_install(shell, &script, &home, &v1, &bin);
        assert!(
            ok && out.contains("already in") && !out.contains("not on your PATH"),
            "{out}"
        );
    }

    // An upgrade switches current and keeps the old release as previous.
    let home = base.join("home-bin-dash");
    let v2 = release(&base.join("v2"), &[&repack(&bundle_dir, "1.0.1")]);
    let script = install_sh(&v2, "1.0.1", "");
    let (ok, out) = run_install("/bin/sh", &script, &home, &v2, "");
    assert!(ok, "{out}");
    let root = home.join(".local/share/dotwarden");
    assert_eq!(link(&root.join("current")), "releases/1.0.1");
    assert_eq!(link(&root.join("previous")), "releases/1.0.0");
    assert!(root.join("releases/1.0.0/bin/dotwarden").is_file());
    assert!(out.contains("--rollback"), "{out}");
    let mut left: Vec<_> = fs::read_dir(root.join("releases"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    left.sort();
    assert_eq!(left, ["1.0.0", "1.0.1"], "no work directory is left");
}

/// A tiny stand-in bundle archive for `version`, optionally with a file that
/// does not match its manifest.
fn fake_archive(dir: &Path, version: &str, tamper: bool) -> PathBuf {
    let name = format!("dotwarden-{version}-{}", platform());
    let b = dir.join(&name);
    fs::create_dir_all(b.join("bin")).unwrap();
    fs::write(b.join("bin/dotwarden"), "#!/bin/sh\n").unwrap();
    fs::write(
        b.join("SHA256SUMS"),
        format!("{}  bin/dotwarden\n", sha256_hex(&b.join("bin/dotwarden"))),
    )
    .unwrap();
    if tamper {
        fs::write(b.join("bin/dotwarden"), "#!/bin/sh\necho evil\n").unwrap();
    }
    let archive = dir.join(format!("{name}.tar.gz"));
    let ok = Command::new("tar")
        .arg("-czf")
        .arg(&archive)
        .arg("-C")
        .arg(dir)
        .arg(&name)
        .status()
        .unwrap();
    assert!(ok.success());
    archive
}

#[test]
fn install_sh_refuses_bad_downloads_and_targets_a_release_does_not_publish() {
    let t = TestEnv::new();
    let base = t.root.path().canonicalize().unwrap();
    let home = &t.home;
    let installed =
        || home.join(".local/share/dotwarden").exists() || home.join(".local/bin").exists();

    // The archive does not match the release's SHA256SUMS.
    let good = fake_archive(&base.join("a"), "1.0.0", false);
    let rel = release(&base.join("r1"), &[&good]);
    fs::write(rel.join(good.file_name().unwrap()), "garbage").unwrap();
    let (ok, out) = run_install("/bin/sh", &install_sh(&rel, "1.0.0", ""), home, &rel, "");
    assert!(!ok && out.contains("checksum mismatch"), "{out}");
    assert!(!installed());

    // The archive matches, but a file inside does not match the bundle's manifest.
    let bad = fake_archive(&base.join("b"), "1.0.0", true);
    let rel = release(&base.join("r2"), &[&bad]);
    let (ok, out) = run_install("/bin/sh", &install_sh(&rel, "1.0.0", ""), home, &rel, "");
    assert!(
        !ok && out.contains("does not match its own manifest"),
        "{out}"
    );
    assert!(!installed());

    // A manifest that does not cover the binary.
    let unlisted = fake_archive(&base.join("u"), "1.0.0", false);
    let dir = base.join(format!("u/dotwarden-1.0.0-{}", platform()));
    fs::write(dir.join("SHA256SUMS"), "").unwrap();
    fs::remove_file(&unlisted).unwrap();
    let ok = Command::new("tar")
        .arg("-czf")
        .arg(&unlisted)
        .arg("-C")
        .arg(base.join("u"))
        .arg(dir.file_name().unwrap())
        .status()
        .unwrap();
    assert!(ok.success());
    let rel = release(&base.join("r4"), &[&unlisted]);
    let (ok, out) = run_install("/bin/sh", &install_sh(&rel, "1.0.0", ""), home, &rel, "");
    assert!(
        !ok && out.contains("manifest does not list bin/dotwarden"),
        "{out}"
    );
    assert!(!installed());

    // A stable release without this machine's target names the prerelease to use.
    let other = base.join("c/dotwarden-1.0.0-linux-arm64.tar.gz");
    fs::create_dir_all(other.parent().unwrap()).unwrap();
    fs::write(&other, "x").unwrap();
    let rel = release(&base.join("r3"), &[&other]);
    let (ok, out) = run_install(
        "/bin/sh",
        &install_sh(&rel, "1.0.0", "1.0.0-rc.2"),
        home,
        &rel,
        "",
    );
    assert!(!ok, "{out}");
    assert!(out.contains(&format!(
        "dotwarden 1.0.0 is not published for {}",
        platform()
    )));
    assert!(
        out.contains("Install the prerelease 1.0.0-rc.2 instead"),
        "{out}"
    );
    assert!(
        out.contains("releases/download/v1.0.0-rc.2/install.sh | sh"),
        "{out}"
    );
    // A prerelease without it just says so.
    let (ok, out) = run_install(
        "/bin/sh",
        &install_sh(&rel, "1.1.0-rc.1", ""),
        home,
        &rel,
        "",
    );
    assert!(
        !ok && out.contains("not published for") && !out.contains("prerelease"),
        "{out}"
    );
    assert!(!installed());
}

/// A GitHub-shaped releases list entry whose assets are in the release directory `dir`.
fn index_entry(tag: &str, prerelease: bool, draft: bool, dir: &Path) -> serde_json::Value {
    let assets: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .map(|p| {
            serde_json::json!({
                "name": p.file_name().unwrap().to_str().unwrap(),
                "browser_download_url": format!("file://{}", p.display()),
            })
        })
        .collect();
    serde_json::json!({"tag_name": tag, "prerelease": prerelease, "draft": draft, "assets": assets})
}

#[test]
fn self_update_is_disabled_for_a_source_build() {
    let mut t = TestEnv::new();
    let index = t.root.path().join("missing-index.json");
    t.set(
        "DOTWARDEN_RELEASE_INDEX",
        format!("file://{}", index.display()),
    );
    let o = t.dw(&["self-update", "--check"]);
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("self-update is disabled") && err.contains("not installed by install.sh"),
        "{err}"
    );
    let o = t.dw(&["self-update", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["error"]["code"], 1);
}

#[test]
fn self_update_checks_updates_prereleases_rolls_back_and_refuses_a_bad_download() {
    let mut t = TestEnv::new();
    let base = t.root.path().canonicalize().unwrap();
    let bundle_dir = built(&base.join("out"));
    let v100 = release(&base.join("v1.0.0"), &[&repack(&bundle_dir, "1.0.0")]);
    let (ok, out) = run_install(
        "/bin/sh",
        &install_sh(&v100, "1.0.0", ""),
        &t.home,
        &v100,
        "",
    );
    assert!(ok, "{out}");

    let v101 = release(&base.join("v1.0.1"), &[&repack(&bundle_dir, "1.0.1")]);
    let rc = release(
        &base.join("v1.1.0-rc.1"),
        &[&repack(&bundle_dir, "1.1.0-rc.1")],
    );
    // 1.2.0's archive does not match its SHA256SUMS.
    let bad = release(
        &base.join("v1.2.0"),
        &[&fake_archive(&base.join("f"), "1.2.0", false)],
    );
    let bad_archive = bad.join(format!("dotwarden-1.2.0-{}.tar.gz", platform()));
    fs::write(&bad_archive, "garbage").unwrap();
    let index = base.join("index.json");
    let write_index = |entries: Vec<serde_json::Value>| {
        fs::write(&index, serde_json::Value::Array(entries).to_string()).unwrap();
    };
    write_index(vec![
        index_entry("v1.1.0-rc.1", true, false, &rc),
        index_entry("v1.0.1", false, false, &v101),
        index_entry("v1.0.0", false, false, &v100),
        index_entry("v9.0.0", false, true, &v101),
    ]);
    t.set(
        "DOTWARDEN_RELEASE_INDEX",
        format!("file://{}", index.display()),
    );
    let dw = t.home.join(".local/bin/dw");
    let dw = dw.to_str().unwrap();
    let root = t.home.join(".local/share/dotwarden");
    let run = |args: &[&str]| {
        let o = t.run(dw, args);
        let text = String::from_utf8_lossy(&o.stdout).into_owned();
        assert!(
            o.status.success(),
            "{args:?}: {}{text}",
            String::from_utf8_lossy(&o.stderr)
        );
        text
    };
    let json = |args: &[&str]| -> serde_json::Value {
        let mut a = args.to_vec();
        a.push("--json");
        serde_json::from_str(&run(&a)).unwrap()
    };

    let v = json(&["self-update", "--check"]);
    assert_eq!(
        (&v["current"], &v["latest"], &v["update_available"]),
        (&"1.0.0".into(), &"1.0.1".into(), &true.into()),
        "{v}"
    );
    assert_eq!(
        json(&["self-update", "--check", "--pre"])["latest"],
        "1.1.0-rc.1"
    );
    assert!(run(&["self-update", "--check"]).contains("1.0.1 is available"));

    // An agent may look but not update.
    let agent = |args: &[&str]| {
        Command::new(dw)
            .args(args)
            .env_clear()
            .envs(&t.env)
            .env("DOTWARDEN_AGENT", "claude")
            .output()
            .unwrap()
    };
    assert!(agent(&["self-update", "--check"]).status.success());
    assert!(agent(&["self-update", "--dry-run"]).status.success());
    let o = agent(&["self-update", "--json"]);
    assert_eq!(o.status.code(), Some(3));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["error"]["kind"], "needs_approval", "{v}");
    assert_eq!(agent(&["self-update", "--rollback"]).status.code(), Some(3));
    assert_eq!(link(&root.join("current")), "releases/1.0.0");

    let v = json(&["self-update", "--dry-run"]);
    assert_eq!(
        (&v["action"], &v["to"], &v["dry_run"]),
        (&"update".into(), &"1.0.1".into(), &true.into())
    );
    assert_eq!(link(&root.join("current")), "releases/1.0.0");
    assert!(!root.join("releases/1.0.1").exists());

    // An interrupted update's work directory is swept.
    fs::create_dir_all(root.join(".self-update-stale/x")).unwrap();
    let out = run(&["self-update"]);
    assert!(out.contains("Updated dotwarden 1.0.0 -> 1.0.1"), "{out}");
    assert!(!root.join(".self-update-stale").exists());
    assert_eq!(link(&root.join("current")), "releases/1.0.1");
    assert_eq!(link(&root.join("previous")), "releases/1.0.0");
    assert!(run(&["self-update"]).contains("is up to date"));

    // A prerelease update keeps only current and previous of the releases;
    // what is not named as a version is not its to remove.
    for d in ["notes", ".tmp.abc123"] {
        fs::create_dir_all(root.join("releases").join(d)).unwrap();
    }
    let v = json(&["self-update", "--pre"]);
    assert_eq!(
        (&v["to"], &v["removed"]),
        (&"1.1.0-rc.1".into(), &serde_json::json!(["1.0.0"])),
        "{v}"
    );
    assert_eq!(link(&root.join("current")), "releases/1.1.0-rc.1");
    assert_eq!(link(&root.join("previous")), "releases/1.0.1");
    let mut left: Vec<_> = fs::read_dir(root.join("releases"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    left.sort();
    assert_eq!(left, [".tmp.abc123", "1.0.1", "1.1.0-rc.1", "notes"]);

    let out = run(&["self-update", "--rollback"]);
    assert!(
        out.contains("Rolled back dotwarden 1.1.0-rc.1 -> 1.0.1"),
        "{out}"
    );
    assert_eq!(link(&root.join("current")), "releases/1.0.1");
    assert_eq!(link(&root.join("previous")), "releases/1.1.0-rc.1");

    // A download that does not match the release's checksums changes nothing.
    write_index(vec![index_entry("v1.2.0", false, false, &bad)]);
    let o = t.run(dw, &["self-update"]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        !o.status.success() && err.contains("checksum mismatch"),
        "{err}"
    );
    assert_eq!(link(&root.join("current")), "releases/1.0.1");
    assert!(!root.join("releases/1.2.0").exists());
    let stray = fs::read_dir(&root).unwrap().filter(|e| {
        e.as_ref()
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with('.')
    });
    assert_eq!(stray.count(), 0);
}
