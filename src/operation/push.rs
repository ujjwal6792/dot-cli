//! Push the branch to remotes (spec §6): a human's yes pushes it, anyone else's
//! request becomes a pending push. Planned and run under one lock.

use anyhow::Result;

use crate::error::Kind;
use crate::lock::Lock;
use crate::pending::Item;
use crate::remote::{self, Pushed};
use crate::store::Store;

use super::{Asker, Outcome, Rule, Touched, What};

/// What pushing to the chosen remotes would do.
#[derive(Debug)]
pub enum Plan {
    /// Every remote already has the branch.
    UpToDate {
        remotes: Vec<String>,
        branch: String,
    },
    /// The push, as its pending item holds it.
    Push {
        remotes: Vec<String>,
        item: Box<Item>,
    },
}

/// What a push did.
#[derive(Debug)]
pub enum Done {
    Pushed {
        pushed: Vec<Pushed>,
        /// The pending pushes it satisfied, removed.
        satisfied: Vec<String>,
    },
    /// There was nothing to push; an agent's request adds no pending item.
    UpToDate {
        remotes: Vec<String>,
        branch: String,
        agent: bool,
        satisfied: Vec<String>,
    },
}

/// The plan for pushing to `remotes` as things are now.
pub fn plan(store: &Store, remotes: &[String]) -> Result<Plan> {
    if remotes
        .iter()
        .all(|r| remote::unpushed(store, r) == Some(0))
    {
        return Ok(Plan::UpToDate {
            remotes: remotes.to_vec(),
            branch: remote::current_branch(store)?,
        });
    }
    let item = remote::plan_push_item(store, remotes, &crate::pending::requester(store))?;
    Ok(Plan::Push {
        remotes: remotes.to_vec(),
        item: Box::new(item),
    })
}

/// Carry out `plan`; `agreed`: a human saw it and said yes.
pub fn run(store: &Store, plan: Plan, agreed: bool) -> Result<Outcome<Done>> {
    let asker = Asker::of(store);
    let (remotes, item) = match plan {
        Plan::UpToDate { remotes, branch } => {
            // Refused rather than added as a pending item (spec §6); a human's
            // push still settles pending pushes that are already satisfied.
            let satisfied = if asker.is_agent() {
                Vec::new()
            } else {
                match store.lock() {
                    Ok(lock) => satisfied(store, &lock, &branch, &remotes),
                    Err(e) => vec![format!("could not remove satisfied pending pushes: {e:#}")],
                }
            };
            let touched = Touched {
                pending: !satisfied.is_empty(),
                ..Touched::default()
            };
            return Ok(Outcome {
                what: What::Ran(Done::UpToDate {
                    remotes,
                    branch,
                    agent: asker.is_agent(),
                    satisfied,
                }),
                advice: Vec::new(),
                touched,
            });
        }
        Plan::Push { remotes, item } => (remotes, *item),
    };
    let lock = store.lock()?;
    super::recheck(store, &lock, &item, || {
        Ok(match self::plan(store, &remotes)? {
            Plan::UpToDate { remotes, branch } => {
                vec![format!(
                    "nothing to push: {} already has {branch}",
                    remotes.join(", ")
                )]
            }
            Plan::Push { item, .. } => crate::approve::preview(store, &item)?.lines,
        })
    })?;
    let why = match super::rule(&asker, item.request.kind().human(), agreed) {
        Rule::Pending => None,
        Rule::Apply => match remote::push(store, &remotes) {
            Ok(pushed) => {
                let satisfied = satisfied(store, &lock, &pushed[0].branch, &remotes_of(&pushed));
                return Ok(Outcome {
                    what: What::Ran(Done::Pushed { pushed, satisfied }),
                    advice: Vec::new(),
                    touched: Touched {
                        status: true,
                        commits: true,
                        pending: true,
                        ..Touched::default()
                    },
                });
            }
            Err(e) if crate::error::classify(&e).0 == Kind::NeedsApproval => {
                Some(crate::error::classify(&e).1)
            }
            Err(e) => return Err(e),
        },
    };
    let added = super::queue(store, &lock, vec![item])?;
    Ok(Outcome {
        advice: super::approve(&added),
        what: What::Pending { added, why },
        touched: Touched {
            pending: true,
            ..Touched::default()
        },
    })
}

fn remotes_of(pushed: &[Pushed]) -> Vec<String> {
    pushed.iter().map(|p| p.remote.clone()).collect()
}

/// Remove the pending pushes a push of `branch` to `remotes` satisfies.
fn satisfied(store: &Store, lock: &Lock, branch: &str, remotes: &[String]) -> Vec<String> {
    match remote::drop_satisfied(store, lock, branch, remotes, &[]) {
        Ok(items) => items.iter().map(remote::satisfied_line).collect(),
        Err(e) => vec![format!("could not remove satisfied pending pushes: {e:#}")],
    }
}

impl Done {
    /// What the push did, one sentence per line.
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        let satisfied = match self {
            Done::Pushed { pushed, satisfied } => {
                for p in pushed {
                    out.push(format!("Pushed {} to {}", p.branch, p.remote));
                    if let Some(w) = &p.warning {
                        out.push(format!("warning: {w}"));
                    }
                }
                satisfied
            }
            Done::UpToDate {
                remotes,
                branch,
                agent,
                satisfied,
            } => {
                out.push(format!(
                    "Nothing to push: {} already has {branch}{}.",
                    remotes.join(", "),
                    if *agent {
                        "; no pending item was added"
                    } else {
                        ""
                    }
                ));
                satisfied
            }
        };
        out.extend(satisfied.iter().cloned());
        out
    }
}

/// What the outcome says, one sentence per line.
pub fn lines(outcome: &Outcome<Done>) -> Vec<String> {
    match &outcome.what {
        What::Ran(done) => done.lines(),
        What::Pending { added, why } => super::pending_lines(added, why.as_deref()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A repository on `main` pushed to a bare `origin`, then `ahead` commits
    /// more; with the bare remote's directory.
    fn machine(ahead: usize) -> (tempfile::TempDir, Store, std::path::PathBuf) {
        let (home, store) = crate::kinds::git_sandbox();
        let bare = home.path().join("remote.git");
        let b = bare.to_str().unwrap();
        store.git(&["init", "--quiet", "--bare", b]).unwrap();
        store.git(&["remote", "add", "origin", b]).unwrap();
        store
            .git(&["push", "--quiet", "--set-upstream", "origin", "main"])
            .unwrap();
        for n in 0..ahead {
            let m = format!("ahead {n}");
            store
                .git(&["commit", "--quiet", "--allow-empty", "-m", &m])
                .unwrap();
        }
        (home, store, bare)
    }

    fn as_agent(store: &Store) -> Store {
        let mut env = store.env().clone();
        env.insert("DOTWARDEN_AGENT".into(), "fable".into());
        Store::new(store.dirs.clone(), store.tools.clone(), env)
    }

    #[derive(Clone, Copy, Debug)]
    enum Who {
        Agreed,
        NotAgreed,
        Agent,
    }

    #[derive(Clone, Copy, Debug)]
    enum State {
        Ready,
        Stale,
        Nothing,
    }

    /// What `who` gets asking for a push in `state`: the outcome and exit code.
    fn ask(who: Who, state: State) -> (&'static str, u8) {
        let (home, human, bare) = machine(usize::from(!matches!(state, State::Nothing)));
        let store = match who {
            Who::Agent => as_agent(&human),
            _ => human.clone(),
        };
        let head = || {
            let b = bare.to_str().unwrap();
            human
                .git(&["--git-dir", b, "rev-parse", "main"])
                .unwrap()
                .stdout
        };
        let before = head();
        let plan = plan(&store, &["origin".into()]).unwrap();
        if let State::Stale = state {
            let elsewhere = home.path().join("elsewhere.git");
            human
                .git(&["remote", "set-url", "origin", elsewhere.to_str().unwrap()])
                .unwrap();
        }
        let got = match run(&store, plan, !matches!(who, Who::NotAgreed)) {
            Err(e) => {
                let (kind, message) = crate::error::classify(&e);
                assert!(message.contains("the plan is now:"), "{message}");
                ("stale", kind.code())
            }
            Ok(o) => {
                let what = match &o.what {
                    What::Ran(Done::Pushed { .. }) => "pushed",
                    What::Ran(Done::UpToDate { .. }) => "nothing to push",
                    What::Pending { added, .. } => {
                        assert_eq!(added.len(), 1);
                        assert_eq!(o.advice, [super::super::Advice::Approve(vec![1])]);
                        "pending"
                    }
                };
                (what, o.code())
            }
        };
        if got.0 != "pushed" {
            assert_eq!(head(), before, "{who:?} {state:?} moved the remote");
        }
        got
    }

    #[test]
    fn who_asks_and_the_state_decide_the_outcome_and_exit_code() {
        use State::*;
        use Who::*;
        let table = [
            (Agreed, Ready, ("pushed", 0)),
            (NotAgreed, Ready, ("pending", 3)),
            (Agent, Ready, ("pending", 3)),
            (Agreed, Stale, ("stale", 7)),
            (NotAgreed, Stale, ("stale", 7)),
            (Agent, Stale, ("stale", 7)),
            (Agreed, Nothing, ("nothing to push", 0)),
            (NotAgreed, Nothing, ("nothing to push", 0)),
            (Agent, Nothing, ("nothing to push", 0)),
        ];
        for (who, state, want) in table {
            assert_eq!(ask(who, state), want, "{who:?} asking in {state:?}");
        }
    }
}
