//! A diff styled for the pane it is drawn in (T37): the `diff_tool` filter or
//! the bundled delta, told the pane's width so its rules and headers fill it.

use crate::changes::ansi16;
use crate::exec::{self, CancelToken};
use crate::prefs::{Prefs, Theme};
use crate::store::Store;

/// `plain` as ANSI-styled text laid out for `width` columns (`None`: the
/// tool's own default), or `None` when no tool is available or both fail.
pub fn styled(
    store: &Store,
    plain: &str,
    width: Option<u16>,
    cancel: Option<&CancelToken>,
) -> Option<String> {
    let prefs = Prefs::load(store);
    if let Some(tool) = prefs.text("diff_tool") {
        let mut cmd = std::process::Command::new("sh");
        cmd.arg("-c").arg(tool).env_clear().envs(store.env());
        if let Some(w) = width {
            cmd.env("COLUMNS", w.to_string());
        }
        let shown = exec::run_with_input(cmd, Some(plain.as_bytes().to_vec()), cancel).ok();
        if let Some(out) = shown.filter(|o| o.success() && !o.stdout.trim().is_empty()) {
            return Some(out.stdout);
        }
    }
    let mut cmd = std::process::Command::new(store.tools.delta());
    let theme = prefs.theme();
    cmd.env_clear()
        .args(["--paging=never", "--no-gitconfig", "--true-color=never"])
        .arg(if theme.is_light() {
            "--light"
        } else {
            "--dark"
        });
    if let Some(w) = width {
        cmd.arg(format!("--width={w}"));
    }
    let terminal = theme == Theme::Terminal;
    if terminal {
        cmd.args([
            "--syntax-theme=none",
            "--minus-style=red",
            "--plus-style=green",
            "--minus-emph-style=red reverse",
            "--plus-emph-style=green reverse",
        ]);
    }
    let out = exec::run_with_input(cmd, Some(plain.as_bytes().to_vec()), cancel).ok()?;
    let styled = (out.success() && !out.stdout.trim().is_empty()).then_some(out.stdout)?;
    Some(if terminal { ansi16(&styled) } else { styled })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::Dirs;
    use crate::scripted::{Reply, Script};
    use crate::toolchain::Toolchain;

    #[test]
    fn delta_is_told_the_width_of_the_pane() {
        let home = tempfile::tempdir().unwrap();
        let env = [("HOME", home.path().to_str().unwrap())]
            .iter()
            .map(|(k, v)| (k.into(), v.into()))
            .collect();
        let dirs = Dirs::from_env(&env).unwrap();
        let store = Store::new(dirs, Toolchain::at("/nonexistent"), env);
        let script = Script::new().on(&["--width=57"], Reply::ok("styled\n"));
        let shown = exec::with_runner(script.clone(), || {
            styled(&store, "-a\n+b\n", Some(57), None)
        });
        assert_eq!(shown.as_deref(), Some("styled\n"));
        assert!(
            script.calls()[0].contains("--width=57"),
            "{:?}",
            script.calls()
        );
        let unsized_ = exec::with_runner(script, || styled(&store, "-a\n+b\n", None, None));
        assert_eq!(unsized_, None, "without a width delta gets no --width");
    }
}
