//! Man pages and shell completions, generated from the one clap definition
//! (`cli::command()`) so they cannot differ from `--help`. `scripts/gen-share`
//! writes them into the bundle layout (`share/man/man1`, `share/completions`).

use std::path::{Path, PathBuf};

use anyhow::Result;
use clap_complete::Shell;

/// The shells with a completion script in the bundle.
pub const SHELLS: [Shell; 5] = [
    Shell::Bash,
    Shell::Elvish,
    Shell::Fish,
    Shell::PowerShell,
    Shell::Zsh,
];

fn dw() -> clap::Command {
    crate::cli::command().name("dw")
}

/// `dw.1` on `out`.
pub fn render_man_page(out: &mut dyn std::io::Write) -> Result<()> {
    clap_mangen::Man::new(dw()).render(out)?;
    Ok(())
}

/// `dw.1` and one `dw-<command>.1` per subcommand, nested ones included.
pub fn write_man_pages(dir: &Path) -> Result<Vec<PathBuf>> {
    std::fs::create_dir_all(dir)?;
    clap_mangen::generate_to(dw(), dir)?;
    let mut pages: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "1"))
        .collect();
    pages.sort();
    Ok(pages)
}

pub fn render_completion(shell: Shell, out: &mut dyn std::io::Write) {
    clap_complete::generate(shell, &mut dw(), "dw", out);
}

/// One script per shell in `SHELLS`, named as the shell looks for it.
pub fn write_completions(dir: &Path) -> Result<Vec<PathBuf>> {
    std::fs::create_dir_all(dir)?;
    SHELLS
        .iter()
        .map(|s| Ok(clap_complete::generate_to(*s, &mut dw(), "dw", dir)?))
        .collect()
}
