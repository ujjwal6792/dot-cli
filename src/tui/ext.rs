//! The programs `e`, `o` and `y` hand a file to (spec §10): `$VISUAL` or
//! `$EDITOR`, the system opener and the clipboard. `DOTWARDEN_OPENER` and
//! `DOTWARDEN_CLIPBOARD` replace the last two (tests put a recording script
//! there); every variable is read from the store's environment.

use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;

use crate::paths::Env;
use crate::store::Store;

fn var<'a>(env: &'a Env, key: &str) -> Option<&'a std::ffi::OsString> {
    env.get(OsStr::new(key)).filter(|v| !v.is_empty())
}

/// `sh -c '<script> "$1"' sh <path>`: the variable may carry arguments.
fn shell(script: &std::ffi::OsString, path: &Path, env: &Env) -> Command {
    let mut s = script.clone();
    s.push(" \"$1\"");
    let mut cmd = Command::new("sh");
    cmd.arg("-c").arg(s).arg("sh").arg(path);
    cmd.env_clear().envs(env);
    cmd
}

/// The editor for `path`: the `editor` preference, else `$VISUAL`, else
/// `$EDITOR`, else `vi` (found on the store's `PATH`, as the conflict view's
/// editor does).
pub fn editor(store: &Store, path: &Path) -> Command {
    shell(&crate::prefs::editor(store), path, store.env())
}

/// The program `G` hands the terminal to.
pub const LAZYGIT: &str = "lazygit";

/// lazygit opened on the repository, found on the store's `PATH`; `None` when
/// it is not installed.
pub fn lazygit(store: &Store) -> Option<Command> {
    let env = store.env();
    let program = var(env, "PATH").and_then(|p| {
        std::env::split_paths(p)
            .map(|d| d.join(LAZYGIT))
            .find(|c| c.is_file())
    })?;
    let repo = store.repo();
    let mut cmd = Command::new(program);
    cmd.arg("-p").arg(&repo).current_dir(&repo);
    cmd.env_clear().envs(env);
    Some(cmd)
}

/// A program found on `PATH`.
fn on_path(env: &Env, name: &str) -> bool {
    var(env, "PATH").is_some_and(|p| std::env::split_paths(p).any(|d| d.join(name).is_file()))
}

/// What opens a file on `os`: `DOTWARDEN_OPENER`, else `open` (macOS) or
/// `xdg-open` (Linux) when it is on `PATH`. The arguments come before the path.
pub fn opener(env: &Env, os: &str, found: impl Fn(&str) -> bool) -> Option<Vec<String>> {
    if let Some(v) = var(env, "DOTWARDEN_OPENER") {
        return Some(vec![v.to_string_lossy().into_owned()]);
    }
    let name = match os {
        "macos" => "open",
        _ => "xdg-open",
    };
    found(name).then(|| vec![name.to_string()])
}

/// What takes text on stdin into the clipboard: `DOTWARDEN_CLIPBOARD`, else
/// `pbcopy` (macOS), `wl-copy` (Wayland) or `xclip` (X11) when on `PATH`.
pub fn clipboard(env: &Env, os: &str, found: impl Fn(&str) -> bool) -> Option<Vec<String>> {
    if let Some(v) = var(env, "DOTWARDEN_CLIPBOARD") {
        return Some(vec![v.to_string_lossy().into_owned()]);
    }
    let options: &[&[&str]] = match os {
        "macos" => &[&["pbcopy"]],
        _ if var(env, "WAYLAND_DISPLAY").is_some() => {
            &[&["wl-copy"], &["xclip", "-selection", "clipboard"]]
        }
        _ => &[&["xclip", "-selection", "clipboard"], &["wl-copy"]],
    };
    options
        .iter()
        .find(|o| found(o[0]))
        .map(|o| o.iter().map(|s| s.to_string()).collect())
}

/// Build the command: a single word from a variable goes through `sh` (it may
/// carry arguments); a default program runs as is.
fn command(env: &Env, argv: &[String], injected: bool, path: Option<&Path>) -> Command {
    if injected {
        let script = std::ffi::OsString::from(&argv[0]);
        return match path {
            Some(p) => shell(&script, p, env),
            None => {
                let mut cmd = Command::new("sh");
                cmd.arg("-c").arg(script).env_clear().envs(env);
                cmd
            }
        };
    }
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..]);
    if let Some(p) = path {
        cmd.arg(p);
    }
    cmd.env_clear().envs(env);
    cmd
}

/// Open `path` with the system opener; the message for the footer.
pub fn open(store: &Store, path: &Path) -> anyhow::Result<String> {
    let env = store.env();
    let Some(argv) = opener(env, std::env::consts::OS, |n| on_path(env, n)) else {
        anyhow::bail!("no opener found: install xdg-utils, or set DOTWARDEN_OPENER");
    };
    let injected = var(env, "DOTWARDEN_OPENER").is_some();
    let out = crate::exec::run(command(env, &argv, injected, Some(path)), None)?;
    if !out.success() {
        anyhow::bail!(
            "{} could not open {}: {}",
            argv[0],
            crate::paths::tilde(&store.dirs.home, path),
            out.stderr.trim()
        );
    }
    Ok(format!(
        "Opened {}",
        crate::paths::tilde(&store.dirs.home, path)
    ))
}

/// Put `text` on the clipboard; the message for the footer.
pub fn copy(store: &Store, text: &str) -> anyhow::Result<String> {
    let env = store.env();
    let Some(argv) = clipboard(env, std::env::consts::OS, |n| on_path(env, n)) else {
        anyhow::bail!(
            "no clipboard tool found: install wl-clipboard or xclip, or set DOTWARDEN_CLIPBOARD"
        );
    };
    let injected = var(env, "DOTWARDEN_CLIPBOARD").is_some();
    let cmd = command(env, &argv, injected, None);
    let out = crate::exec::run_with_input(cmd, Some(text.as_bytes().to_vec()), None)?;
    if !out.success() {
        anyhow::bail!("{} failed: {}", argv[0], out.stderr.trim());
    }
    Ok(format!("Copied {text}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Env {
        pairs
            .iter()
            .map(|(k, v)| ((*k).into(), (*v).into()))
            .collect()
    }

    #[test]
    fn linux_opens_with_xdg_open_and_says_so_when_it_is_missing() {
        let e = env(&[]);
        assert_eq!(
            opener(&e, "linux", |n| n == "xdg-open"),
            Some(vec!["xdg-open".to_string()])
        );
        assert_eq!(opener(&e, "linux", |_| false), None);
        assert_eq!(
            opener(&e, "macos", |n| n == "open"),
            Some(vec!["open".to_string()])
        );
    }

    #[test]
    fn linux_copies_with_wl_copy_on_wayland_else_xclip() {
        let wayland = env(&[("WAYLAND_DISPLAY", "wayland-0")]);
        let both = |_: &str| true;
        assert_eq!(
            clipboard(&wayland, "linux", both),
            Some(vec!["wl-copy".to_string()])
        );
        assert_eq!(
            clipboard(&env(&[]), "linux", both),
            Some(vec![
                "xclip".to_string(),
                "-selection".into(),
                "clipboard".into()
            ])
        );
        assert_eq!(
            clipboard(&wayland, "linux", |n| n == "xclip").map(|v| v[0].clone()),
            Some("xclip".to_string())
        );
        assert_eq!(clipboard(&env(&[]), "linux", |_| false), None);
    }
}
