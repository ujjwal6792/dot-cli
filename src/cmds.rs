//! Handlers of the track, untrack, pending, hide and ls commands (spec §9).

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use serde::Serialize;
use serde_json::json;

use crate::approve;
use crate::changes::{self, CommitOpts};
use crate::error::{DwError, Kind};
use crate::pending::{self, Item};
use crate::plan::Ctx;
use crate::remote;
use crate::requests::Plan;
use crate::review::{ItemResult, Outcome};
use crate::store::Store;
use crate::vault;

pub fn require_initialised(store: &Store) -> Result<()> {
    if !store.is_initialised() {
        return Err(DwError::usage(match store.dirs.repo_elsewhere() {
            Some(why) => format!("not initialised here: {why}"),
            None => "not initialised; start with `dw init` (a new backup), `dw clone URL` \
                     (restore from a remote) or `dw init`, then `dw import --bare DIR` \
                     (an existing bare repository)"
                .into(),
        })
        .into());
    }
    Ok(())
}

/// `--allow-plaintext`: humans only.
pub fn allow_plaintext(store: &Store, flag: bool) -> Result<()> {
    if flag && changes::agent(store).is_some() {
        return Err(DwError::usage("--allow-plaintext is for humans; agents cannot use it").into());
    }
    crate::detect::set_allow_plaintext(flag);
    Ok(())
}

fn cwd() -> Result<PathBuf> {
    Ok(std::env::current_dir()?)
}

#[derive(Serialize)]
struct Listed<'a> {
    #[serde(flatten)]
    item: &'a Item,
    /// Why the item can no longer be applied as previewed, if so.
    stale: Option<String>,
    /// For a push: what approving it would send now (spec §6).
    #[serde(skip_serializing_if = "Option::is_none")]
    now: Option<approve::Preview>,
}

static JSON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Print JSON instead of human output (`--json`), for the whole run: set once
/// as the CLI starts.
pub fn set_json(on: bool) {
    let first = *JSON.get_or_init(|| on);
    debug_assert_eq!(first, on, "--json is set once per run");
}

/// Whether this run prints JSON (`--json`).
pub(crate) fn json() -> bool {
    JSON.get().copied().unwrap_or(false)
}

/// Print a JSON result. Every object result names the `actor` (R9).
pub(crate) fn print_json(v: &impl Serialize) -> Result<()> {
    let mut v = serde_json::to_value(v)?;
    if let serde_json::Value::Object(m) = &mut v {
        m.entry("actor").or_insert_with(|| actor().into());
    }
    println!("{}", serde_json::to_string_pretty(&v)?);
    Ok(())
}

/// `human` or the acting agent's name.
pub(crate) fn actor() -> String {
    crate::agent::name(&crate::paths::process_env()).unwrap_or_else(|| "human".into())
}

fn print_results(results: &[ItemResult]) {
    for r in results {
        let id = r.id.map_or(String::new(), |i| format!("#{i} "));
        match r.status {
            Outcome::Applied if r.stages_nothing => println!(
                "applied {id}{} ({})",
                r.summary,
                r.message.as_deref().unwrap_or("done")
            ),
            Outcome::Applied if r.staged.is_empty() && r.message.is_some() => println!(
                "applied {id}{}: {}",
                r.summary,
                r.message.as_deref().unwrap_or_default()
            ),
            Outcome::Applied => println!(
                "applied {id}{} (staged {} path(s); not committed)",
                r.summary,
                r.staged.len()
            ),
            Outcome::Stale => println!(
                "stale   {id}{}: {} — item kept; review it with `dw pending show`",
                r.summary,
                r.message.as_deref().unwrap_or("state changed")
            ),
            Outcome::Failed => println!(
                "failed  {id}{}: {} — nothing was changed; item kept",
                r.summary,
                r.message.as_deref().unwrap_or("error")
            ),
        }
    }
}

fn results_exit(results: &[ItemResult]) -> ExitCode {
    crate::review::result_kind(results).map_or(ExitCode::SUCCESS, |k| ExitCode::from(k.code()))
}

/// Add planned items to the pending list, show them, or apply them at once.
pub(crate) fn submit(
    store: &Store,
    items: Vec<Item>,
    apply: bool,
    dry_run: bool,
) -> Result<ExitCode> {
    submit_skipping(store, items, &[], apply, dry_run)
}

const LIST_CAP: usize = 8;

/// At most `LIST_CAP` lines of a list, then "… and N more".
fn print_capped<T>(items: &[T], indent: &str, line: impl Fn(&T) -> String) {
    for i in items.iter().take(LIST_CAP) {
        println!("{indent}{}", line(i));
    }
    if items.len() > LIST_CAP {
        println!(
            "{indent}… and {} more (--verbose lists all)",
            items.len() - LIST_CAP
        );
    }
}

fn is_already_tracked(reason: &str) -> bool {
    reason.contains("already tracked") || reason.contains("already a tracked folder")
}

/// The heading a skip is grouped under: its reason without the path, and one
/// heading for every flagged secret whatever its line.
fn reason_heading(s: &crate::requests::Skipped) -> String {
    if s.reason.contains("possible secret") {
        return "flagged as holding a secret".to_string();
    }
    let bare = s.path.trim_start_matches("~/");
    s.reason
        .replace(&s.path, "")
        .replace(&format!("~/{bare}"), "")
        .replace('\n', " ")
        .trim()
        .to_string()
}

/// Skips: one `skipped ~/x: reason — what to run` line each; more than
/// `LIST_CAP` (and not `full`) are grouped: "N already tracked" on one line, the
/// rest by reason with a capped list under each heading, and the vault-first hint.
fn print_skipped(store: &Store, skipped: &[crate::requests::Skipped], full: bool) {
    if skipped.is_empty() {
        return;
    }
    if full || skipped.len() <= LIST_CAP {
        println!();
        for s in skipped {
            println!("{}", crate::requests::skip_line(&s.path, &s.reason));
        }
        return;
    }
    let (tracked, rest): (Vec<_>, Vec<_>) =
        skipped.iter().partition(|s| is_already_tracked(&s.reason));
    if !tracked.is_empty() {
        println!("\n{} already tracked", tracked.len());
    }
    let mut groups: Vec<(String, Vec<&crate::requests::Skipped>)> = Vec::new();
    for s in rest {
        let heading = reason_heading(s);
        match groups.iter_mut().find(|(h, _)| *h == heading) {
            Some((_, v)) => v.push(s),
            None => groups.push((heading, vec![s])),
        }
    }
    let mut secrets = false;
    for (heading, list) in &groups {
        secrets |= list.iter().any(|s| s.reason.contains("possible secret"));
        println!("\nSkipped: {heading} ({}):", list.len());
        print_capped(list, "  ", |s| s.path.clone());
    }
    if secrets && !vault::exists(store) {
        println!(
            "\nCreate the vault first with `dw vault init`, then import again: \
             the files with secrets are then moved into it."
        );
    }
}

/// `submit` for several paths: `skipped` lists the refused ones.
pub(crate) fn submit_skipping(
    store: &Store,
    items: Vec<Item>,
    skipped: &[crate::requests::Skipped],
    apply: bool,
    dry_run: bool,
) -> Result<ExitCode> {
    submit_with(store, items, skipped, Extras::default(), apply, dry_run)
}

/// Add the fields of `extra` (an object) to a JSON result.
fn print_json_with(v: serde_json::Value, extra: Option<&serde_json::Value>) -> Result<()> {
    let mut v = v;
    if let (Some(serde_json::Value::Object(e)), serde_json::Value::Object(m)) = (extra, &mut v) {
        m.extend(e.clone());
    }
    print_json(&v)
}

/// `submit_skipping` whose JSON output also carries `extra`'s fields.
/// Extra JSON fields, and whether human output is the short form (import).
#[derive(Default)]
struct Extras<'a> {
    json: Option<&'a serde_json::Value>,
    brief: bool,
    /// Every skip on a line of its own, nothing capped (`import --verbose`).
    verbose: bool,
    /// After staging, name the next step toward a backup (track, import).
    toward_backup: bool,
    /// A human saw the items and said yes.
    agreed: bool,
}

fn submit_with(
    store: &Store,
    items: Vec<Item>,
    skipped: &[crate::requests::Skipped],
    extras: Extras,
    apply: bool,
    dry_run: bool,
) -> Result<ExitCode> {
    let json = json();
    let Extras {
        json: extra,
        brief,
        verbose,
        toward_backup,
        agreed,
    } = extras;
    let skipped_out = |skipped: &[crate::requests::Skipped]| print_skipped(store, skipped, verbose);
    let print_json = |v: serde_json::Value| print_json_with(v, extra);
    if dry_run {
        let list = pending::load(store)?;
        let marked: Vec<_> = items
            .iter()
            .map(|i| json!({"item": i, "already_pending": list.find_same(&i.request).is_some()}))
            .collect();
        if json {
            print_json(
                json!({"dry_run": true, "apply": apply, "items": marked, "skipped": skipped}),
            )?;
        } else {
            let what = if apply {
                "apply immediately"
            } else {
                "add to the pending list"
            };
            if brief {
                println!(
                    "Dry run: nothing was changed. Would {} {} item(s).",
                    if apply { "apply" } else { "add" },
                    items.len()
                );
            } else {
                println!("Dry run: nothing was changed. Would {what}:");
                for i in &items {
                    println!();
                    print!("{}", i.render());
                }
            }
            skipped_out(skipped);
        }
        return Ok(ExitCode::SUCCESS);
    }
    use crate::operation::{What, items};
    let mode = if apply {
        items::Mode::Apply
    } else {
        items::Mode::Queue
    };
    let outcome = items::run(store, items, mode, agreed)?;
    let done = match outcome.what {
        What::Pending { added, why } => {
            return print_pending(store, &added, &outcome.advice, why.as_deref());
        }
        What::Ran(done) => done,
    };
    if let items::Done::Applied { results, .. } = done {
        let staged = results
            .iter()
            .any(|r| r.status == Outcome::Applied && !r.staged.is_empty());
        let next = (toward_backup && staged).then(|| crate::next::after_staging(store));
        if json {
            print_json(json!({
                "dry_run": false,
                "applied": results,
                "skipped": skipped,
                "next": crate::next::Step::json(next.as_ref()),
            }))?;
        } else {
            if brief {
                let (done, rest): (Vec<_>, Vec<_>) = results
                    .iter()
                    .partition(|r| matches!(r.status, Outcome::Applied));
                if !done.is_empty() {
                    println!(
                        "applied {} item(s) (staged {} path(s); not committed)",
                        done.len(),
                        done.iter().map(|r| r.staged.len()).sum::<usize>()
                    );
                }
                print_capped(&rest, "", |r| {
                    format!(
                        "{}: {}",
                        r.summary,
                        r.message.as_deref().unwrap_or("not applied")
                    )
                });
            } else {
                print_results(&results);
            }
            skipped_out(skipped);
            if let Some(n) = &next {
                n.print(store);
            }
        }
        return Ok(results_exit(&results));
    }
    let items::Done::Added(added) = done else {
        unreachable!("queued items are added")
    };
    let own: Vec<u64> = added
        .iter()
        .filter(|a| !a.item.request.needs_approval())
        .filter_map(|a| a.item.id)
        .collect();
    let next = crate::next::pending_apply(store, &own);
    if json {
        print_json(json!({
            "dry_run": false,
            "added": added,
            "skipped": skipped,
            "next": crate::next::Step::json(next.as_ref()),
        }))?;
    } else if brief {
        println!("Added {} pending item(s).", added.len());
        skipped_out(skipped);
        if let Some(n) = &next {
            n.print(store);
        }
    } else {
        for a in &added {
            println!(
                "{} {}: {}{}",
                if a.already_pending {
                    "Already pending"
                } else if a.replaced {
                    "Replaced the stale item"
                } else {
                    "Added"
                },
                a.item.label(),
                a.item.summary,
                a.item
                    .preview
                    .applies_to
                    .as_ref()
                    .map_or(String::new(), |t| format!(" (applies to: {t})"))
            );
        }
        print_skipped(store, skipped, verbose);
        let waiting: Vec<String> = added
            .iter()
            .filter(|a| a.item.request.needs_approval())
            .filter_map(|a| a.item.id)
            .map(|i| i.to_string())
            .collect();
        if waiting.is_empty() {
            if let Some(n) = &next {
                n.print(store);
            }
        } else {
            let command = format!("dw approve {}", waiting.join(" "));
            println!("next: {}", for_actor(store, &command));
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub fn track_cmd(
    store: &Store,
    plan: Plan,
    paths: &[String],
    apply: bool,
    dry_run: bool,
) -> Result<ExitCode> {
    use std::io::IsTerminal;
    let json = json();
    require_initialised(store)?;
    let requester = pending::requester(store);
    let planned = crate::requests::plan_paths(store, plan, paths, &cwd()?, &requester)?;
    let extras = || Extras {
        toward_backup: plan == Plan::Track,
        ..Extras::default()
    };
    // A human tracking in a terminal sees the preview and applies at once (spec §8).
    let ask = plan == Plan::Track
        && !apply
        && !dry_run
        && !json
        && !planned.items.is_empty()
        && changes::agent(store).is_none()
        && std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal();
    if !ask {
        return submit_with(
            store,
            planned.items,
            &planned.skipped,
            extras(),
            apply,
            dry_run,
        );
    }
    for i in &planned.items {
        println!("{}", i.summary);
        i.render().lines().skip(1).for_each(|l| println!("{l}"));
    }
    print_skipped(store, &planned.skipped, false);
    let now = approve::ask("Apply now?", true, false)? == approve::Answer::Yes;
    submit_with(store, planned.items, &[], extras(), now, false)
}

pub fn import_cmd(
    store: &Store,
    from: &crate::import::From,
    apply: bool,
    dry_run: bool,
    verbose: bool,
) -> Result<ExitCode> {
    let json = json();
    if !store.is_initialised() && store.dirs.repo_elsewhere().is_none() {
        return Err(
            DwError::usage("not initialised; run `dw init`, then this import again").into(),
        );
    }
    require_initialised(store)?;
    let requester = pending::requester(store);
    let p = crate::import::plan(store, from, &cwd()?, &requester)?;
    let label = p.source.label();
    let extra =
        json!({"source": p.source, "label": label, "listed": p.listed, "grouping": p.grouping});
    let brief = !verbose;
    if p.planned.items.is_empty() {
        let skipped = &p.planned.skipped;
        let all_tracked =
            !skipped.is_empty() && skipped.iter().all(|s| is_already_tracked(&s.reason));
        if json {
            print_json_with(
                json!({"dry_run": dry_run, "items": [], "skipped": skipped}),
                Some(&extra),
            )?;
        } else {
            println!("{label}: nothing to import ({} listed path(s)).", p.listed);
            print_skipped(store, skipped, verbose);
        }
        return Ok(if all_tracked {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(Kind::Error.code())
        });
    }
    if !json {
        let g = &p.grouping;
        println!(
            "{label}: {} listed path(s) → {} tracked folder(s), {} single file(s), {} skipped",
            p.listed,
            g.folders.len(),
            g.files.len(),
            p.planned.skipped.len()
        );
        if dry_run {
            if !g.folders.is_empty() {
                println!("Tracked folders:");
                if brief {
                    print_capped(&g.folders, "  ", |f| {
                        format!("{} ({} file(s))", f.path, f.files)
                    });
                } else {
                    for f in &g.folders {
                        println!("  {} ({} file(s))", f.path, f.files);
                    }
                }
            }
            if !g.files.is_empty() {
                println!("Single files:");
                if brief {
                    print_capped(&g.files, "  ", |f| f.clone());
                } else {
                    for f in &g.files {
                        println!("  {f}");
                    }
                }
            }
            println!();
        }
    }
    submit_with(
        store,
        p.planned.items,
        &p.planned.skipped,
        Extras {
            json: Some(&extra),
            brief,
            verbose,
            toward_backup: true,
            agreed: false,
        },
        apply,
        dry_run,
    )
}

pub fn hide_cmd(
    store: &Store,
    add: bool,
    patterns: &[String],
    apply: bool,
    dry_run: bool,
) -> Result<ExitCode> {
    require_initialised(store)?;
    let requester = pending::requester(store);
    let ctx = Ctx::load(store)?;
    let mut items = Vec::new();
    for p in patterns {
        let item = crate::requests::plan_hide(store, &ctx, add, p, &requester)?;
        if !items
            .iter()
            .any(|i: &Item| i.request.key() == item.request.key())
        {
            items.push(item);
        }
    }
    submit(store, items, apply, dry_run)
}

pub fn hide_list(store: &Store) -> Result<ExitCode> {
    let json = json();
    require_initialised(store)?;
    let rules = crate::hide::rule_lines(&store.repo())?;
    if json {
        print_json(&json!({"rules": rules}))?;
    } else {
        for r in &rules {
            println!("{r}");
        }
    }
    Ok(ExitCode::SUCCESS)
}

// ---- pending ---------------------------------------------------------------

fn no_ids(verb: &str, store: &Store) -> anyhow::Error {
    let n = pending::load(store).map_or(0, |l| l.items.len());
    DwError::usage(format!(
        "no item numbers given. There {} {n} pending item(s) (see `dw pending list`): \
         name the ones to {verb}, or run `dw pending {verb} --all` to {verb} every one of them",
        if n == 1 { "is" } else { "are" },
    ))
    .into()
}

pub fn pending_list(store: &Store) -> Result<ExitCode> {
    let json = json();
    require_initialised(store)?;
    let list = pending::load(store)?;
    let ctx = Ctx::load(store)?;
    let mut listed = Vec::new();
    for item in &list.items {
        listed.push(Listed {
            stale: crate::guard::stale_reason(store, &ctx, item),
            item,
            now: None,
        });
    }
    if json {
        print_json(&json!({"items": listed}))?;
    } else if listed.is_empty() {
        println!("No pending items.");
    } else {
        for l in &listed {
            println!(
                "{:<5} {:<12} {}{}",
                l.item.label(),
                l.item.requester,
                l.item.summary,
                if l.stale.is_some() { "  [stale]" } else { "" }
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub fn pending_show(store: &Store, id: u64) -> Result<ExitCode> {
    let json = json();
    require_initialised(store)?;
    let list = pending::load(store)?;
    let item = list.get(id).ok_or_else(|| pending::not_found(id))?;
    let ctx = Ctx::load(store)?;
    let stale = crate::guard::stale_reason(store, &ctx, item);
    let now = if item.request.kind().previews_now() {
        Some(approve::preview(store, item)?)
    } else {
        None
    };
    if json {
        print_json(&Listed { item, stale, now })?;
    } else {
        match &now {
            Some(p) => {
                println!(
                    "{} {} — requested by {} {}",
                    item.label(),
                    approve::title(item),
                    item.requester,
                    pending::ago(&item.created)
                );
                println!("{}", p.question);
                for l in &p.lines {
                    println!("  {}", l.trim_start());
                }
            }
            None => print!("{}", item.render()),
        }
        if let Some(s) = stale {
            println!("STALE: {s}");
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub fn pending_drop(store: &Store, ids: &[u64], all: bool, dry_run: bool) -> Result<ExitCode> {
    let json = json();
    require_initialised(store)?;
    if ids.is_empty() && !all {
        return Err(no_ids("drop", store));
    }
    let ids: Vec<u64> = if all {
        pending::load(store)?
            .items
            .iter()
            .filter_map(|i| i.id)
            .collect()
    } else {
        ids.to_vec()
    };
    let gone = if dry_run {
        let list = pending::load(store)?;
        ids.iter()
            .map(|i| list.get(*i).cloned().ok_or_else(|| pending::not_found(*i)))
            .collect::<Result<Vec<_>>>()?
    } else {
        let crate::operation::What::Ran(gone) =
            crate::operation::items::drop_items(store, &ids)?.what
        else {
            unreachable!("dropping needs no human")
        };
        gone
    };
    if json {
        print_json(&json!({"dry_run": dry_run, "dropped": gone}))?;
    } else {
        println!(
            "{}",
            if dry_run {
                "Dry run: nothing was changed. Would drop:"
            } else {
                "Dropped:"
            }
        );
        for i in &gone {
            println!("  {} {}", i.label(), i.summary);
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub fn pending_apply(
    store: &Store,
    ids: &[u64],
    all: bool,
    dry_run: bool,
    yes: bool,
) -> Result<ExitCode> {
    let json = json();
    require_initialised(store)?;
    if ids.is_empty() && !all {
        return Err(no_ids("apply", store));
    }
    if !dry_run {
        let list = pending::load(store)?;
        let chosen: Vec<&Item> = if all {
            list.items.iter().collect()
        } else {
            ids.iter().filter_map(|i| list.get(*i)).collect()
        };
        approval_gate(store, &chosen, yes)?;
    }
    if dry_run {
        let list = pending::load(store)?;
        let ctx = Ctx::load(store)?;
        let chosen: Vec<&Item> = if all {
            list.items.iter().collect()
        } else {
            ids.iter()
                .map(|i| list.get(*i).ok_or_else(|| pending::not_found(*i)))
                .collect::<Result<_>>()?
        };
        let mut plan = Vec::new();
        for i in chosen {
            plan.push(Listed {
                stale: crate::guard::stale_reason(store, &ctx, i),
                item: i,
                now: None,
            });
        }
        if json {
            print_json(&json!({"dry_run": true, "items": plan}))?;
        } else {
            println!("Dry run: nothing was changed. Would apply:");
            for p in &plan {
                println!();
                print!("{}", p.item.render());
                if let Some(s) = &p.stale {
                    println!("STALE (would be skipped, exit 7): {s}");
                }
            }
        }
        let any_stale = plan.iter().any(|p| p.stale.is_some());
        return Ok(if any_stale {
            ExitCode::from(Kind::Stale.code())
        } else {
            ExitCode::SUCCESS
        });
    }
    // Past the gate, what needs a human was agreed to.
    let ids = if all { None } else { Some(ids) };
    let outcome = crate::operation::items::apply_pending(store, ids, true)?;
    print_items(store, &outcome)
}

/// Apply pending item `id`; `agreed`: the human said yes to it.
fn approved(store: &Store, id: u64, agreed: bool) -> Result<Vec<ItemResult>> {
    use crate::operation::{What, items};
    match items::apply_pending(store, Some(&[id]), agreed)?.what {
        What::Ran(items::Done::Applied { results, .. }) => Ok(results),
        What::Ran(items::Done::Added(_)) | What::Pending { .. } => Ok(Vec::new()),
    }
}

/// `dw approve [ID...]` (spec §8): in a terminal, each item with a preview made
/// now and a question naming its action. Without ids it walks the items that
/// need a human; the human's own items stay with the review.
pub fn approve_cmd(store: &Store, ids: &[u64], dry_run: bool) -> Result<ExitCode> {
    use crate::approve::Answer;
    use std::io::IsTerminal;
    let json = json();
    require_initialised(store)?;
    if !ids.is_empty() && dry_run {
        return pending_apply(store, ids, false, true, false);
    }
    let list = pending::load(store)?;
    let chosen: Vec<Item> = if ids.is_empty() {
        list.items
            .iter()
            .filter(|i| i.request.needs_approval())
            .cloned()
            .collect()
    } else {
        ids.iter()
            .map(|i| list.get(*i).cloned().ok_or_else(|| pending::not_found(*i)))
            .collect::<Result<_>>()?
    };
    let needing: Vec<&Item> = chosen
        .iter()
        .filter(|i| i.request.needs_approval())
        .collect();
    if ids.is_empty() && needing.is_empty() {
        if json {
            print_json(&json!({"items": []}))?;
        } else {
            println!("Nothing is waiting for your approval.");
        }
        return Ok(ExitCode::SUCCESS);
    }
    let tty = !json && std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let agent = changes::agent(store).is_some();
    if ids.is_empty() && (dry_run || agent || !tty) {
        let mut previews = Vec::new();
        for i in &needing {
            previews.push(json!({"item": i, "preview": approve::preview(store, i)?}));
        }
        let command = "dw approve";
        let message = format!(
            "{} pending item(s) are waiting for a human's approval",
            needing.len()
        );
        if json {
            let mut v = json!({"items": previews});
            if !dry_run {
                v["stop"] = stop_json(Kind::NeedsApproval, &message);
                v["next"] = json!([{"actor": "human", "command": command}]);
            }
            print_json(&v)?;
        } else {
            println!("{message}:");
            for i in &needing {
                println!(
                    "  {} {} — requested by {}",
                    i.label(),
                    approve::title(i),
                    i.requester
                );
            }
            if !dry_run {
                println!("next: {}", for_actor(store, command));
            }
        }
        return Ok(if dry_run {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(Kind::NeedsApproval.code())
        });
    }
    if !needing.is_empty() {
        let label: Vec<String> = ids.iter().map(u64::to_string).collect();
        let command = format!("dw approve {}", label.join(" "));
        if agent {
            return Err(DwError::new(
                Kind::NeedsApproval,
                format!("only a human can approve this: ask the human to run `{command}`"),
            )
            .into());
        }
        if !tty {
            return Err(DwError::new(
                Kind::NeedsApproval,
                format!("approving needs a terminal: run `{command}` in one"),
            )
            .into());
        }
    }
    let mut results = Vec::new();
    for (n, item) in chosen.iter().enumerate() {
        let id = item.id.unwrap_or_default();
        if !item.request.needs_approval() {
            let r = approved(store, id, false)?;
            print_results(&r);
            results.extend(r);
            continue;
        }
        let p = approve::preview(store, item)?;
        if n > 0 {
            println!();
        }
        println!(
            "{} {} — requested by {}",
            item.label(),
            approve::title(item),
            item.requester
        );
        p.lines.iter().for_each(|l| println!("{l}"));
        if p.nothing_left {
            let lock = store.lock()?;
            pending::drop_items(store, &lock, &[id])?;
            println!("removed {}: nothing left to push", item.label());
            continue;
        }
        match approve::ask(&p.question, p.default_yes, chosen.len() > 1)? {
            Answer::Yes => {
                let r = approved(store, id, true)?;
                // The header above named the item and its requester (R2).
                match r.as_slice() {
                    [one] if one.status == Outcome::Applied => println!(
                        "approved {}: {}",
                        item.label(),
                        one.message.as_deref().unwrap_or("applied")
                    ),
                    _ => print_results(&r),
                }
                results.extend(r);
            }
            Answer::No => println!("kept {} in the pending list", item.label()),
            Answer::Quit => break,
        }
    }
    Ok(results_exit(&results))
}

// ---- ls ----------------------------------------------------------------------

pub fn ls_cmd(store: &Store, path: Option<&str>, all: bool) -> Result<ExitCode> {
    let json = json();
    require_initialised(store)?;
    let cwd = cwd()?;
    let hp = match path {
        Some(p) => crate::home_paths::resolve_home_or_root(store, p, &cwd)?,
        // Without a path: the current folder when it is inside HOME, else HOME.
        None => crate::home_paths::resolve_home_or_root(store, ".", &cwd).unwrap_or(None),
    };
    let entries = crate::ls::ls(store, hp.as_ref(), all)?;
    let shown = hp
        .as_ref()
        .map_or("~".to_string(), |h| format!("~/{}", h.rel));
    if json {
        print_json(&json!({"path": shown, "entries": entries}))?;
    } else {
        for e in &entries {
            println!(
                "{:<16} {:<8} {}{}{}",
                e.state,
                e.kind,
                e.name,
                if e.kind == "dir" { "/" } else { "" },
                e.pending
                    .map_or(String::new(), |p| format!("  [pending {p}]"))
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn home_selectors(
    store: &Store,
    paths: &[String],
    all: bool,
    verb: &str,
) -> Result<Option<Vec<String>>> {
    require_initialised(store)?;
    if all {
        return Ok(None);
    }
    if paths.is_empty() {
        return Err(DwError::usage(format!("name the paths to {verb}, or pass --all")).into());
    }
    let cwd = cwd()?;
    paths
        .iter()
        .map(|p| Ok(crate::home_paths::resolve_home_path(store, p, &cwd)?.rel))
        .collect::<Result<_>>()
        .map(Some)
}

pub fn stage_cmd(
    store: &Store,
    stage: bool,
    paths: &[String],
    all: bool,
    by: &crate::hunks::Selection,
    dry_run: bool,
) -> Result<ExitCode> {
    let json = json();
    let verb = if stage { "stage" } else { "unstage" };
    if !(by.hunks.is_empty() && by.lines.is_empty()) {
        return hunks_stage_cmd(store, stage, paths, by, dry_run);
    }
    let sel = home_selectors(store, paths, all, verb)?;
    use crate::operation::{What, index};
    let outcome = if stage {
        index::stage(store, sel.as_deref(), dry_run)?
    } else {
        index::unstage(store, sel.as_deref(), dry_run)?
    };
    let What::Ran(index::Done::Staged(done) | index::Done::Unstaged(done)) = outcome.what else {
        unreachable!("staging needs no human")
    };
    if json {
        print_json(&done)?;
    } else {
        let tense = match (dry_run, stage) {
            (true, true) => "would stage",
            (true, false) => "would unstage",
            (false, true) => "staged",
            (false, false) => "unstaged",
        };
        for p in &done.paths {
            println!("{tense} {p}");
        }
        for s in &done.skipped {
            println!("{}", crate::requests::skip_line(&s.path, &s.reason));
        }
        for n in &done.notes {
            println!("{n}");
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn hunks_stage_cmd(
    store: &Store,
    stage: bool,
    paths: &[String],
    by: &crate::hunks::Selection,
    dry_run: bool,
) -> Result<ExitCode> {
    let json = json();
    require_initialised(store)?;
    let [path] = paths else {
        return Err(DwError::new(Kind::Usage, "--hunk and --line take exactly one file").into());
    };
    let rel = crate::home_paths::resolve_home_path(store, path, &cwd()?)?.rel;
    let side = if stage {
        crate::hunks::Side::Stage
    } else {
        crate::hunks::Side::Unstage
    };
    use crate::operation::{What, index};
    let What::Ran(index::Done::Lines(done)) =
        index::lines(store, &rel, side, by, None, dry_run)?.what
    else {
        unreachable!("staging needs no human")
    };
    if json {
        print_json(&done)?;
    } else {
        let tense = match (dry_run, stage) {
            (true, true) => "would stage",
            (true, false) => "would unstage",
            (false, true) => "staged",
            (false, false) => "unstaged",
        };
        println!("{tense} {} changed line(s) of {}", done.lines, done.path);
    }
    Ok(ExitCode::SUCCESS)
}

pub fn hunks_cmd(store: &Store, path: &str, staged: bool) -> Result<ExitCode> {
    let json = json();
    require_initialised(store)?;
    let rel = crate::home_paths::resolve_home_path(store, path, &cwd()?)?.rel;
    let side = if staged {
        crate::hunks::Side::Unstage
    } else {
        crate::hunks::Side::Stage
    };
    let view = crate::hunks::open(store, &rel, side)?;
    if json {
        return print_json(&view).map(|_| ExitCode::SUCCESS);
    }
    if let Some(why) = &view.readonly {
        println!("read-only: {why}");
    }
    for h in &view.hunks {
        println!("hunk {} {}", h.number, h.header);
        for l in &h.lines {
            match l.id {
                Some(id) => println!("{id:>5} {}{}", l.tag, l.text),
                None => println!("      {}{}", l.tag, l.text),
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub fn commit_cmd(
    store: &Store,
    messages: Vec<String>,
    amend: bool,
    dry_run: bool,
) -> Result<ExitCode> {
    let json = json();
    require_initialised(store)?;
    use std::io::IsTerminal;
    let interactive = !json && std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    use crate::operation::{What, index};
    let opts = CommitOpts {
        messages,
        amend,
        dry_run,
        interactive,
        template: None,
    };
    let What::Ran(index::Done::Committed(done)) = index::commit(store, &opts)?.what else {
        unreachable!("committing needs no human")
    };
    if json {
        print_json(&done)?;
    } else {
        println!(
            "{} {} ({} file(s)){}",
            if dry_run {
                "would commit"
            } else if amend {
                "amended"
            } else {
                "committed"
            },
            done.commit.as_deref().unwrap_or(&done.subject),
            done.files,
            done.agent
                .as_ref()
                .map_or(String::new(), |a| format!(", Agent: {a}"))
        );
    }
    Ok(ExitCode::SUCCESS)
}

pub fn diff_cmd(store: &Store, path: Option<&str>, no_pager: bool) -> Result<ExitCode> {
    let json = json();
    require_initialised(store)?;
    let sel = match path {
        Some(p) => Some(vec![
            crate::home_paths::resolve_home_path(store, p, &cwd()?)?.rel,
        ]),
        None => None,
    };
    let diffs = changes::diff(store, sel.as_deref())?;
    if json {
        return print_json(&diffs).map(|_| ExitCode::SUCCESS);
    }
    let text: String = diffs.iter().map(|d| d.diff.as_str()).collect();
    use std::io::IsTerminal;
    if !no_pager && !text.is_empty() && std::io::stdout().is_terminal() {
        crate::exec::hand_off_with_input(
            std::process::Command::new(store.tools.delta()),
            text.as_bytes(),
        )?;
    } else {
        print!("{text}");
    }
    Ok(ExitCode::SUCCESS)
}

pub fn discard_cmd(store: &Store, paths: &[String], yes: bool, dry_run: bool) -> Result<ExitCode> {
    use crate::operation::discard;
    require_initialised(store)?;
    let cwd = cwd()?;
    let mut items = Vec::new();
    for p in paths {
        let hp = crate::home_paths::resolve_home_path(store, p, &cwd)?;
        items.push(discard::plan(store, &hp.rel)?);
    }
    if dry_run {
        return submit(store, items, false, true);
    }
    let agreed = agreed(store, &items, yes)?;
    print_items(store, &discard::run(store, items, agreed)?)
}

/// Say what items did: applied, or waiting for a human.
fn print_items(
    store: &Store,
    outcome: &crate::operation::Outcome<crate::operation::items::Done>,
) -> Result<ExitCode> {
    use crate::operation::{What, items::Done};
    let json = json();
    match &outcome.what {
        What::Pending { added, why } => {
            return print_pending(store, added, &outcome.advice, why.as_deref());
        }
        What::Ran(Done::Applied { results, .. }) if json => {
            print_json(&json!({"dry_run": false, "applied": results}))?
        }
        What::Ran(Done::Applied { results, .. }) => print_results(results),
        What::Ran(Done::Added(_)) => unreachable!("queued items are said by their command"),
    }
    Ok(ExitCode::from(outcome.exit()))
}

pub fn resolve_cmd(
    store: &Store,
    path: &str,
    take: Option<&str>,
    merge: bool,
    dry_run: bool,
) -> Result<ExitCode> {
    use crate::conflicts::{self, How};
    use std::io::IsTerminal;
    let json = json();
    require_initialised(store)?;
    let agent = changes::agent(store);
    let tty = !json && std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let (take, merge) = if take.is_none() && !merge {
        if dry_run || agent.is_some() || !tty {
            return Err(DwError::usage(
                "choose --take local, --take incoming or --merge (in a terminal `dw resolve` asks)",
            )
            .into());
        }
        let shown = match conflicts::find_merge_path(store, path)? {
            Some(p) => p,
            None => crate::home_paths::resolve_home_path(store, path, &cwd()?)?.rel,
        };
        match ask_resolution(store, &shown)? {
            Some(choice) => choice,
            None => return Err(anyhow::anyhow!("cancelled; nothing was changed")),
        }
    } else {
        (take, merge)
    };
    let requester = agent.clone().unwrap_or_else(|| "human".into());
    let merge_path = match conflicts::find_merge_path(store, path)? {
        Some(p) => Some(p),
        None if remote::merge_in_progress(store) => {
            let home = crate::home_paths::resolve_home_path(store, path, &cwd()?)?.rel;
            conflicts::find_merge_path(store, &home)?
        }
        None => None,
    };
    if remote::merge_in_progress(store) && merge_path.is_none() {
        return Err(changes_refuse(
            "that file is not conflicting in the merge in progress (see `dw status`)",
        ));
    }
    if let Some(rel) = merge_path {
        return resolve_merge_cmd(store, &rel, take, merge, dry_run);
    }
    let rel = crate::home_paths::resolve_home_path(store, path, &cwd()?)?.rel;
    let how = match take {
        Some("local") => How::Local,
        Some(_) => How::Incoming,
        None => How::Merge,
    };
    if how != How::Local && agent.is_some() && dry_run {
        let item = conflicts::plan_resolve(store, &rel, merge, &requester)?;
        return submit(store, vec![item], false, true);
    }
    if dry_run {
        let l = (how == How::Merge)
            .then(|| conflicts::load(store, &rel))
            .transpose()?;
        let note = match (&how, &l) {
            (How::Merge, Some(l)) => match l.clean() {
                Some(_) => "the merge is clean".to_string(),
                None => l.describe(),
            },
            (How::Local, _) => "HOME is staged as it is".to_string(),
            _ => "the incoming version is written to HOME after a snapshot".to_string(),
        };
        if json {
            print_json(
                &json!({"dry_run": true, "path": crate::home_paths::tilde(&rel), "note": note}),
            )?;
        } else {
            println!(
                "Dry run: nothing was changed. {}: {note}",
                crate::home_paths::tilde(&rel)
            );
        }
        return Ok(ExitCode::SUCCESS);
    }
    // An agent's merge becomes a pending item as asked; a human's is read here.
    let how = if how == How::Merge && agent.is_none() {
        let l = conflicts::load(store, &rel)?;
        match l.clean() {
            Some(t) => How::Text(t),
            None if !json && std::io::stdin().is_terminal() && std::io::stdout().is_terminal() => {
                How::Text(conflicts::edit(store, &l)?)
            }
            None => {
                return Err(DwError::new(
                    Kind::Conflict,
                    format!(
                        "{}: {}; resolve it in the TUI, with $EDITOR in a terminal, or with --take",
                        crate::home_paths::tilde(&rel),
                        l.describe()
                    ),
                )
                .into());
            }
        }
    } else {
        how
    };
    let r = match resolved(store, &rel, how)? {
        Ok(r) => r,
        Err(code) => return Ok(code),
    };
    if json {
        print_json(&r)?;
    } else {
        println!(
            "Resolved {} with the {} version; staged.",
            r.path, r.resolution
        );
        if let Some(s) = &r.snapshot {
            println!("what was there before is in snapshot {s}");
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// `dw resolve` on a stored file conflicting in a merge from `dw pull --merge`.
fn resolve_merge_cmd(
    store: &Store,
    rel: &str,
    take: Option<&str>,
    merge: bool,
    dry_run: bool,
) -> Result<ExitCode> {
    use crate::conflicts::{self, How};
    use std::io::IsTerminal;
    let json = json();
    if dry_run {
        let note = if merge {
            let l = conflicts::load(store, rel)?;
            l.clean()
                .map_or_else(|| l.describe(), |_| "the merge is clean".into())
        } else {
            "the chosen side is staged".into()
        };
        if json {
            print_json(&json!({"dry_run": true, "path": rel, "note": note}))?;
        } else {
            println!("Dry run: nothing was changed. {rel}: {note}");
        }
        return Ok(ExitCode::SUCCESS);
    }
    let how = match take {
        Some("local") => How::Local,
        Some(_) => How::Incoming,
        None => {
            let l = conflicts::load(store, rel)?;
            match l.clean() {
                Some(t) => How::Text(t),
                None if !json
                    && std::io::stdin().is_terminal()
                    && std::io::stdout().is_terminal() =>
                {
                    How::Text(conflicts::edit(store, &l)?)
                }
                None => {
                    return Err(DwError::new(
                        Kind::Conflict,
                        format!(
                            "{rel}: {}; resolve it in the TUI, with $EDITOR in a terminal, or with --take",
                            l.describe()
                        ),
                    )
                    .into());
                }
            }
        }
    };
    let r = match resolved(store, rel, how)? {
        Ok(r) => r,
        Err(code) => return Ok(code),
    };
    let left = remote::unmerged(store)?;
    if json {
        print_json(&json!({"resolved": r, "remaining": left}))?;
    } else {
        println!(
            "Resolved {} with the {} version; staged.",
            r.path, r.resolution
        );
        if left.is_empty() {
            println!("All conflicts resolved: run `dw pull --continue`.");
        } else {
            println!("Still conflicting: {}", left.join(", "));
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Resolve `rel` by `how`, asked for on the command line: what it did, or
/// the exit code once its pending item is said.
fn resolved(
    store: &Store,
    rel: &str,
    how: crate::conflicts::How,
) -> Result<std::result::Result<crate::conflicts::Resolved, ExitCode>> {
    use crate::operation::What;
    let o = crate::operation::resolve::run(store, rel, how, true)?;
    match o.what {
        What::Ran(r) => Ok(Ok(r)),
        What::Pending { added, why } => Ok(Err(print_pending(
            store,
            &added,
            &o.advice,
            why.as_deref(),
        )?)),
    }
}

/// Show both sides of the conflict at `rel` and ask which to take (F14):
/// `--take` or `--merge` as `(take, merge)`, `None` to quit.
fn ask_resolution(store: &Store, rel: &str) -> Result<Option<(Option<&'static str>, bool)>> {
    use crate::conflicts;
    use std::io::{BufRead, Write};
    let shown = if conflicts::is_merge_path(store, rel)? {
        rel.to_string()
    } else {
        crate::home_paths::tilde(rel)
    };
    match conflicts::load(store, rel) {
        Ok(l) => {
            println!(
                "{shown} changed here and in an incoming commit: {}",
                l.describe()
            );
            let side = |title: &str, mark: char, lines: &[String]| {
                println!("  {title}:");
                for line in lines.iter().take(LIST_CAP) {
                    println!("    {mark} {}", conflicts::masked(store, line));
                }
                if lines.len() > LIST_CAP {
                    println!("    … and {} more line(s)", lines.len() - LIST_CAP);
                }
            };
            for (n, h) in conflicts::hunks(&l.chunks).iter().enumerate().take(3) {
                println!("hunk {}:", n + 1);
                side("local (this machine)", '-', &h.local);
                side("incoming", '+', &h.incoming);
            }
        }
        Err(e) => println!("{shown}: {e:#}"),
    }
    loop {
        print!("Take [l]ocal, [i]ncoming, [m]erge in the editor, or [q]uit? ");
        std::io::stdout().flush()?;
        let mut line = String::new();
        if std::io::stdin().lock().read_line(&mut line)? == 0 {
            return Ok(None);
        }
        match line.trim() {
            "l" | "local" => return Ok(Some((Some("local"), false))),
            "i" | "incoming" => return Ok(Some((Some("incoming"), false))),
            "m" | "merge" => return Ok(Some((None, true))),
            "q" | "quit" => return Ok(None),
            _ => {}
        }
    }
}

fn changes_refuse(msg: &str) -> anyhow::Error {
    crate::error::refuse(msg.to_string())
}

/// The one place that decides who may apply items that need a human (discard,
/// push and the like): never an agent, and without a terminal only with
/// `--yes`. A human on a terminal without `--yes` is shown what each does now
/// and asked (R3).
pub fn approval_gate(store: &Store, items: &[&Item], yes: bool) -> Result<()> {
    use std::io::IsTerminal;
    let json = json();
    let needing: Vec<&Item> = items
        .iter()
        .copied()
        .filter(|i| i.request.needs_approval())
        .collect();
    if needing.is_empty() {
        return Ok(());
    }
    let tty = std::io::stdin().is_terminal() && std::io::stdout().is_terminal() && !json;
    if changes::agent(store).is_some() {
        return Err(DwError::new(
            Kind::NeedsApproval,
            "only a human can approve this: ask the human to run `dw approve`",
        )
        .into());
    }
    if !tty && !yes {
        return Err(DwError::new(
            Kind::NeedsApproval,
            "approving needs a terminal: run `dw approve` in one, or pass --yes",
        )
        .into());
    }
    if !yes && !confirm(store, &needing)? {
        return Err(anyhow::anyhow!("cancelled; nothing was changed"));
    }
    Ok(())
}

fn confirm(store: &Store, items: &[&Item]) -> Result<bool> {
    use crate::approve::{self, Answer};
    if let [item] = items {
        let p = approve::preview(store, item)?;
        p.lines.iter().for_each(|l| println!("{l}"));
        return Ok(approve::ask(&p.question, p.default_yes, false)? == Answer::Yes);
    }
    let mut default_yes = true;
    for i in items {
        let p = approve::preview(store, i)?;
        println!(
            "{} {} — requested by {}",
            i.label(),
            approve::title(i),
            i.requester
        );
        p.lines.iter().for_each(|l| println!("{l}"));
        default_yes &= p.default_yes;
    }
    let q = format!("Apply these {} pending items?", items.len());
    Ok(approve::ask(&q, default_yes, false)? == Answer::Yes)
}

/// Say what became pending and give the hint the current actor can act on.
fn print_pending(
    store: &Store,
    added: &[pending::Added],
    advice: &[crate::operation::Advice],
    why: Option<&str>,
) -> Result<ExitCode> {
    let json = json();
    let command = advice
        .iter()
        .filter_map(|a| advised(store, a))
        .map(|s| s.command)
        .collect::<Vec<_>>()
        .join("; ");
    let lines = crate::operation::pending_lines(added, why);
    if json {
        print_json(&json!({
            "added": added,
            "stop": stop_json(Kind::NeedsApproval, &lines.join("; ")),
            "next": [{"actor": "human", "command": command}],
        }))?;
    } else {
        lines.iter().for_each(|l| println!("{l}"));
        println!("next: {}", for_actor(store, &command));
    }
    Ok(ExitCode::from(Kind::NeedsApproval.code()))
}

/// The command that takes `advice`; `None` when the CLI offers none.
fn advised(store: &Store, advice: &crate::operation::Advice) -> Option<crate::next::Step> {
    use crate::operation::Advice;
    match advice {
        Advice::Approve(ids) => {
            let ids: Vec<String> = ids.iter().map(u64::to_string).collect();
            Some(crate::next::Step::new(
                store,
                format!("dw approve {}", ids.join(" ")),
                true,
            ))
        }
        Advice::Apply(ids) => crate::next::pending_apply(store, ids),
        Advice::Sync(remote) => Some(crate::next::Step::new(
            store,
            match remote {
                None => "dw sync".to_string(),
                Some(r) => format!("dw sync --remote {r}"),
            },
            false,
        )),
        // Said within the lines of their commands.
        Advice::Undo
        | Advice::Resolve(_)
        | Advice::Unlock(_)
        | Advice::RestoreSnapshot(_)
        | Advice::Merge
        | Advice::FinishMerge(_)
        | Advice::Incoming
        | Advice::Pull => None,
    }
}

/// A hint naming a command only a human may run, worded for the current actor (R2):
/// the bare command for a human, "ask the human to run …" for an agent.
pub(crate) fn for_actor(store: &Store, command: &str) -> String {
    crate::next::Step::new(store, command, true).hint(changes::agent(store).is_some())
}

pub(crate) fn stop_json(kind: Kind, message: &str) -> serde_json::Value {
    json!({"kind": kind.name(), "code": kind.code(), "message": message})
}

pub fn undo_cmd(store: &Store, dry_run: bool) -> Result<ExitCode> {
    let json = json();
    require_initialised(store)?;
    let done = if dry_run {
        crate::undo::undo(store, true)?
    } else {
        let crate::operation::What::Ran(crate::operation::undo::Done::Undone(u)) =
            crate::operation::undo::undo(store)?.what
        else {
            unreachable!("undoing needs no human")
        };
        u
    };
    if json {
        print_json(&done)?;
    } else {
        let verb = if dry_run { "would undo" } else { "undid" };
        println!("{verb}: {}", done.summary);
        for e in &done.effects {
            println!("  {e}");
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub fn undo_list(store: &Store) -> Result<ExitCode> {
    let json = json();
    require_initialised(store)?;
    let mut entries = crate::undo::list(store);
    entries.reverse();
    if json {
        print_json(&json!({"journal": entries}))?;
    } else if entries.is_empty() {
        println!("The journal is empty: there is nothing to undo.");
    } else {
        println!("Journal, newest first (`dw undo` takes back the first):");
        for e in &entries {
            println!(
                "  {:<11} {:<8} {}",
                pending::ago(&e.created),
                e.actor,
                e.summary
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub fn archive_export(
    store: &Store,
    file: &std::path::Path,
    force: bool,
    dry_run: bool,
) -> Result<ExitCode> {
    let json = json();
    require_initialised(store)?;
    let pass =
        crate::vault::read_secret(store, crate::vault::Prompt::Passphrase, "Vault passphrase")?;
    let file = cwd()?.join(file);
    let out = match crate::operation::archive::export(store, &pass, &file, force, dry_run)?.what {
        crate::operation::What::Ran(out) => out,
        _ => unreachable!("an export needs no approval"),
    };
    if json {
        print_json(&out)?;
    } else {
        let verb = if dry_run { "would write" } else { "wrote" };
        println!(
            "{verb} {} (branch {}, registry: {})",
            out.file,
            out.branch,
            out.registry.join(", ")
        );
        if out.uncommitted > 0 {
            println!(
                "warning: {} staged change(s) are not in the archive; commit them first",
                out.uncommitted
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub fn archive_import(store: &Store, file: &std::path::Path, dry_run: bool) -> Result<ExitCode> {
    let json = json();
    let pass = crate::vault::read_secret(
        store,
        crate::vault::Prompt::Passphrase,
        "Archive (vault) passphrase",
    )?;
    let file = cwd()?.join(file);
    let out = match crate::operation::archive::import(store, &pass, &file, dry_run)?.what {
        crate::operation::What::Ran(out) => out,
        _ => unreachable!("an import needs no approval"),
    };
    if json {
        print_json(&out)?;
    } else {
        let verb = if dry_run { "would restore" } else { "restored" };
        println!(
            "{verb} branch {} at {}",
            out.branch,
            &out.head[..out.head.len().min(8)]
        );
        match (&out.machine, out.registered) {
            (Some(m), true) => {
                println!("this computer is machine {m}; run `dw apply --all` to write its files")
            }
            (Some(m), false) if !dry_run => println!(
                "machine {m} is not in the restored registry; register this computer with `dw machine add`"
            ),
            _ => {}
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub fn snapshot_list(store: &Store, path: Option<&str>) -> Result<ExitCode> {
    let json = json();
    require_initialised(store)?;
    let rel = path
        .map(|p| {
            Ok::<_, anyhow::Error>(crate::home_paths::resolve_home_path(store, p, &cwd()?)?.rel)
        })
        .transpose()?;
    let snaps = crate::operation::snapshot::list(store, rel.as_deref())?;
    if json {
        print_json(&snaps)?;
    } else {
        for s in &snaps {
            let names: Vec<_> = s.files.iter().map(|f| format!("~/{}", f.path)).collect();
            println!(
                "{}  {:<11} {:<8} {:<8} {}",
                s.id,
                pending::ago_unix(s.created_unix),
                s.reason,
                s.actor,
                names.join(" ")
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub fn snapshot_restore(
    store: &Store,
    id: &str,
    paths: &[String],
    dry_run: bool,
) -> Result<ExitCode> {
    let json = json();
    require_initialised(store)?;
    let cwd = cwd()?;
    let rels: Vec<String> = paths
        .iter()
        .map(|p| Ok(crate::home_paths::resolve_home_path(store, p, &cwd)?.rel))
        .collect::<Result<_>>()?;
    if dry_run {
        let plan = crate::operation::snapshot::plan(store, id, &rels)?;
        if json {
            print_json(&json!({"dry_run": true, "files": plan}))?;
        } else {
            for p in &plan {
                println!("would restore ~/{}", p.path);
            }
        }
        return Ok(ExitCode::SUCCESS);
    }
    let done = match crate::operation::snapshot::restore(store, id, &rels)?.what {
        crate::operation::What::Ran(done) => done,
        _ => unreachable!("a restore needs no approval"),
    };
    let (restored, safety) = (done.restored, done.safety);
    if json {
        print_json(&json!({"restored": restored, "safety_snapshot": safety}))?;
    } else {
        for r in &restored {
            println!("restored ~/{r}");
        }
        if let Some(s) = safety {
            println!("what was there before is in snapshot {s}");
        }
    }
    Ok(ExitCode::SUCCESS)
}

// ---- remotes, fetch, pull, apply, push ------------------------------------

pub fn remote_add(
    store: &Store,
    name: &str,
    url: &str,
    yes: bool,
    dry_run: bool,
) -> Result<ExitCode> {
    use crate::operation::remotes::{self, Done};
    let json = json();
    require_initialised(store)?;
    let plan = remotes::plan_add(store, name, url)?;
    if dry_run {
        return submit(store, vec![plan.item], false, true);
    }
    let agreed = agreed(store, std::slice::from_ref(&plan.item), yes)?;
    let outcome = remotes::add(store, plan, agreed, Some(&remote::ask_tty))?;
    decided(store, &outcome, |done, advice| {
        let next: Vec<crate::next::Step> =
            advice.iter().filter_map(|a| advised(store, a)).collect();
        if let (
            true,
            Done::Added {
                name,
                url,
                warning,
                removed,
            },
        ) = (json, done)
        {
            return print_json(&json!({
                "added": name,
                "url": url,
                "warning": warning,
                "pending_removed": removed,
                "next": next,
            }));
        }
        done.lines().iter().for_each(|l| println!("{l}"));
        next.iter().for_each(|n| n.print(store));
        Ok(())
    })
}

/// Say what an operation did: `said` for what ran, the pending items and the
/// hint for a human otherwise; the exit code of the outcome.
fn decided<T>(
    store: &Store,
    outcome: &crate::operation::Outcome<T>,
    said: impl FnOnce(&T, &[crate::operation::Advice]) -> Result<()>,
) -> Result<ExitCode> {
    use crate::operation::What;
    match &outcome.what {
        What::Pending { added, why } => {
            print_pending(store, added, &outcome.advice, why.as_deref())
        }
        What::Ran(done) => {
            said(done, &outcome.advice)?;
            Ok(ExitCode::from(outcome.code()))
        }
    }
}

pub fn remote_remove(store: &Store, name: &str, yes: bool, dry_run: bool) -> Result<ExitCode> {
    use crate::operation::remotes;
    let json = json();
    require_initialised(store)?;
    let plan = remotes::plan_remove(store, name)?;
    if dry_run {
        return submit(store, vec![plan.item], false, true);
    }
    let agreed = agreed(store, std::slice::from_ref(&plan.item), yes)?;
    decided(store, &remotes::remove(store, plan, agreed)?, |done, _| {
        if json {
            return print_json(&json!({"removed": name}));
        }
        done.lines().iter().for_each(|l| println!("{l}"));
        Ok(())
    })
}

pub fn remote_list(store: &Store) -> Result<ExitCode> {
    let json = json();
    require_initialised(store)?;
    let list = remote::list(store)?;
    if json {
        print_json(&json!({"remotes": list}))?;
    } else if list.is_empty() {
        println!("No remotes. Add one with `dw remote add NAME URL`.");
    } else {
        for r in &list {
            println!("{:<10} {}  [{}]", r.name, r.url, r.visibility);
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub fn fetch_cmd(store: &Store, all: bool, dry_run: bool) -> Result<ExitCode> {
    let json = json();
    require_initialised(store)?;
    if dry_run {
        let remotes = remote::plan_fetch(store, all)?;
        if json {
            print_json(&json!({"dry_run": true, "would_fetch": remotes}))?;
        } else {
            println!("Would fetch {}.", remotes.join(", "));
        }
        return Ok(ExitCode::SUCCESS);
    }
    let crate::operation::What::Ran(crate::operation::pull::Done::Fetched(f)) =
        crate::operation::pull::fetch(store, all)?.what
    else {
        unreachable!("fetching needs no human")
    };
    if json {
        print_json(&f)?;
    } else {
        print!("Fetched {}.", f.remotes.join(", "));
        if let (Some(a), Some(b)) = (f.ahead, f.behind) {
            print!(" Ahead {a}, behind {b}.");
        }
        println!();
    }
    Ok(ExitCode::SUCCESS)
}

pub fn pull_cmd(
    store: &Store,
    from: Option<&str>,
    mode: remote::PullMode,
    action: Option<&str>,
    dry_run: bool,
) -> Result<ExitCode> {
    let json = json();
    require_initialised(store)?;
    if dry_run {
        let plan = remote::plan_pull(store, from, mode)?;
        if json {
            print_json(&json!({"dry_run": true, "plan": plan}))?;
        } else if let Some(why) = &plan.why {
            println!("Would refuse to pull {}: {why}.", plan.remote);
        } else {
            println!(
                "Would pull from {}: {} ({} behind, {} ahead, {} file(s) changed).",
                plan.remote, plan.how, plan.behind, plan.ahead, plan.files
            );
        }
        return Ok(ExitCode::SUCCESS);
    }
    use crate::operation::{What, pull};
    let outcome = match action {
        Some("continue") => pull::merge_continue(store)?,
        Some(_) => pull::merge_abort(store)?,
        None => pull::pull(store, from, mode)?,
    };
    let What::Ran(done) = outcome.what else {
        unreachable!("pulling needs no human")
    };
    let p = match done {
        pull::Done::Pulled(p) | pull::Done::Continued(p) => p,
        // The CLI says it as the error it always was.
        pull::Done::Diverged { message, .. } => return Err(anyhow::anyhow!(message)),
        pull::Done::Fetched(_) => unreachable!("a pull is not a fetch"),
        pull::Done::Aborted => {
            if json {
                print_json(&json!({"aborted": true}))?;
            } else {
                println!("Merge aborted; the repository is as it was before the pull.");
            }
            return Ok(ExitCode::SUCCESS);
        }
    };
    let incoming = match changes::classify(store) {
        Ok(c) => c
            .all()
            .filter(|c| c.state == changes::State::Incoming)
            .count(),
        Err(_) => {
            // Typically this computer's machine was renamed elsewhere (`dw status` says so).
            eprintln!("warning: incoming files could not be classified; run `dw status`");
            0
        }
    };
    let conflicted = p.how == "conflicts";
    if json {
        print_json(&json!({"pulled": p, "incoming": incoming}))?;
    } else if conflicted {
        println!(
            "Merge stopped: {} stored file(s) conflict: {}\nResolve each with `dw resolve PATH --take local|incoming | --merge`, then `dw pull --continue` (or `dw pull --abort`).",
            p.conflicts.len(),
            p.conflicts.join(", ")
        );
    } else if p.how == "up-to-date" {
        println!("Already up to date with {}.", p.remote);
    } else {
        let verb = match p.how {
            "fast-forward" => "Fast-forwarded",
            "rebased" => "Rebased your commits onto",
            _ => "Merged",
        };
        println!(
            "{verb} {} commit(s) from {} ({} file(s) changed). {incoming} incoming; apply with `dw apply`.",
            p.commits, p.remote, p.files
        );
    }
    Ok(if conflicted {
        ExitCode::from(Kind::Conflict.code())
    } else {
        ExitCode::SUCCESS
    })
}

pub fn log_cmd(store: &Store, path: Option<&str>, count: usize) -> Result<ExitCode> {
    let json = json();
    require_initialised(store)?;
    let commits = crate::history::log(store, path, 0, count)?;
    if json {
        print_json(&commits)?;
    } else {
        for c in commits {
            println!(
                "{} {} — {}{}",
                c.short,
                c.subject,
                c.author,
                c.agent.map_or(String::new(), |a| format!(" [Agent: {a}]"))
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub fn branch_cmd(store: &Store, action: crate::cli::BranchCmd) -> Result<ExitCode> {
    use crate::cli::BranchCmd;
    let json = json();
    require_initialised(store)?;
    let create = matches!(action, BranchCmd::Create { .. });
    match action {
        BranchCmd::List => {
            let branches = crate::branches::list(store)?;
            if json {
                print_json(&branches)?;
            } else {
                for b in branches {
                    println!(
                        "{} {}{}",
                        if b.current { "*" } else { " " },
                        b.name,
                        if b.default {
                            " (default)"
                        } else if b.current {
                            " (warning: non-default branch)"
                        } else {
                            ""
                        }
                    );
                }
            }
        }
        BranchCmd::Create { name, dry_run } | BranchCmd::Switch { name, dry_run } => {
            use crate::operation::git::{Done, Step};
            let step = if create {
                Step::Create(name.clone())
            } else {
                Step::Switch(name.clone())
            };
            let (files, default) = match git_step(store, step, dry_run, |_| Ok(()))? {
                Done::Switched { files, default, .. } => (files, default),
                _ => (Vec::new(), true),
            };
            let warning = (!create && !default).then_some("non-default branch");
            if json {
                print_json(
                    &json!({"branch":name,"create":create,"dry_run":dry_run,"source_paths":files,"warning":warning}),
                )?;
            } else {
                println!(
                    "{}{} {name}; source paths: {}. HOME unchanged.{}",
                    if dry_run { "Would " } else { "" },
                    if create { "create" } else { "switch to" },
                    files.join(", "),
                    warning.map_or(String::new(), |w| format!(" Warning: {w}."))
                );
            }
        }
        BranchCmd::Delete {
            name,
            force,
            yes,
            dry_run,
        } => {
            use crate::operation::repo_items;
            let plan = repo_items::plan_branch_delete(store, &name, force)?;
            return repo_item(store, plan, yes, dry_run);
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Plan `step`, then (unless `dry`) let `confirm` see what it would do and
/// run it: what it did, or a stale error when the repository moved meanwhile.
fn git_step(
    store: &Store,
    step: crate::operation::git::Step,
    dry: bool,
    confirm: impl FnOnce(&crate::operation::git::Done) -> Result<()>,
) -> Result<crate::operation::git::Done> {
    use crate::operation::What;
    use crate::operation::git::{self, Ran};
    let stash = matches!(step, git::Step::StashPush | git::Step::StashPop(_));
    let plan = git::plan(store, step)?;
    if dry {
        return Ok(plan.would);
    }
    confirm(&plan.would)?;
    let ran = git::run(store, &plan.step, &plan.guard).map(|o| o.what);
    let stale = |e: &anyhow::Error| crate::error::classify(e).0 == Kind::Stale;
    match ran {
        Ok(What::Ran(Ran::Done(done))) => Ok(done),
        Err(e) if !stale(&e) => Err(e),
        Ok(What::Pending { .. }) => unreachable!("it needs no human"),
        // The CLI says it as it always did; the plan now is its dry run.
        Err(_) | Ok(What::Ran(Ran::Changed(_))) => Err(DwError::new(
            Kind::Stale,
            if stash {
                "state changed since stash preview; review again"
            } else {
                "state changed since the plan; review again"
            },
        )
        .into()),
    }
}

fn confirm_stash(s: &crate::stashes::Stash, yes: bool) -> Result<()> {
    use std::io::IsTerminal;
    let json = json();
    if yes {
        return Ok(());
    }
    let message = format!(
        "HOME: {}; index: {}",
        s.paths.join(", "),
        s.index_paths.join(", ")
    );
    if json || !std::io::stdin().is_terminal() {
        return Err(DwError::new(
            Kind::NeedsApproval,
            format!("{message}; preview with --dry-run and confirm with --yes"),
        )
        .into());
    }
    println!("{message}\nProceed after a safety snapshot? y/N");
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    if !matches!(answer.trim(), "y" | "Y" | "yes") {
        return Err(changes_refuse("cancelled"));
    }
    Ok(())
}
pub fn stash_cmd(store: &Store, action: crate::cli::StashCmd) -> Result<ExitCode> {
    use crate::cli::StashCmd;
    let json = json();
    require_initialised(store)?;
    match action {
        StashCmd::List => {
            let list = crate::stashes::list(store)?;
            if json {
                print_json(&list)?;
            } else {
                for s in list {
                    println!(
                        "{} HOME: {}; index: {}",
                        s.id,
                        s.paths.join(", "),
                        s.index_paths.join(", ")
                    );
                }
            }
        }
        StashCmd::Push { dry_run, yes } => {
            use crate::operation::git::{Done, Step};
            let confirm = |d: &Done| match d {
                Done::Stashed(s) => confirm_stash(s, yes),
                _ => Ok(()),
            };
            let (Done::Stashed(s) | Done::Popped(s)) =
                git_step(store, Step::StashPush, dry_run, confirm)?
            else {
                unreachable!("a stash step")
            };
            if json {
                print_json(&json!({"dry_run":dry_run,"stash":s}))?;
            } else {
                println!(
                    "{} stash {}: HOME {}; index {}",
                    if dry_run { "Would push" } else { "Pushed" },
                    s.id,
                    s.paths.join(", "),
                    s.index_paths.join(", ")
                );
            }
        }
        StashCmd::Pop { id, dry_run, yes } => {
            use crate::operation::git::{Done, Step};
            let confirm = |d: &Done| match d {
                Done::Popped(s) => confirm_stash(s, yes),
                _ => Ok(()),
            };
            let (Done::Stashed(s) | Done::Popped(s)) =
                git_step(store, Step::StashPop(id), dry_run, confirm)?
            else {
                unreachable!("a stash step")
            };
            if json {
                print_json(&json!({"dry_run":dry_run,"stash":s}))?;
            } else {
                println!(
                    "{} {}: HOME {}; index {}",
                    if dry_run { "Would pop" } else { "Popped" },
                    s.id,
                    s.paths.join(", "),
                    s.index_paths.join(", ")
                );
            }
        }
        StashCmd::Drop { id, dry_run, yes } => {
            use crate::operation::repo_items;
            let plan = repo_items::plan_stash_drop(store, id.as_deref())?;
            return repo_item(store, plan, yes, dry_run);
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Delete a branch or drop a stash, as planned.
fn repo_item(
    store: &Store,
    plan: crate::operation::repo_items::Plan,
    yes: bool,
    dry_run: bool,
) -> Result<ExitCode> {
    use crate::operation::repo_items::{self, Done, Plan};
    let json = json();
    let (Plan::BranchDelete { item, .. } | Plan::StashDrop { item, .. }) = &plan;
    if dry_run {
        return submit(store, vec![item.clone()], false, true);
    }
    let agreed = agreed(store, std::slice::from_ref(item), yes)?;
    decided(
        store,
        &repo_items::run(store, plan, agreed)?,
        |done, _| match (json, done) {
            (true, Done::Deleted(name)) => print_json(&json!({"deleted": name})),
            (true, Done::Dropped(id)) => print_json(&json!({"dropped": id})),
            (false, _) => {
                done.lines().iter().for_each(|l| println!("{l}"));
                Ok(())
            }
        },
    )
}

#[allow(clippy::too_many_arguments)]
pub fn restore_at_cmd(
    store: &Store,
    at: Option<&str>,
    paths: &[String],
    all: bool,
    clear: bool,
    dry: bool,
) -> Result<ExitCode> {
    let json = json();
    require_initialised(store)?;
    let sel = home_selectors(store, paths, all, "restore")?;
    let result = if clear {
        crate::restores::clear(store, sel.as_deref(), dry)?
    } else {
        use crate::operation::git::{Done, Step};
        let step = Step::Restore(at.expect("clap requires --at").into(), sel);
        match git_step(store, step, dry, |_| Ok(()))? {
            Done::Marked { candidates, .. } => candidates,
            _ => unreachable!("a restore step"),
        }
    };
    if json {
        print_json(&json!({"dry_run":dry,"cleared":clear,"candidates":result}))?;
    } else {
        for c in result {
            println!(
                "{} ~/{}, from {}{}",
                if clear {
                    "Clear candidate"
                } else {
                    "Restore candidate"
                },
                c.path,
                c.commit,
                if c.conflict {
                    " (Conflict: local edits)"
                } else {
                    " (Incoming; review then apply)"
                }
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub fn show_cmd(store: &Store, commit: &str, path: Option<&str>) -> Result<ExitCode> {
    use std::io::IsTerminal;
    let json = json();
    require_initialised(store)?;
    let c = crate::history::commit_info(store, commit)?;
    let diff = crate::history::diff(store, &c.hash, path)?;
    if json {
        print_json(&json!({"commit": c, "diff": diff}))?;
    } else {
        print!("{}", crate::history::header(&c));
        if std::io::stdout().is_terminal() {
            print!(
                "{}",
                changes::through_delta(store, &diff, None).unwrap_or(diff)
            );
        } else {
            print!("{diff}");
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub fn revert_cmd(store: &Store, commit: &str, dry_run: bool) -> Result<ExitCode> {
    let json = json();
    require_initialised(store)?;
    if dry_run {
        let (c, files) = crate::history::plan_revert(store, commit)?;
        if json {
            print_json(&json!({"dry_run": true, "commit": c, "files": files}))?;
        } else {
            println!("Would revert {} {}:", c.short, c.subject);
            for f in &files {
                println!("  {f}");
            }
        }
        return Ok(ExitCode::SUCCESS);
    }
    let crate::operation::What::Ran(crate::operation::undo::Done::Reverted(c)) =
        crate::operation::undo::revert(store, commit)?.what
    else {
        unreachable!("reverting needs no human")
    };
    if json {
        print_json(&c)?;
    } else {
        println!(
            "Reverted in {}. Changed files are Incoming; use `dw apply`.",
            c.short
        );
    }
    Ok(ExitCode::SUCCESS)
}

pub fn apply_cmd(store: &Store, paths: &[String], all: bool, dry_run: bool) -> Result<ExitCode> {
    let json = json();
    let sel = home_selectors(store, paths, all, "apply")?;
    let a = if dry_run {
        crate::operation::apply::plan(store, sel.as_deref())?
    } else {
        let crate::operation::What::Ran(a) =
            crate::operation::apply::run(store, sel.as_deref())?.what
        else {
            unreachable!("applying needs no human")
        };
        a
    };
    if json {
        print_json(&a)?;
    } else {
        let verb = if dry_run { "would apply" } else { "applied" };
        if dry_run && !a.replaced_existing.is_empty() {
            print_replaced(&a.replaced_existing, None);
        }
        for f in &a.applied {
            println!("{verb} ~/{f}");
        }
        for f in &a.conflicts {
            println!(
                "{}",
                crate::requests::skip_line(
                    &format!("~/{f}"),
                    &format!(
                        "conflict, changed here and in the repository — run `dw resolve ~/{f}`"
                    )
                )
            );
        }
        for f in &a.failed {
            println!("FAILED  ~/{f}");
        }
        for f in &a.vault_locked {
            println!(
                "{}",
                crate::requests::skip_line(
                    &format!("~/{f}"),
                    "vault locked — run `dw vault unlock`, then apply again"
                )
            );
        }
        if let Some(id) = &a.snapshot {
            println!("snapshot {id} taken first");
        }
        if !dry_run && !a.replaced_existing.is_empty() {
            print_replaced(&a.replaced_existing, a.snapshot.as_deref());
        }
        if a.applied.is_empty() && a.failed.is_empty() && a.vault_locked.is_empty() {
            println!("Nothing incoming to apply.");
        }
        if let Some(e) = &a.error {
            eprintln!("{e}");
        }
    }
    Ok(if !a.failed.is_empty() {
        ExitCode::from(Kind::Error.code())
    } else {
        ExitCode::SUCCESS
    })
}

/// The files apply overwrites that dotwarden never wrote here, with the way back.
fn print_replaced(files: &[String], snapshot: Option<&str>) {
    println!("replaced existing files (they were not written by dotwarden on this machine):");
    for f in files {
        println!("  ~/{f}");
    }
    match snapshot {
        Some(id) => println!(
            "snapshot {id} holds the previous content; undo with `dw snapshot restore {id}`"
        ),
        None => println!("a snapshot is taken first; undo with `dw snapshot restore`"),
    }
}

pub fn push_cmd(
    store: &Store,
    target: Option<&str>,
    all: bool,
    yes: bool,
    dry_run: bool,
) -> Result<ExitCode> {
    use crate::operation::{self, push};
    require_initialised(store)?;
    let targets = match (target, all) {
        (Some(r), _) => vec![r.to_string()],
        (None, true) => remote::names(store)?,
        (None, false) => vec![remote::default_remote(store)?],
    };
    let plan = push::plan(store, &targets)?;
    let agreed = match &plan {
        push::Plan::Push { item, .. } if dry_run => {
            return submit(store, vec![(**item).clone()], false, true);
        }
        push::Plan::Push { item, .. } => agreed(store, std::slice::from_ref(&**item), yes)?,
        push::Plan::UpToDate { .. } if dry_run => {
            let push::Plan::UpToDate { remotes, branch } = plan else {
                unreachable!()
            };
            let done = push::Done::UpToDate {
                remotes,
                branch,
                agent: changes::agent(store).is_some(),
                satisfied: Vec::new(),
            };
            return print_push(
                store,
                &operation::Outcome {
                    what: operation::What::Ran(done),
                    advice: Vec::new(),
                    touched: operation::Touched::default(),
                },
            );
        }
        push::Plan::UpToDate { .. } => yes,
    };
    let outcome = push::run(store, plan, agreed)?;
    print_push(store, &outcome)
}

/// Whether a human saw `items` and said yes: `--yes`, or a yes on a
/// terminal. An agent is never asked; a human who says no stops here.
fn agreed(store: &Store, items: &[Item], yes: bool) -> Result<bool> {
    use std::io::IsTerminal;
    let json = json();
    let needing: Vec<&Item> = items
        .iter()
        .filter(|i| i.request.needs_approval())
        .collect();
    if changes::agent(store).is_some() || yes || needing.is_empty() {
        return Ok(yes);
    }
    let tty = std::io::stdin().is_terminal() && std::io::stdout().is_terminal() && !json;
    if tty && !confirm(store, &needing)? {
        return Err(anyhow::anyhow!("cancelled; nothing was changed"));
    }
    Ok(tty)
}

fn print_push(
    store: &Store,
    outcome: &crate::operation::Outcome<crate::operation::push::Done>,
) -> Result<ExitCode> {
    use crate::operation::{What, push::Done};
    let json = json();
    match &outcome.what {
        What::Pending { added, why } => {
            return print_pending(store, added, &outcome.advice, why.as_deref());
        }
        What::Ran(done) if json => print_json(&match done {
            Done::Pushed { pushed, satisfied } => {
                json!({"pushed": pushed, "pending_removed": satisfied})
            }
            Done::UpToDate { satisfied, .. } => {
                json!({"pushed": [], "nothing_to_push": true, "pending_removed": satisfied})
            }
        })?,
        What::Ran(done) => done.lines().iter().for_each(|l| println!("{l}")),
    }
    Ok(ExitCode::from(outcome.code()))
}

// ---- sync ------------------------------------------------------------------

pub fn sync_cmd(
    store: &Store,
    opts: crate::sync::Opts,
    yes: bool,
    dry_run: bool,
) -> Result<ExitCode> {
    use crate::operation::sync::{Done, Planned};
    use crate::operation::{What, sync as op};
    use std::io::{BufRead, IsTerminal, Write};
    let json = json();
    require_initialised(store)?;
    let tty = !json && std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let agent = changes::agent(store).is_some();
    // A human in a terminal sees the plan and answers; `--yes` answers for one.
    let agreed = tty || yes;
    let asked = tty && !yes && !agent;
    if dry_run {
        let push = op::push_mode(store, agreed);
        let plan = crate::sync::plan(store, &opts, None, push)?;
        if json {
            print_json(&json!({"dry_run": true, "plan": plan}))?;
        } else {
            println!("Dry run: nothing was changed.");
            plan.lines().iter().for_each(|l| println!("{l}"));
        }
        return Ok(ExitCode::SUCCESS);
    }
    if opts.edit && !tty {
        return Err(DwError::usage("-e needs a terminal; pass -m MESSAGE instead").into());
    }
    let mut plan = match op::plan(store, &opts, agreed)?.what {
        What::Ran(Planned::Plan(plan)) => *plan,
        // The CLI says it as the error it always was.
        What::Ran(Planned::Diverged(message)) => return Err(anyhow::anyhow!(message)),
        What::Pending { .. } => unreachable!("planning needs no human"),
    };
    if tty && !agent && plan.stop.is_none() && !plan.vault_locked.is_empty() {
        println!(
            "{} need the vault, which is locked.",
            plan.vault_locked.join(", ")
        );
        if unlock_in_terminal(store) {
            plan = op::replan(store, &opts, &plan, agreed)?;
        } else {
            println!("Going on without them: they are skipped and sync exits 4.");
        }
    }
    if !json {
        plan.lines().iter().for_each(|l| println!("{l}"));
    }
    let done = loop {
        // A known stop with nothing to apply first, or a plan that writes nothing,
        // needs no question (R3).
        if let Some(question) = plan.question()
            && asked
        {
            print!("{question} [Y/n] ");
            std::io::stdout().flush()?;
            let mut line = String::new();
            std::io::stdin().lock().read_line(&mut line)?;
            if !matches!(line.trim(), "" | "y" | "Y" | "yes") {
                return Err(anyhow::anyhow!(
                    "cancelled; nothing was changed after the pull"
                ));
            }
        }
        match op::run(store, &opts, &plan, agreed, tty)?.what {
            What::Ran(Done::Synced(done)) => break *done,
            What::Ran(Done::Changed(now)) => {
                if !json {
                    println!("\nHOME changed since this plan was made; the plan is now:");
                    now.lines().iter().for_each(|l| println!("{l}"));
                }
                plan = *now;
            }
            What::Pending { .. } => unreachable!("a sync's push waits within it"),
        }
    };
    let approve = done.pending_push_id.map(|id| format!("dw approve {id}"));
    if json {
        let mut v = json!({"plan": plan, "done": done});
        let mut next = Vec::new();
        if !done.vault_locked.is_empty() {
            next.push(json!({"actor": "human", "command": "dw vault unlock"}));
        }
        if let Some(c) = &approve {
            next.push(json!({"actor": "human", "command": c}));
        }
        let code = done.code();
        if code != 0 {
            v["stop"] = match &done.stop {
                Some(s) => serde_json::to_value(s)?,
                None if code == Kind::VaultLocked.code() => stop_json(
                    Kind::VaultLocked,
                    &done.vault_summary(agent).unwrap_or_default(),
                ),
                None => stop_json(
                    Kind::NeedsApproval,
                    &format!(
                        "waiting for a human: {}",
                        done.pending_push.as_deref().unwrap_or_default()
                    ),
                ),
            };
            v["next"] = json!(next);
        }
        print_json(&v)?;
    } else {
        done.lines().iter().for_each(|l| println!("{l}"));
        if let Some(s) = &done.stop {
            eprintln!("sync stopped: {}", s.message.trim_end());
        }
        if let Some(v) = done.vault_summary(agent) {
            println!("{v}");
        } else if let (Some(c), None) = (&approve, &done.stop) {
            println!("next: {}", for_actor(store, c));
        }
    }
    Ok(ExitCode::from(done.code()))
}

/// Ask for the vault passphrase inside `dw sync` (and `dw clone`), up to three
/// times. False when it is not given (left empty, cancelled or wrong three times).
pub fn unlock_in_terminal(store: &Store) -> bool {
    use crate::vault::{self, Prompt};
    for _ in 0..3 {
        let Ok(pass) = vault::read_secret(
            store,
            Prompt::Passphrase,
            "Vault passphrase (empty skips those files)",
        ) else {
            return false;
        };
        if pass.is_empty() {
            return false;
        }
        match vault::unlock(store, &pass) {
            Ok(()) => {
                println!("Vault unlocked.");
                return true;
            }
            Err(e) => eprintln!("{e:#}"),
        }
    }
    false
}

// ---- assignments and machines -------------------------------------------------

pub struct AssignArgs {
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub unset: Vec<String>,
    pub clear: bool,
}

pub fn assign_cmd(
    store: &Store,
    paths: &[String],
    args: &AssignArgs,
    apply: bool,
    dry_run: bool,
) -> Result<ExitCode> {
    use crate::assign::Side;
    require_initialised(store)?;
    let mut edits: Vec<crate::machines::Edit> = Vec::new();
    edits.extend(
        args.include
            .iter()
            .map(|t| (t.clone(), Some(Side::Include))),
    );
    edits.extend(
        args.exclude
            .iter()
            .map(|t| (t.clone(), Some(Side::Exclude))),
    );
    edits.extend(args.unset.iter().map(|t| (t.clone(), None)));
    if edits.is_empty() && !args.clear {
        return Err(
            DwError::usage("nothing to do: give --include, --exclude, --unset or --clear").into(),
        );
    }
    let cwd = cwd()?;
    let mut homes = Vec::new();
    for p in paths {
        homes.push(crate::home_paths::resolve_home_path(store, p, &cwd)?);
    }
    let ctx = Ctx::load(store)?;
    let item = crate::machines::plan_assign(
        store,
        &ctx,
        &homes,
        &edits,
        args.clear,
        &pending::requester(store),
    )?;
    submit(store, vec![item], apply, dry_run)
}

pub fn variant_edit(
    store: &Store,
    add: bool,
    path: &str,
    target: &str,
    apply: bool,
    dry_run: bool,
) -> Result<ExitCode> {
    require_initialised(store)?;
    let hp = crate::home_paths::resolve_home_path(store, path, &cwd()?)?;
    let ctx = Ctx::load(store)?;
    let requester = pending::requester(store);
    let item = if add {
        crate::variants::plan_add(store, &ctx, &hp, target, &requester)?
    } else {
        crate::variants::plan_remove(store, &ctx, &hp, target, &requester)?
    };
    submit(store, vec![item], apply, dry_run)
}

pub fn variant_list(store: &Store, path: Option<&str>) -> Result<ExitCode> {
    let json = json();
    require_initialised(store)?;
    let only = match path {
        Some(p) => Some(crate::home_paths::resolve_home_path(store, p, &cwd()?)?.rel),
        None => None,
    };
    let list = crate::variants::list(store, only.as_deref())?;
    if json {
        print_json(&json!({"variants": list}))?;
    } else if list.is_empty() {
        println!("No variants.");
    }
    for s in &list {
        if json {
            break;
        }
        println!(
            "~/{}: {}",
            s.path,
            match (&s.receives, &s.clash) {
                (_, Some(c)) => format!("BLOCKED, {c}"),
                (Some(r), None) => format!("this machine receives {r}"),
                _ => String::new(),
            }
        );
        let default_here = s.receives.as_deref() == Some("default");
        println!(
            "  default{}",
            if default_here {
                "  <- this machine"
            } else {
                ""
            }
        );
        for t in &s.targets {
            let here = s.receives.as_deref() == Some(t.as_str());
            println!("  {t}{}", if here { "  <- this machine" } else { "" });
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub fn values_set(
    store: &Store,
    name: &str,
    value: &str,
    target: Option<&str>,
    apply: bool,
    dry_run: bool,
) -> Result<ExitCode> {
    require_initialised(store)?;
    let ctx = Ctx::load(store)?;
    let item =
        crate::values::plan_set(store, &ctx, name, target, value, &pending::requester(store))?;
    submit(store, vec![item], apply, dry_run)
}

pub fn values_unset(
    store: &Store,
    name: &str,
    target: Option<&str>,
    apply: bool,
    dry_run: bool,
) -> Result<ExitCode> {
    require_initialised(store)?;
    let ctx = Ctx::load(store)?;
    let item = crate::values::plan_unset(store, &ctx, name, target, &pending::requester(store))?;
    submit(store, vec![item], apply, dry_run)
}

pub fn values_remove(
    store: &Store,
    name: &str,
    force: bool,
    apply: bool,
    dry_run: bool,
) -> Result<ExitCode> {
    require_initialised(store)?;
    let ctx = Ctx::load(store)?;
    let item = crate::values::plan_remove(store, &ctx, name, force, &pending::requester(store))?;
    let agreed = apply && !dry_run && agreed(store, std::slice::from_ref(&item), false)?;
    let extras = Extras {
        agreed,
        ..Extras::default()
    };
    submit_with(store, vec![item], &[], extras, apply, dry_run)
}

pub fn values_wire(
    store: &Store,
    path: &str,
    name: &str,
    literal: Option<&str>,
    apply: bool,
    dry_run: bool,
) -> Result<ExitCode> {
    require_initialised(store)?;
    let hp = crate::home_paths::resolve_home_path(store, path, &cwd()?)?;
    let ctx = Ctx::load(store)?;
    let item = crate::values::plan_wire_literal(
        store,
        &ctx,
        &hp,
        name,
        literal,
        &pending::requester(store),
    )?;
    submit(store, vec![item], apply, dry_run)
}

pub fn values_list(store: &Store) -> Result<ExitCode> {
    let json = json();
    require_initialised(store)?;
    let rows = crate::values::list(store)?;
    if json {
        print_json(&json!({"values": rows}))?;
        return Ok(ExitCode::SUCCESS);
    }
    if rows.is_empty() {
        println!("No values.");
    }
    for r in &rows {
        println!("{} ({})  default {}", r.name, r.kind, r.default);
        for o in &r.overrides {
            println!("  {} = {}", o.target, o.value);
        }
        if let (Some(v), Some(from)) = (&r.here, &r.here_from) {
            println!("  this machine: {v} ({from})");
        }
        if !r.files.is_empty() {
            println!(
                "  used by {}",
                r.files
                    .iter()
                    .map(|f| format!("~/{f}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub fn values_show(store: &Store, name: &str) -> Result<ExitCode> {
    let json = json();
    require_initialised(store)?;
    let rows = crate::values::list(store)?;
    let Some(r) = rows.iter().find(|r| r.name == name) else {
        return Err(crate::error::refuse(format!(
            "variable {name} does not exist"
        )));
    };
    if json {
        print_json(&json!({"value": r}))?;
        return Ok(ExitCode::SUCCESS);
    }
    println!("{} ({})", r.name, r.kind);
    println!("  default: {}", r.default);
    for o in &r.overrides {
        println!("  {}: {}", o.target, o.value);
    }
    match (&r.here, &r.here_from) {
        (Some(v), Some(from)) => println!("  this machine receives {v} ({from})"),
        _ => println!("  this machine is not in the registry"),
    }
    for f in &r.files {
        println!("  used by ~/{f}");
    }
    Ok(ExitCode::SUCCESS)
}

pub fn machine_list(store: &Store) -> Result<ExitCode> {
    let json = json();
    require_initialised(store)?;
    let machines = crate::machines::list(store)?;
    if json {
        print_json(&json!({"machines": machines}))?;
    } else {
        for l in &machines {
            let m = &l.machine;
            println!(
                "{}{:<16} {:<7} {:<12} {}{}",
                if l.this_machine { "* " } else { "  " },
                m.name,
                m.platform,
                m.distribution,
                if m.families.is_empty() {
                    "-".to_string()
                } else {
                    m.families.join(",")
                },
                if m.retired { "  (retired)" } else { "" }
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub fn machine_add(
    store: &Store,
    machine: crate::machine::Machine,
    apply: bool,
    dry_run: bool,
) -> Result<ExitCode> {
    require_initialised(store)?;
    let ctx = Ctx::load(store)?;
    let item = crate::machines::plan_add(store, &ctx, machine, &pending::requester(store))?;
    submit(store, vec![item], apply, dry_run)
}

pub fn machine_rename(
    store: &Store,
    old: &str,
    new: &str,
    apply: bool,
    dry_run: bool,
) -> Result<ExitCode> {
    require_initialised(store)?;
    let ctx = Ctx::load(store)?;
    let item = crate::machines::plan_rename(store, &ctx, old, new, &pending::requester(store))?;
    submit(store, vec![item], apply, dry_run)
}

pub fn machine_retire(store: &Store, name: &str, yes: bool, dry_run: bool) -> Result<ExitCode> {
    require_initialised(store)?;
    let ctx = Ctx::load(store)?;
    let item = crate::machines::plan_retire(store, &ctx, name, &pending::requester(store))?;
    if dry_run {
        return submit(store, vec![item], false, true);
    }
    let agreed = agreed(store, std::slice::from_ref(&item), yes)?;
    let outcome = crate::operation::items::run(
        store,
        vec![item],
        crate::operation::items::Mode::Apply,
        agreed,
    )?;
    print_items(store, &outcome)
}

pub fn machine_preview(store: &Store, name: &str, diff: bool) -> Result<ExitCode> {
    let json = json();
    require_initialised(store)?;
    let p = crate::machines::preview_as(store, name, diff)?;
    if json {
        print_json(&p)?;
    } else {
        println!(
            "{} would receive {} tracked file(s):",
            p.machine.name,
            p.files.len()
        );
        for l in p.lines() {
            println!("  {l}");
        }
        if let Some(d) = &p.diff {
            println!();
            if d.trim().is_empty() {
                println!("No difference from this machine's HOME.");
            } else {
                print!("{d}");
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub fn machine_use(store: &Store, name: &str, dry_run: bool) -> Result<ExitCode> {
    let json = json();
    require_initialised(store)?;
    let m = match crate::operation::machine::use_machine(store, name, dry_run)?.what {
        crate::operation::What::Ran(m) => m,
        _ => unreachable!("choosing a machine needs no approval"),
    };
    if json {
        print_json(&json!({"machine": m, "dry_run": dry_run}))?;
    } else {
        let now = if dry_run { "would become" } else { "is now" };
        println!(
            "This computer {now} {name} ({}/{})",
            m.platform, m.distribution
        );
    }
    Ok(ExitCode::SUCCESS)
}

pub fn activity_cmd(store: &Store, count: usize, actor: Option<&str>) -> Result<ExitCode> {
    let json = json();
    let entries = crate::agent::read(&store.dirs, count, actor)?;
    if json {
        print_json(&entries)?;
    } else if entries.is_empty() {
        println!("No activity recorded.");
    } else {
        for e in &entries {
            println!(
                "{}  {:<12} {}  (exit {})",
                e.time, e.actor, e.command, e.exit
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub fn man_cmd(dir: Option<&std::path::Path>) -> Result<ExitCode> {
    match dir {
        Some(d) => {
            let pages = crate::share::write_man_pages(d)?;
            println!("Wrote {} man pages to {}", pages.len(), d.display());
        }
        None => crate::share::render_man_page(&mut std::io::stdout())?,
    }
    Ok(ExitCode::SUCCESS)
}

pub fn completions_cmd(
    shell: Option<clap_complete::Shell>,
    dir: Option<&std::path::Path>,
) -> Result<ExitCode> {
    match (shell, dir) {
        (_, Some(d)) => {
            let files = crate::share::write_completions(d)?;
            println!(
                "Wrote {} completion scripts to {}",
                files.len(),
                d.display()
            );
        }
        (Some(shell), None) => crate::share::render_completion(shell, &mut std::io::stdout()),
        (None, None) => unreachable!("clap requires a shell or --dir"),
    }
    Ok(ExitCode::SUCCESS)
}

/// The agent skill shipped inside the binary.
pub const SKILL: &str = include_str!("../skills/dotwarden/SKILL.md");

pub fn skill_cmd(install: Option<&std::path::Path>, force: bool) -> Result<ExitCode> {
    let json = json();
    let Some(dir) = install else {
        if json {
            print_json(&json!({"name": "dotwarden", "content": SKILL}))?;
        } else {
            print!("{SKILL}");
        }
        return Ok(ExitCode::SUCCESS);
    };
    let file = dir.join("dotwarden").join("SKILL.md");
    if let Ok(existing) = std::fs::read_to_string(&file)
        && existing != SKILL
        && !force
    {
        return Err(anyhow::anyhow!(
            "{} exists and differs; use --force to replace it",
            file.display()
        ));
    }
    crate::fsutil::write_atomic(&file, SKILL)?;
    if json {
        print_json(&json!({"installed": file}))?;
    } else {
        println!("Installed {}", file.display());
    }
    Ok(ExitCode::SUCCESS)
}
