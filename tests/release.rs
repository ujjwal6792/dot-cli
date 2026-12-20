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
