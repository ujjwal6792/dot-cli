//! A diff styled for the pane it is drawn in (T37): the `diff_tool` filter or
//! the bundled delta, told the pane's width so its rules and headers fill it.

use crate::exec::CancelToken;
use crate::store::Store;

/// `plain` as ANSI-styled text laid out for `width` columns (`None`: the
/// tool's own default), or `None` when no tool is available or both fail.
pub fn styled(
    store: &Store,
    plain: &str,
    width: Option<u16>,
    cancel: Option<&CancelToken>,
) -> Option<String> {
    crate::changes::styled(store, plain, width, cancel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec;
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
