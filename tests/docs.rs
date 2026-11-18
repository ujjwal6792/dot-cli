//! The documentation stays true (T22): the README's first-backup walk runs, every
//! `dw` command in the docs parses, the exit-code table matches the code, the
//! docs keep to the glossary, and man pages and completions follow the CLI.
//!
//! Marking used by the walk test: the README's first-backup section sits between
//! `<!-- walk:start -->` and `<!-- walk:end -->`. In it, a fenced block holds one
//! command on a line starting with `$ ` followed by its output. The test runs the
//! commands in order in an isolated HOME on a pseudo-terminal, with
//! `git@github.com:you/dotfiles.git` replaced by a local bare repository. It answers
//! `dw init`'s two questions with `n` and Enter and every other question with `y`.
//! The `next:` line printed by each real run must equal the one in the README, and
//! that line must name the command that follows it (`URL` stands for the remote).

mod common;

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use common::TestEnv;

const README: &str = include_str!("../README.md");
const MIGRATING: &str = include_str!("../docs/guides/migrating-from-a-bare-repo.md");
const SECRETS: &str = include_str!("../docs/guides/secrets-and-the-vault.md");
const PLACEHOLDER_URL: &str = "git@github.com:you/dotfiles.git";

/// The lines inside fenced blocks of `text`.
fn fenced_lines(text: &str) -> Vec<&str> {
    let mut inside = false;
    let mut lines = Vec::new();
    for line in text.lines() {
        if line.starts_with("```") {
            inside = !inside;
        } else if inside {
            lines.push(line);
        }
    }
    lines
}

/// The words of every `$ ` command line in the fenced blocks, without leading
/// `NAME=value` words; the first word is checked to be `dw`.
fn dw_commands(text: &str) -> Vec<Vec<String>> {
    fenced_lines(text)
        .into_iter()
        .filter_map(|l| l.strip_prefix("$ "))
        .map(|l| {
            let words: Vec<String> = l
                .split_whitespace()
                .map(|w| w.trim_matches(['\'', '"']).to_string())
                .skip_while(|w| w.contains('=') && !w.starts_with('-'))
                .collect();
            assert_eq!(words.first().map(String::as_str), Some("dw"), "{l}");
            words
        })
        .collect()
}

fn next_line(output: &[&str]) -> Option<String> {
    let found: Vec<String> = output
        .iter()
        .filter_map(|l| l.trim_end().strip_prefix("next: "))
        .map(str::to_string)
        .collect();
    assert!(found.len() <= 1, "more than one next: line in {output:?}");
    found.into_iter().next()
}

#[test]
fn the_readme_first_backup_walk_runs_and_each_next_line_names_the_next_command() {
    let section = README
        .split("<!-- walk:start -->")
        .nth(1)
        .and_then(|s| s.split("<!-- walk:end -->").next())
        .expect("walk markers in README.md");
    // (command line, output lines) per step.
    let mut steps: Vec<(String, Vec<&str>)> = Vec::new();
    for line in fenced_lines(section) {
        match line.strip_prefix("$ ") {
            Some(cmd) => steps.push((cmd.to_string(), Vec::new())),
            None => steps
                .last_mut()
                .expect("output after a command")
                .1
                .push(line),
        }
    }
    assert!(
        steps.len() >= 4,
        "init, track, remote add and sync expected"
    );

    let t = TestEnv::new();
    fs::write(t.home.join(".zshrc"), "export EDITOR=vi\n").unwrap();
    let remote = t.root.path().join("remote.git");
    t.git(
        &t.home,
        &[
            "init",
            "--bare",
            "--quiet",
            "--initial-branch=main",
            remote.to_str().unwrap(),
        ],
    );

    for (i, (cmd, shown)) in steps.iter().enumerate() {
        let run = cmd.replace(PLACEHOLDER_URL, remote.to_str().unwrap());
        let words: Vec<&str> = run.split_whitespace().collect();
        assert_eq!(words[0], "dw", "{cmd}");
        let input = if words[1] == "init" { "n\n\n" } else { "y\n" };
        let (code, out) = t.dw_tty(&words[1..], input);
        assert_eq!(code, 0, "`{cmd}` failed:\n{out}");

        let real: Vec<&str> = out.lines().collect();
        let in_readme = next_line(shown);
        assert_eq!(next_line(&real), in_readme, "next: line of `{cmd}`");
        match (in_readme, steps.get(i + 1)) {
            (Some(next), Some((following, _))) => assert_eq!(
                next,
                following.replace(PLACEHOLDER_URL, "URL"),
                "the next: line of `{cmd}` is not the next command"
            ),
            (None, None) => {}
            (next, following) => panic!("`{cmd}`: next {next:?}, following {following:?}"),
        }
    }
    assert_eq!(
        t.git(&t.dirs().repo(), &["rev-parse", "HEAD"]),
        t.git(&remote, &["rev-parse", "main"]),
        "the walk's sync reached the remote"
    );
}

#[test]
fn every_dw_command_in_the_docs_parses_with_the_real_definition() {
    let mut count = 0;
    for (name, text) in [
        ("README.md", README),
        ("migrating-from-a-bare-repo.md", MIGRATING),
        ("secrets-and-the-vault.md", SECRETS),
    ] {
        for words in dw_commands(text) {
            let result = dotwarden::cli::command().try_get_matches_from(&words);
            assert!(
                result.is_ok(),
                "{name}: `{}`: {:?}",
                words.join(" "),
                result.err()
            );
            count += 1;
        }
    }
    assert!(count >= 20, "only {count} commands found");
}

#[test]
fn the_readme_exit_code_table_lists_the_codes_the_code_defines() {
    let section = README
        .split("## Exit codes")
        .nth(1)
        .expect("exit code section");
    let listed: BTreeSet<u8> = section
        .lines()
        .take_while(|l| !l.starts_with("## "))
        .filter_map(|l| {
            l.strip_prefix("| ")?
                .split(" |")
                .next()?
                .trim()
                .parse()
                .ok()
        })
        .collect();
    let defined: BTreeSet<u8> = std::iter::once(0)
        .chain(dotwarden::error::Kind::ALL.iter().map(|k| k.code()))
        .collect();
    assert_eq!(listed, defined);
}

#[test]
fn the_docs_use_the_glossary_and_no_storage_names() {
    let avoided = [
        "pending action",
        "sync state",
        "sync status",
        "managed file",
        "saved copy",
        "unsaved",
        "drift",
        "home/",
        "dot_",
        "spec §",
    ];
    for (name, text) in [
        ("README.md", README),
        ("migrating-from-a-bare-repo.md", MIGRATING),
        ("secrets-and-the-vault.md", SECRETS),
    ] {
        // `$HOME/` in the alias of the migration guide is a shell variable.
        let lower = text.to_lowercase().replace("$home/", "");
        for word in avoided {
            assert!(!lower.contains(word), "{name} uses {word:?}");
        }
        // chezmoi may be named in the README's opening and in the vault guide's
        // boundary section only.
        for section in text.split("\n## ") {
            let allowed = section.starts_with("Dotwarden\n")
                || section.starts_with("# Dotwarden\n")
                || section.starts_with("The honest boundary");
            if !allowed {
                assert!(
                    !section.to_lowercase().contains("chezmoi"),
                    "{name}: chezmoi outside the allowed sections:\n{}",
                    section.lines().next().unwrap_or_default()
                );
            }
        }
    }
}

fn generated(dir: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let man = dir.join("share/man/man1");
    let completions = dir.join("share/completions");
    dotwarden::share::write_man_pages(&man).unwrap();
    dotwarden::share::write_completions(&completions).unwrap();
    (man, completions)
}

/// The long flags of `init`, read from the definition now.
fn init_flags() -> Vec<String> {
    let cmd = dotwarden::cli::command();
    let init = cmd.find_subcommand("init").expect("init");
    let flags: Vec<String> = init
        .get_arguments()
        .filter_map(|a| a.get_long().map(str::to_string))
        .filter(|l| l != "help")
        .collect();
    assert!(flags.iter().any(|f| f == "no-vault"), "{flags:?}");
    flags
}

#[test]
fn the_init_man_page_lists_every_flag_of_the_definition() {
    let dir = tempfile::tempdir().unwrap();
    let (man, _) = generated(dir.path());
    let page = fs::read_to_string(man.join("dw-init.1")).unwrap();
    for flag in init_flags() {
        // roff escapes every hyphen.
        let roff = format!("\\-\\-{}", flag.replace('-', "\\-"));
        assert!(page.contains(&roff), "dw-init.1 lacks --{flag}");
    }
}

#[test]
fn the_zsh_completion_offers_every_flag_of_init() {
    let dir = tempfile::tempdir().unwrap();
    let (_, completions) = generated(dir.path());
    let script = fs::read_to_string(completions.join("_dw")).unwrap();
    for flag in init_flags() {
        assert!(script.contains(&format!("--{flag}")), "_dw lacks --{flag}");
    }
}

#[test]
fn completions_exist_for_bash_zsh_and_fish() {
    let dir = tempfile::tempdir().unwrap();
    let (_, completions) = generated(dir.path());
    for file in ["dw.bash", "_dw", "dw.fish"] {
        let len = fs::metadata(completions.join(file)).map(|m| m.len());
        assert!(len.is_ok_and(|n| n > 0), "{file} missing or empty");
    }
}

#[test]
fn a_man_page_exists_for_every_command() {
    fn names(cmd: &clap::Command, prefix: &str, out: &mut BTreeSet<String>) {
        for sub in cmd
            .get_subcommands()
            .filter(|s| s.get_name() != "help" && !s.is_hide_set())
        {
            let name = format!("{prefix}-{}", sub.get_name());
            out.insert(format!("{name}.1"));
            names(sub, &name, out);
        }
    }
    let mut expected = BTreeSet::from(["dw.1".to_string()]);
    names(&dotwarden::cli::command(), "dw", &mut expected);
    assert!(expected.len() > 40, "{}", expected.len());

    let dir = tempfile::tempdir().unwrap();
    let (man, _) = generated(dir.path());
    let written: BTreeSet<String> = fs::read_dir(man)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    let missing: Vec<_> = expected.difference(&written).collect();
    assert!(missing.is_empty(), "no page for {missing:?}");
}
