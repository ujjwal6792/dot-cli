//! The next command a person or agent runs (R1, R2): the `next:` line after a
//! result and the `Next:` block of `dw status`.

use serde::Serialize;

use crate::store::Store;

/// One next step: who can run it and the command with real arguments.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Step {
    /// `human` when only a human may run it, else the current actor.
    pub actor: String,
    pub command: String,
}

impl Step {
    /// `command` as the current actor runs it; `human_only` steps are handed to
    /// a human when the actor is an agent.
    pub fn new(store: &Store, command: impl Into<String>, human_only: bool) -> Self {
        let actor = crate::changes::agent(store);
        Step {
            actor: match (human_only, actor) {
                (false, Some(a)) => a,
                _ => "human".into(),
            },
            command: command.into(),
        }
    }

    /// The hint text: the command, or "ask the human to run …" for an agent
    /// facing a human-only step.
    pub fn hint(&self, agent: bool) -> String {
        if agent && self.actor == "human" {
            format!("ask the human to run `{}`", self.command)
        } else {
            self.command.clone()
        }
    }

    /// Print the `next:` line.
    pub fn print(&self, store: &Store) {
        println!(
            "next: {}",
            self.hint(crate::changes::agent(store).is_some())
        );
    }

    /// The `next` field of a JSON result (R9).
    pub fn json(step: Option<&Step>) -> serde_json::Value {
        serde_json::json!(step.into_iter().collect::<Vec<_>>())
    }
}

/// Common dotfiles offered as a first `dw track` when they exist in HOME.
const COMMON: &[&str] = &[
    ".zshrc",
    ".bashrc",
    ".gitconfig",
    ".vimrc",
    ".tmux.conf",
    ".config/fish/config.fish",
    ".config/nvim/init.lua",
    ".config/git/config",
];

/// The common dotfiles (`~/…`) that exist in HOME and are not tracked.
pub fn common_dotfiles(store: &Store) -> Vec<String> {
    let tracked = crate::source::load(&store.repo()).unwrap_or_default();
    COMMON
        .iter()
        .filter(|rel| store.dirs.home.join(rel).is_file() && !tracked.is_tracked(rel))
        .map(|rel| format!("~/{rel}"))
        .collect()
}

/// `dw track` with up to three common dotfiles that exist and are not tracked.
pub fn first_track(store: &Store) -> Step {
    let found: Vec<String> = common_dotfiles(store).into_iter().take(3).collect();
    let paths = if found.is_empty() {
        "PATH".to_string()
    } else {
        found.join(" ")
    };
    Step::new(store, format!("dw track {paths}"), false)
}

/// Toward a first backup once something is staged: add a remote, or sync.
pub fn after_staging(store: &Store) -> Step {
    if crate::remote::names(store).unwrap_or_default().is_empty() {
        add_remote(store)
    } else {
        Step::new(store, "dw sync", false)
    }
}

pub fn add_remote(store: &Store) -> Step {
    Step::new(store, "dw remote add origin URL", true)
}

/// Applying pending items by number: the ids when few, else `--all`.
pub fn pending_apply(store: &Store, ids: &[u64]) -> Option<Step> {
    if ids.is_empty() {
        return None;
    }
    let args = if ids.len() > 8 {
        "--all".to_string()
    } else {
        ids.iter().map(u64::to_string).collect::<Vec<_>>().join(" ")
    };
    Some(Step::new(store, format!("dw pending apply {args}"), false))
}
