//! `dw self-update`: switch an install.sh install to another release (spec §2).
//!
//! An install lives in `~/.local/share/dotwarden` (always that literal path):
//!
//! ```text
//! releases/<version>/       one verified bundle per version
//! current -> releases/<v>   what ~/.local/bin/dotwarden and dw run
//! previous -> releases/<v>  what --rollback returns to
//! ```
//!
//! Releases are read from the GitHub releases list of the `dot-cli` repository
//! (or `$DOTWARDEN_RELEASE_INDEX`, a URL to a list of the same shape) and
//! downloaded with the system `curl`. Any other installation (a source build, a
//! package) has self-update disabled.

use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{Context, Result, bail};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::error::{DwError, Kind, refuse};
use crate::paths::Env;

pub const RELEASE_INDEX_ENV: &str = "DOTWARDEN_RELEASE_INDEX";
const RELEASE_INDEX: &str = "https://api.github.com/repos/ujjwal6792/dot-cli/releases";

#[derive(Debug, Clone, Copy, Default)]
pub struct Flags {
    pub check: bool,
    pub pre: bool,
    pub rollback: bool,
    pub dry_run: bool,
}

/// The bundle target this build runs on, named as in `toolchain/pins.env`.
pub fn platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "darwin-arm64"
    } else if cfg!(target_arch = "aarch64") {
        "linux-arm64"
    } else {
        "linux-amd64"
    }
}

/// A release version: `MAJOR.MINOR.PATCH[-PRERELEASE]`, ordered as semver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    core: [u64; 3],
    pre: Vec<String>,
    text: String,
}

impl Version {
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.strip_prefix('v').unwrap_or(s);
        let (core, pre): (&str, Vec<String>) = match s.split_once('-') {
            Some((c, p)) => (c, p.split('.').map(str::to_string).collect()),
            None => (s, Vec::new()),
        };
        // Identifiers are `[0-9A-Za-z-]+`, so a version is always a plain directory name.
        let ident =
            |i: &str| !i.is_empty() && i.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
        let digits = |n: &str| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
        if !pre.iter().all(|i| ident(i)) {
            return None;
        }
        let nums: Vec<u64> = core
            .split('.')
            .map(|n| digits(n).then(|| n.parse().ok()).flatten())
            .collect::<Option<_>>()?;
        let core: [u64; 3] = nums.try_into().ok()?;
        Some(Self {
            core,
            pre,
            text: s.to_string(),
        })
    }

    pub fn is_pre(&self) -> bool {
        !self.pre.is_empty()
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        fn ident(a: &str, b: &str) -> Ordering {
            match (a.parse::<u64>(), b.parse::<u64>()) {
                (Ok(x), Ok(y)) => x.cmp(&y),
                (Ok(_), Err(_)) => Ordering::Less,
                (Err(_), Ok(_)) => Ordering::Greater,
                (Err(_), Err(_)) => a.cmp(b),
            }
        }
        self.core
            .cmp(&other.core)
            .then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => {
                    for (a, b) in self.pre.iter().zip(&other.pre) {
                        let o = ident(a, b);
                        if o != Ordering::Equal {
                            return o;
                        }
                    }
                    self.pre.len().cmp(&other.pre.len())
                }
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// An install.sh install, found from the running binary.
#[derive(Debug)]
pub struct Install {
    pub root: PathBuf,
    pub current: Version,
    pub previous: Option<Version>,
}

/// `~/.local/share/dotwarden`, the install root of install.sh.
pub fn install_root(env: &Env) -> Option<PathBuf> {
    env.get(std::ffi::OsStr::new("HOME"))
        .map(|h| Path::new(h).join(".local/share/dotwarden"))
}

/// The install `exe` (resolved) belongs to: it must be
/// `<root>/releases/<version>/bin/dotwarden` with `<root>/current` beside `releases/`.
pub fn locate(root: &Path, exe: &Path) -> Option<Install> {
    let releases = root.join("releases").canonicalize().ok()?;
    let rel = exe.strip_prefix(&releases).ok()?;
    let parts: Vec<_> = rel.iter().map(|p| p.to_str()).collect::<Option<_>>()?;
    let [_, "bin", "dotwarden"] = parts.as_slice() else {
        return None;
    };
    let current = link_version(&root.join("current"))?;
    Some(Install {
        root: root.to_path_buf(),
        current,
        previous: link_version(&root.join("previous")),
    })
}

/// The version a `current`/`previous` link points at (`releases/<v>`).
fn link_version(link: &Path) -> Option<Version> {
    let target = fs::read_link(link).ok()?;
    if !link.parent()?.join(&target).is_dir() {
        return None;
    }
    Version::parse(target.file_name()?.to_str()?)
}

fn disabled(exe: &Path) -> anyhow::Error {
    refuse(format!(
        "self-update is disabled: this dotwarden ({}) was not installed by install.sh. \
         Update a source build with `git pull` and `cargo build`, or a package with its \
         package manager",
        exe.display()
    ))
}

/// One release from the index: its version and where its assets are.
#[derive(Debug, Clone)]
pub struct Release {
    pub version: Version,
    pub archive_url: String,
    pub sums_url: String,
}

/// The newest release in a GitHub releases list that publishes `platform`;
/// drafts never, prereleases only with `pre`.
pub fn newest(index: &serde_json::Value, platform: &str, pre: bool) -> Option<Release> {
    index
        .as_array()?
        .iter()
        .filter(|r| r["draft"] != true)
        .filter_map(|r| {
            let version = Version::parse(r["tag_name"].as_str()?)?;
            if (r["prerelease"] == true || version.is_pre()) && !pre {
                return None;
            }
            let asset = |name: &str| {
                r["assets"].as_array()?.iter().find_map(|a| {
                    (a["name"] == name)
                        .then(|| a["browser_download_url"].as_str().map(String::from))?
                })
            };
            Some(Release {
                archive_url: asset(&archive_name(&version, platform))?,
                sums_url: asset("SHA256SUMS")?,
                version,
            })
        })
        .max_by(|a, b| a.version.cmp(&b.version))
}

fn archive_name(v: &Version, platform: &str) -> String {
    format!("dotwarden-{v}-{platform}.tar.gz")
}

/// Downloads `url` to `to`: only over https unless the releases list is overridden.
fn curl(url: &str, to: &Path, local: bool) -> Result<()> {
    let out = Command::new("curl")
        .args([
            "-fsSL",
            "--proto",
            if local { "=https,file" } else { "=https" },
            "-H",
            "Accept: application/vnd.github+json",
        ])
        .arg("-o")
        .arg(to)
        .arg(url)
        .output()
        .context("running curl (self-update needs curl)")?;
    if !out.status.success() {
        bail!(
            "cannot download {url}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

fn sha256_hex(path: &Path) -> Result<String> {
    let data = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    Ok(Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// The SHA-256 a `sha256sum`-format manifest lists for `name`.
fn listed_sum(manifest: &str, name: &str) -> Option<String> {
    manifest.lines().find_map(|l| {
        let (sum, file) = l.split_once(' ')?;
        (file.trim_start_matches([' ', '*']) == name).then(|| sum.to_string())
    })
}

/// Check every file a bundle's own `SHA256SUMS` lists, which must include the binary.
fn verify_bundle(dir: &Path) -> Result<()> {
    let manifest = fs::read_to_string(dir.join("SHA256SUMS"))
        .with_context(|| format!("{} has no SHA256SUMS", dir.display()))?;
    if listed_sum(&manifest, "bin/dotwarden").is_none() {
        bail!("{}/SHA256SUMS does not list bin/dotwarden", dir.display());
    }
    for line in manifest.lines() {
        let Some((sum, file)) = line.split_once("  ") else {
            bail!("malformed line in {}/SHA256SUMS", dir.display());
        };
        let rel = Path::new(file);
        if rel.is_absolute() || rel.components().any(|c| c.as_os_str() == "..") {
            bail!(
                "{}/SHA256SUMS names a path outside the bundle",
                dir.display()
            );
        }
        if sha256_hex(&dir.join(rel))? != sum {
            bail!("{file} does not match the bundle's manifest");
        }
    }
    Ok(())
}

/// Point `<root>/<name>` at `releases/<v>` by renaming a fresh link over it.
fn point(root: &Path, name: &str, v: &Version) -> Result<()> {
    let tmp = root.join(format!(".{name}.new"));
    let _ = fs::remove_file(&tmp);
    std::os::unix::fs::symlink(Path::new("releases").join(v.to_string()), &tmp)?;
    fs::rename(&tmp, root.join(name))?;
    Ok(())
}

/// Release directories other than `keep`; anything not named as a version stays.
fn others(root: &Path, keep: &[&Version]) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for e in fs::read_dir(root.join("releases"))? {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        let versioned = Version::parse(&name).is_some_and(|v| v.text == name);
        if !versioned || !e.file_type()?.is_dir() {
            continue;
        }
        if !keep.iter().any(|v| v.to_string() == name) {
            out.push(name);
        }
    }
    out.sort();
    Ok(out)
}

#[derive(Debug, Serialize)]
struct Outcome {
    dry_run: bool,
    action: &'static str,
    channel: &'static str,
    platform: &'static str,
    current: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    latest: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    update_available: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    to: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    previous: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    removed: Vec<String>,
}

pub fn run(env: &Env, flags: Flags) -> Result<ExitCode> {
    let exe = std::env::current_exe()?;
    let exe = exe.canonicalize().unwrap_or(exe);
    let install = install_root(env)
        .and_then(|root| locate(&root, &exe))
        .ok_or_else(|| disabled(&exe))?;
    if !(flags.check || flags.dry_run) && crate::agent::name(env).is_some() {
        return Err(DwError::new(
            Kind::NeedsApproval,
            "needs a human: an agent cannot replace dotwarden (--check and --dry-run only look)",
        )
        .into());
    }
    let outcome = if flags.rollback {
        rollback(&install, flags.dry_run)?
    } else {
        update(env, &install, flags)?
    };
    if crate::cmds::json() {
        crate::cmds::print_json(&outcome)?;
    } else {
        print!("{}", human(&outcome));
    }
    Ok(ExitCode::SUCCESS)
}

fn rollback(install: &Install, dry_run: bool) -> Result<Outcome> {
    let Some(prev) = &install.previous else {
        return Err(refuse(
            "nothing to roll back to: there is no previous version beside current".into(),
        ));
    };
    if !dry_run {
        point(&install.root, "previous", &install.current)?;
        point(&install.root, "current", prev)?;
    }
    Ok(Outcome {
        dry_run,
        action: "rollback",
        channel: if prev.is_pre() { "pre" } else { "stable" },
        platform: platform(),
        current: install.current.to_string(),
        latest: None,
        update_available: None,
        to: Some(prev.to_string()),
        previous: Some(install.current.to_string()),
        removed: Vec::new(),
    })
}

fn update(env: &Env, install: &Install, flags: Flags) -> Result<Outcome> {
    let root = &install.root;
    sweep(root);
    let work = tempfile::Builder::new()
        .prefix(".self-update-")
        .tempdir_in(root)?;
    let custom = env
        .get(std::ffi::OsStr::new(RELEASE_INDEX_ENV))
        .map(|s| s.to_string_lossy().into_owned());
    let local = custom.is_some();
    let index_url = custom.unwrap_or_else(|| RELEASE_INDEX.to_string());
    let index_path = work.path().join("index.json");
    curl(&index_url, &index_path, local)?;
    let index: serde_json::Value = serde_json::from_slice(&fs::read(&index_path)?)
        .with_context(|| format!("{index_url} is not a releases list"))?;
    let latest = newest(&index, platform(), flags.pre);
    let mut outcome = Outcome {
        dry_run: flags.dry_run,
        action: "none",
        channel: if flags.pre { "pre" } else { "stable" },
        platform: platform(),
        current: install.current.to_string(),
        latest: latest.as_ref().map(|r| r.version.to_string()),
        update_available: None,
        to: None,
        previous: install.previous.as_ref().map(ToString::to_string),
        removed: Vec::new(),
    };
    let newer = latest.filter(|r| r.version > install.current);
    if flags.check {
        outcome.action = "check";
        outcome.update_available = Some(newer.is_some());
        return Ok(outcome);
    }
    let Some(release) = newer else {
        return Ok(outcome);
    };
    let v = &release.version;
    outcome.action = "update";
    outcome.to = Some(v.to_string());
    outcome.previous = Some(install.current.to_string());
    outcome.removed = others(root, &[v, &install.current])?;
    if flags.dry_run {
        return Ok(outcome);
    }

    let name = archive_name(v, platform());
    let sums = work.path().join("SHA256SUMS");
    curl(&release.sums_url, &sums, local)?;
    let want = listed_sum(&fs::read_to_string(&sums)?, &name)
        .ok_or_else(|| refuse(format!("the release's SHA256SUMS does not list {name}")))?;
    let archive = work.path().join(&name);
    curl(&release.archive_url, &archive, local)?;
    let got = sha256_hex(&archive)?;
    if got != want {
        return Err(refuse(format!(
            "checksum mismatch for {name} (expected {want}, got {got}); nothing was changed"
        )));
    }
    let dest = root.join("releases").join(v.to_string());
    if dest.is_dir() {
        verify_bundle(&dest).with_context(|| format!("{} is damaged", dest.display()))?;
    } else {
        let unpacked = work.path().join("unpacked");
        fs::create_dir(&unpacked)?;
        let ok = Command::new("tar")
            .arg("-xzf")
            .arg(&archive)
            .arg("-C")
            .arg(&unpacked)
            .status()
            .context("running tar")?;
        if !ok.success() {
            bail!("cannot unpack {name}");
        }
        let bundle = unpacked.join(name.trim_end_matches(".tar.gz"));
        verify_bundle(&bundle).context("the download is damaged; nothing was changed")?;
        fs::rename(&bundle, &dest)?;
    }
    point(root, "previous", &install.current)?;
    point(root, "current", v)?;
    // `current` has switched: a release that cannot be removed only warns.
    outcome.removed.retain(|old| {
        let dir = root.join("releases").join(old);
        let gone = fs::remove_dir_all(&dir);
        if let Err(e) = &gone {
            eprintln!("warning: cannot remove {}: {e}", dir.display());
        }
        gone.is_ok()
    });
    Ok(outcome)
}

/// Removes the work directories of earlier self-updates that were interrupted.
fn sweep(root: &Path) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for e in entries.flatten() {
        if e.file_name().to_string_lossy().starts_with(".self-update-") {
            let _ = fs::remove_dir_all(e.path());
        }
    }
}

fn human(o: &Outcome) -> String {
    let latest = o.latest.as_deref();
    let channel = if o.channel == "pre" {
        "release or prerelease"
    } else {
        "release"
    };
    match o.action {
        "check" if o.update_available == Some(true) => format!(
            "dotwarden {} is installed; {} is available.\nUpdate with: dw self-update{}\n",
            o.current,
            latest.unwrap_or_default(),
            if o.channel == "pre" { " --pre" } else { "" }
        ),
        "check" | "none" => match latest {
            Some(l) => format!(
                "dotwarden {} is up to date (newest {channel} for {}: {l}).\n",
                o.current, o.platform
            ),
            None => format!(
                "dotwarden {} is up to date: no {channel} is published for {}{}.\n",
                o.current,
                o.platform,
                if o.channel == "pre" {
                    ""
                } else {
                    " (prereleases need --pre)"
                }
            ),
        },
        "rollback" => format!(
            "{} dotwarden {} -> {}; {} stays as the previous version.\n",
            if o.dry_run {
                "Would roll back"
            } else {
                "Rolled back"
            },
            o.current,
            o.to.as_deref().unwrap_or_default(),
            o.current
        ),
        _ => {
            let to = o.to.as_deref().unwrap_or_default();
            let mut s = if o.dry_run {
                format!(
                    "Would update dotwarden {} -> {to}: download and verify \
                     dotwarden-{to}-{}.tar.gz, switch ~/.local/share/dotwarden/current to it \
                     and keep {} for `dw self-update --rollback`.\n",
                    o.current, o.platform, o.current
                )
            } else {
                format!(
                    "Updated dotwarden {} -> {to}. {} stays for `dw self-update --rollback`.\n",
                    o.current, o.current
                )
            };
            if !o.removed.is_empty() {
                s += &format!(
                    "{} older versions: {}\n",
                    if o.dry_run { "Would remove" } else { "Removed" },
                    o.removed.join(", ")
                );
            }
            s
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn versions_order_as_semver() {
        let order = [
            "1.0.0-rc.2",
            "1.0.0-rc.10",
            "1.0.0",
            "1.0.1",
            "1.1.0-rc.1",
            "1.10.0",
        ];
        for w in order.windows(2) {
            assert!(v(w[0]) < v(w[1]), "{} < {}", w[0], w[1]);
        }
        assert_eq!(v("v1.2.3").to_string(), "1.2.3");
        assert!(Version::parse("1.2").is_none() && Version::parse("x.1.2").is_none());
        for bad in [
            "1.0.0-rc/1",
            "1.0.0-rc..1",
            "1.0.0-",
            "1.0.0-rc.1+b",
            "+1.0.0",
            "1.0.0-../x",
        ] {
            assert!(Version::parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn newest_skips_drafts_prereleases_without_pre_and_releases_without_the_platform() {
        let rel = |tag: &str, pre: bool, draft: bool, plat: &str| {
            serde_json::json!({
                "tag_name": tag, "prerelease": pre, "draft": draft,
                "assets": [
                    {"name": format!("dotwarden-{}-{plat}.tar.gz", &tag[1..]), "browser_download_url": format!("u/{tag}")},
                    {"name": "SHA256SUMS", "browser_download_url": format!("s/{tag}")}
                ]
            })
        };
        let index = serde_json::json!([
            rel("v1.0.0", false, false, "darwin-arm64"),
            rel("v1.0.1", false, false, "darwin-arm64"),
            rel("v1.1.0", false, false, "linux-amd64"),
            rel("v1.2.0-rc.1", true, false, "darwin-arm64"),
            rel("v9.0.0", false, true, "darwin-arm64"),
        ]);
        let stable = newest(&index, "darwin-arm64", false).unwrap();
        assert_eq!(stable.version.to_string(), "1.0.1");
        assert_eq!(
            (stable.archive_url.as_str(), stable.sums_url.as_str()),
            ("u/v1.0.1", "s/v1.0.1")
        );
        assert_eq!(
            newest(&index, "darwin-arm64", true)
                .unwrap()
                .version
                .to_string(),
            "1.2.0-rc.1"
        );
        assert_eq!(
            newest(&index, "linux-amd64", false)
                .unwrap()
                .version
                .to_string(),
            "1.1.0"
        );
        assert!(newest(&index, "linux-arm64", true).is_none());
    }

    #[test]
    fn only_a_binary_inside_releases_with_current_is_an_install() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        let bin = root.join("releases/1.0.0/bin");
        fs::create_dir_all(&bin).unwrap();
        let exe = bin.join("dotwarden");
        fs::write(&exe, "").unwrap();
        assert!(locate(&root, &exe).is_none(), "no current link");
        std::os::unix::fs::symlink("releases/1.0.0", root.join("current")).unwrap();
        let i = locate(&root, &exe).unwrap();
        assert_eq!((i.current.to_string(), i.previous), ("1.0.0".into(), None));
        assert!(locate(&root, Path::new("/usr/local/bin/dotwarden")).is_none());
        assert!(locate(&root, &root.join("releases/1.0.0/dotwarden")).is_none());
    }
}
