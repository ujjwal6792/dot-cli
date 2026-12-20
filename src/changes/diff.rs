//! Diffs of the changes, and their colouring.

use super::*;

#[derive(Debug, Serialize)]
pub struct FileDiff {
    pub path: String,
    pub state: State,
    pub diff: String,
}

pub(crate) fn unified(label: &str, old: Option<&str>, new: Option<&str>) -> String {
    let mut out = format!("diff --git a/{label} b/{label}\n");
    if old.is_none() {
        out.push_str("new file mode 100644\n");
    }
    if new.is_none() {
        out.push_str("deleted file mode 100644\n");
    }
    if old.is_some_and(|s| s.contains('\0')) || new.is_some_and(|s| s.contains('\0')) {
        out.push_str(&format!("Binary files a/{label} and b/{label} differ\n"));
        return out;
    }
    let a = old.map_or("/dev/null".to_string(), |_| format!("a/{label}"));
    let b = new.map_or("/dev/null".to_string(), |_| format!("b/{label}"));
    let text = similar::TextDiff::from_lines(old.unwrap_or(""), new.unwrap_or(""))
        .unified_diff()
        .context_radius(3)
        .header(&a, &b)
        .to_string();
    out.push_str(&text);
    out
}

fn home_text(path: &Path) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() {
        return Some(fs::read_link(path).ok()?.to_string_lossy().into_owned());
    }
    fs::read(path)
        .ok()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// Plain unified diffs of the Local, New and Staged changes under `sel`, and of
/// the files of a restore under review. Repository files only without `sel`.
pub fn diff(store: &Store, sel: Option<&[String]>) -> Result<Vec<FileDiff>> {
    let mut out: Vec<FileDiff> = diffs(store, |c| match c.place {
        Place::Repository => sel.is_none(),
        Place::Home => selected(sel, &c.path),
    })?
    .into_iter()
    .map(|(_, d)| d)
    .collect();
    for c in crate::restores::list(store)? {
        if selected(sel, &c.path) {
            out.push(FileDiff {
                path: crate::home_paths::tilde(&c.path),
                state: if c.conflict {
                    State::Conflict
                } else {
                    State::Incoming
                },
                diff: crate::restores::preview(store, &c.path)?,
            });
        }
    }
    Ok(out)
}

/// The plain diff of one Local, New or Staged change, found by its place and
/// path; empty when only the mode or type changed.
pub fn diff_of(store: &Store, c: &Change) -> Result<String> {
    Ok(diffs(store, |d| d.place == c.place && d.path == c.path)?
        .into_iter()
        .filter(|(d, _)| d.state == c.state)
        .map(|(_, d)| d.diff)
        .collect())
}

/// The diffs of the changes `wanted` picks, each with its change.
fn diffs(store: &Store, wanted: impl Fn(&Change) -> bool) -> Result<Vec<(Change, FileDiff)>> {
    let repo = store.repo();
    let ctx = Ctx::load(store)?;
    let scan = scan(store, &ctx)?;
    let staged = staged_paths(store)?;
    let vars = crate::variants::Variants::read(&repo)?;
    let vchanges = crate::values::value_changes(store, &ctx, &scan.changes)?;
    let resolver = crate::values::Resolver::load(store)?;
    let known = crate::detect::known_pairs(store);
    let mut out = Vec::new();
    for c in &scan.changes {
        if !wanted(c) {
            continue;
        }
        let diff = match c.state {
            State::Local | State::New => {
                let old = scan.targets.get(&c.path).map(|t| t.text.clone());
                let new = home_text(&store.dirs.home.join(&c.path));
                let (old, new) = match new.as_deref().and_then(|h| {
                    crate::values::masked_diff(store, &ctx, &resolver, &vars, &c.path, h)
                }) {
                    Some((o, n)) => (Some(o), Some(n)),
                    None => (old, new),
                };
                unified(&c.path, old.as_deref(), new.as_deref())
            }
            State::Staged if c.place == Place::Repository => {
                git_literal(
                    store,
                    &[
                        "diff".as_ref(),
                        "--cached".as_ref(),
                        "--no-color".as_ref(),
                        "--".as_ref(),
                        OsStr::new(&c.path),
                    ],
                )?
                .stdout
            }
            State::Staged => {
                let mut parts = Vec::new();
                for (letter, p) in &staged {
                    if repo_target(&repo, &vars, p).is_none_or(|t| t != c.path) {
                        continue;
                    }
                    let old = (*letter != 'A')
                        .then(|| {
                            exec::run_ok(
                                {
                                    let mut cmd = store.git_command(&repo);
                                    cmd.args(["show", &format!("HEAD:{p}")]);
                                    cmd
                                },
                                None,
                            )
                            .ok()
                            .map(|o| o.stdout)
                        })
                        .flatten();
                    let new = (*letter != 'D')
                        .then(|| {
                            fs::read(repo.join(p))
                                .ok()
                                .map(|b| String::from_utf8_lossy(&b).into_owned())
                        })
                        .flatten();
                    parts.push((p.as_str(), old, new));
                }
                // A variant file has several staged sources; each is shown under its own name.
                let one = parts.len() == 1;
                parts
                    .iter()
                    .map(|(p, old, new)| {
                        let label = if one { c.path.as_str() } else { *p };
                        unified(label, old.as_deref(), new.as_deref())
                    })
                    .collect::<String>()
            }
            _ => continue,
        };
        let notes: String = vchanges
            .iter()
            .filter(|v| v.path == c.path)
            .map(|v| {
                if v.secret {
                    format!(
                        "# secret {} changed (staging updates {} in the vault)\n",
                        v.name, v.updates
                    )
                } else {
                    format!(
                        "# variable {} changed: {} → {} (staging updates {})\n",
                        v.name, v.from, v.to, v.updates
                    )
                }
            })
            .collect();
        out.push((
            c.clone(),
            FileDiff {
                path: c.shown(),
                state: c.state,
                diff: notes + &crate::detect::redact(&diff, &known),
            },
        ));
    }
    Ok(out)
}

/// [`styled`] at the tool's own width.
pub fn through_delta(
    store: &Store,
    plain: &str,
    cancel: Option<&exec::CancelToken>,
) -> Option<String> {
    styled(store, plain, None, cancel)
}

/// `plain` as ANSI-styled text, from the `diff_tool` preference (a filter that
/// reads the diff on stdin) or else the bundled delta, laid out for `width` columns (`None`: the
/// tool's own default), or `None` when no tool is available or both fail.
pub fn styled(
    store: &Store,
    plain: &str,
    width: Option<u16>,
    cancel: Option<&exec::CancelToken>,
) -> Option<String> {
    let prefs = crate::prefs::Prefs::load(store);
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
    let terminal = theme == crate::prefs::Theme::Terminal;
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

/// `text` with every colour reduced to the terminal's own 16: 256-colour
/// codes below 16 become the plain ones, other 256-colour and RGB codes go.
pub fn ansi16(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("\x1b[") {
        out.push_str(&rest[..at]);
        let seq = &rest[at + 2..];
        let Some(end) = seq.find(|c: char| !(c.is_ascii_digit() || c == ';')) else {
            out.push_str(&rest[at..]);
            return out;
        };
        if seq.as_bytes()[end] != b'm' {
            out.push_str(&rest[at..at + 2 + end + 1]);
            rest = &seq[end + 1..];
            continue;
        }
        let params: Vec<&str> = seq[..end].split(';').collect();
        let mut kept: Vec<String> = Vec::new();
        let mut i = 0;
        while i < params.len() {
            let ground = match params[i] {
                "38" => Some(30),
                "48" => Some(40),
                _ => None,
            };
            match (ground, params.get(i + 1).copied()) {
                (Some(base), Some("5")) => {
                    let n: u32 = params
                        .get(i + 2)
                        .and_then(|p| p.parse().ok())
                        .unwrap_or(256);
                    match n {
                        0..=7 => kept.push((base + n).to_string()),
                        8..=15 => kept.push((base + 60 + n - 8).to_string()),
                        _ => {}
                    }
                    i += 3;
                }
                (Some(_), Some("2")) => i += 5,
                _ => {
                    kept.push(params[i].to_string());
                    i += 1;
                }
            }
        }
        if !kept.is_empty() {
            out.push_str(&format!("\x1b[{}m", kept.join(";")));
        }
        rest = &seq[end + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scripted::{Reply, Script};

    fn bare_store() -> Store {
        let home = tempfile::tempdir().unwrap().keep();
        let env = [("HOME", home.to_str().unwrap())]
            .iter()
            .map(|(k, v)| (k.into(), v.into()))
            .collect();
        let dirs = crate::paths::Dirs::from_env(&env).unwrap();
        Store::new(dirs, crate::toolchain::Toolchain::at("/nonexistent"), env)
    }

    #[test]
    fn the_delta_pipe_runs_through_the_seam() {
        let script = Script::new().on(&["--paging=never"], Reply::ok("\x1b[32mstyled\x1b[0m\n"));
        let shown = exec::with_runner(script, || through_delta(&bare_store(), "-a\n+b\n", None));
        assert_eq!(shown.as_deref(), Some("\x1b[32mstyled\x1b[0m\n"));
    }

    #[test]
    fn a_failing_delta_leaves_the_diff_unstyled() {
        let script = Script::new().on(&["--paging=never"], Reply::fail(2, "boom"));
        let shown = exec::with_runner(script, || through_delta(&bare_store(), "-a\n+b\n", None));
        assert_eq!(shown, None, "callers show the plain diff on None");
    }

    #[test]
    fn ansi16_keeps_the_terminals_colours_and_drops_the_rest() {
        let styled = "\x1b[38;5;1mred\x1b[0m \x1b[48;5;10mgreen\x1b[0m \x1b[38;5;99mx\x1b[38;2;1;2;3my\x1b[1;38;5;12mz\x1b[0m";
        assert_eq!(
            ansi16(styled),
            "\x1b[31mred\x1b[0m \x1b[102mgreen\x1b[0m xy\x1b[1;94mz\x1b[0m"
        );
    }

    #[test]
    fn unified_marks_new_and_deleted_files() {
        let n = unified("x", None, Some("hi\n"));
        assert!(n.contains("new file mode") && n.contains("--- /dev/null") && n.contains("+hi"));
        let d = unified("x", Some("hi\n"), None);
        assert!(
            d.contains("deleted file mode") && d.contains("+++ /dev/null") && d.contains("-hi")
        );
        assert!(unified("x", Some("a\0"), Some("b")).contains("Binary files"));
    }
}
