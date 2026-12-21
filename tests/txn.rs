//! The repository transaction with real git and chezmoi in an isolated HOME:
//! put-back of index, HEAD and chezmoi's state, failing put-back steps, nesting,
//! the order of the HOME put-back, and a run of pending items that stops.

mod common;

use std::cell::RefCell;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use anyhow::anyhow;
use common::TestEnv;
use dotwarden::txn::{Scope, Step, Txn, TxnError, transact};

/// A repository with one commit and chezmoi's state recording `.a`.
fn base() -> TestEnv {
    let t = TestEnv::new();
    t.dw_ok(&["init", "--name", "testbox"]);
    common::play_mac(&t, "testbox");
    fs::write(t.home.join(".a"), "a\n").unwrap();
    t.dw_ok(&["track", ".a", "--apply"]);
    t.dw_ok(&["commit", "-m", "base"]);
    t
}

fn repo(t: &TestEnv) -> PathBuf {
    t.dirs().repo()
}

fn state_path(t: &TestEnv) -> PathBuf {
    t.dirs().chezmoi_state()
}

/// `(index tree, HEAD, chezmoi's state)`.
fn point(t: &TestEnv) -> (String, String, Vec<u8>) {
    (
        t.git(&repo(t), &["write-tree"]),
        t.git(&repo(t), &["rev-parse", "HEAD"]),
        fs::read(state_path(t)).unwrap(),
    )
}

/// Write and stage a new repository file.
fn stage_new(t: &TestEnv, name: &str) {
    fs::write(repo(t).join(name), "new\n").unwrap();
    t.git(&repo(t), &["add", "-A"]);
}

#[test]
fn a_failing_change_puts_index_head_and_state_back_exactly() {
    let t = base();
    let store = t.store();
    let lock = store.lock().unwrap();
    let before = point(&t);
    assert!(!before.2.is_empty());
    let r = transact(
        &store,
        &lock,
        Scope::RepoAndState,
        || -> anyhow::Result<()> {
            stage_new(&t, "extra");
            t.git(&repo(&t), &["commit", "-q", "-m", "moved"]);
            stage_new(&t, "extra2");
            fs::write(state_path(&t), b"changed").unwrap();
            Err(anyhow!("boom"))
        },
    )
    .unwrap();
    match r {
        Err(TxnError::Restored { source }) => assert_eq!(source.to_string(), "boom"),
        other => panic!("expected Restored, got {other:?}"),
    }
    assert_eq!(point(&t), before);
    assert!(!repo(&t).join("extra").exists());
    assert!(!repo(&t).join("extra2").exists());
}

#[test]
fn a_head_that_cannot_be_read_is_not_taken_for_no_commit() {
    let t = base();
    let store = t.store();
    let lock = store.lock().unwrap();
    let branch = t.git(&repo(&t), &["symbolic-ref", "HEAD"]);
    let before = point(&t);
    t.git(&repo(&t), &["pack-refs", "--all"]);
    let packed = repo(&t).join(".git/packed-refs");
    fs::set_permissions(&packed, fs::Permissions::from_mode(0o000)).unwrap();
    let r = Txn::already_clean(&store, &lock, Scope::Repo).map(|txn| {
        txn.run(|| -> anyhow::Result<()> {
            fs::set_permissions(&packed, fs::Permissions::from_mode(0o644)).unwrap();
            Err(anyhow!("boom"))
        })
    });
    fs::set_permissions(&packed, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(r.is_err(), "the transaction began: {r:?}");
    assert_eq!(t.git(&repo(&t), &["rev-parse", &branch]), before.1);
    assert_eq!(point(&t), before);
}

#[test]
fn a_failing_index_put_back_still_restores_the_state_and_keeps_the_first_error() {
    let t = base();
    let store = t.store();
    let lock = store.lock().unwrap();
    let before = point(&t);
    let r = transact(
        &store,
        &lock,
        Scope::RepoAndState,
        || -> anyhow::Result<()> {
            stage_new(&t, "extra");
            fs::write(repo(&t).join(".git/index.lock"), "").unwrap();
            fs::write(state_path(&t), b"changed").unwrap();
            Err(anyhow!("boom"))
        },
    )
    .unwrap();
    let Err(e @ TxnError::Unrestored { .. }) = r else {
        panic!("expected Unrestored, got {r:?}");
    };
    let shown = e.to_string();
    let TxnError::Unrestored {
        source, failures, ..
    } = e
    else {
        unreachable!()
    };
    assert_eq!(source.to_string(), "boom");
    let steps: Vec<Step> = failures.into_iter().map(|f| f.step).collect();
    assert_eq!(steps, vec![Step::Index]);
    assert!(shown.starts_with("boom; NOT PUT BACK: the index and working tree ("));
    assert!(shown.contains("git read-tree --reset -u"), "{shown}");
    assert_eq!(fs::read(state_path(&t)).unwrap(), before.2);
}

#[test]
fn a_failing_state_put_back_still_restores_the_repository() {
    let t = base();
    let store = t.store();
    let lock = store.lock().unwrap();
    let before = point(&t);
    let r = transact(
        &store,
        &lock,
        Scope::RepoAndState,
        || -> anyhow::Result<()> {
            stage_new(&t, "extra");
            fs::remove_file(state_path(&t)).unwrap();
            fs::create_dir_all(state_path(&t).join("in-the-way")).unwrap();
            Err(anyhow!("boom"))
        },
    )
    .unwrap();
    let Err(TxnError::Unrestored {
        source,
        failures,
        recovery,
    }) = r
    else {
        panic!("expected Unrestored, got {r:?}");
    };
    assert_eq!(source.to_string(), "boom");
    assert_eq!(
        failures.iter().map(|f| f.step.clone()).collect::<Vec<_>>(),
        vec![Step::State]
    );
    assert_eq!(t.git(&repo(&t), &["write-tree"]), before.0);
    assert_eq!(t.git(&repo(&t), &["rev-parse", "HEAD"]), before.1);
    assert!(!repo(&t).join("extra").exists());
    // The saved copy is kept where the recovery line says.
    let copy = format!("{}.saved", state_path(&t).display());
    assert_eq!(fs::read(&copy).unwrap(), before.2);
    assert!(recovery.iter().any(|l| l.contains(&copy)), "{recovery:?}");
}

#[test]
fn an_inner_transaction_puts_back_to_its_own_point_and_the_outer_one_to_its_own() {
    let t = base();
    let store = t.store();
    let lock = store.lock().unwrap();
    let start = point(&t);

    // The inner one fails: back to after A; the outer goes on and keeps A.
    let after_a = transact(&store, &lock, Scope::RepoAndState, || {
        stage_new(&t, "a-file");
        let after_a = point(&t);
        let inner = transact(
            &store,
            &lock,
            Scope::RepoAndState,
            || -> anyhow::Result<()> {
                stage_new(&t, "b-file");
                fs::write(state_path(&t), b"inner").unwrap();
                Err(anyhow!("inner"))
            },
        )?;
        assert!(matches!(inner, Err(TxnError::Restored { .. })));
        assert_eq!(point(&t), after_a);
        Ok(after_a)
    })
    .unwrap()
    .unwrap();
    assert_eq!(point(&t), after_a);
    assert_ne!(after_a.0, start.0);
    assert!(repo(&t).join("a-file").exists());
    assert!(!repo(&t).join("b-file").exists());

    // The inner one succeeds and the outer fails: back to the outer point.
    let r = transact(
        &store,
        &lock,
        Scope::RepoAndState,
        || -> anyhow::Result<()> {
            transact(&store, &lock, Scope::RepoAndState, || {
                stage_new(&t, "c-file");
                fs::write(state_path(&t), b"inner").unwrap();
                Ok(())
            })?
            .map_err(TxnError::into_error)?;
            Err(anyhow!("outer"))
        },
    )
    .unwrap();
    assert!(matches!(r, Err(TxnError::Restored { .. })));
    assert_eq!(point(&t), after_a);
    assert!(!repo(&t).join("c-file").exists());
}

#[test]
fn home_is_put_back_after_the_repository_and_before_the_state_and_only_on_failure() {
    let t = base();
    let store = t.store();
    let lock = store.lock().unwrap();
    let before = point(&t);
    let log = RefCell::new(Vec::new());
    let mut txn = Txn::begin(&store, &lock, Scope::RepoAndState).unwrap();
    txn.also_undo("HOME's files", || {
        let now = point(&t);
        log.borrow_mut().push(format!(
            "home: repo back {}, state back {}",
            now.0 == before.0,
            now.2 == before.2
        ));
        Ok(())
    });
    let r = txn.run(|| -> anyhow::Result<()> {
        stage_new(&t, "extra");
        fs::write(state_path(&t), b"changed").unwrap();
        Err(anyhow!("boom"))
    });
    assert!(matches!(r, Err(TxnError::Restored { .. })));
    assert_eq!(
        *log.borrow(),
        vec!["home: repo back true, state back false".to_string()]
    );
    assert_eq!(point(&t), before);

    log.borrow_mut().clear();
    let mut txn = Txn::begin(&store, &lock, Scope::RepoAndState).unwrap();
    txn.also_undo("HOME's files", || {
        log.borrow_mut().push("home".to_string());
        Ok(())
    });
    txn.run(|| {
        stage_new(&t, "kept");
        Ok(())
    })
    .unwrap();
    assert!(log.borrow().is_empty());
    assert!(repo(&t).join("kept").exists());
}

#[test]
fn a_run_of_pending_items_stops_when_one_cannot_be_put_back() {
    let t = base();
    fs::write(t.home.join(".b"), "b\n").unwrap();
    // Without a terminal both are only added to the pending list: a track, then
    // an assignment (which is not applied in the same batch).
    t.dw_ok(&["track", ".b"]);
    t.dw_ok(&["assign", ".a", "--exclude", "machine:testbox"]);
    let data = repo(&t).join(dotwarden::repo::DATA_FILE);
    let data_before = fs::read(&data).unwrap();
    // A read-only source folder makes the track fail; a read-only state
    // directory makes putting chezmoi's state back fail.
    let source = repo(&t).join("home");
    let state_dir = state_path(&t).parent().unwrap().to_path_buf();
    let mode = |p: &PathBuf, m| fs::set_permissions(p, fs::Permissions::from_mode(m)).unwrap();
    mode(&source, 0o555);
    mode(&state_dir, 0o555);
    let o = t.dw(&["pending", "apply", "--all", "--yes", "--json"]);
    mode(&source, 0o755);
    mode(&state_dir, 0o755);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap_or_else(|_| {
        panic!(
            "no JSON: {}\n{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        )
    });
    let applied = v["applied"].as_array().unwrap_or_else(|| panic!("{v}"));
    assert_eq!(applied.len(), 2, "{v}");
    assert_eq!(applied[0]["status"], "failed");
    let first = applied[0]["message"].as_str().unwrap();
    assert!(first.contains("NOT PUT BACK"), "{first}");
    assert_eq!(applied[1]["status"], "failed");
    let second = applied[1]["message"].as_str().unwrap();
    assert!(second.starts_with("not applied"), "{second}");
    // The assignment never ran: the registry data is as it was.
    assert_eq!(fs::read(&data).unwrap(), data_before);
}

#[test]
fn a_batch_that_cannot_be_put_back_fails_its_items_and_stops_the_review() {
    let t = base();
    fs::write(t.home.join(".b"), "b\n").unwrap();
    fs::write(t.home.join(".c"), "c\n").unwrap();
    // An assignment (only the registry data), two tracks applied as one batch,
    // then another assignment.
    t.dw_ok(&["assign", ".a", "--exclude", "machine:testbox"]);
    t.dw_ok(&["track", ".b"]);
    t.dw_ok(&["track", ".c"]);
    t.dw_ok(&["assign", ".a", "--exclude", "platform:linux"]);
    // chezmoi's lock cannot be opened: the batch's `chezmoi add` fails and so
    // does putting chezmoi's state back; the assignment does not run chezmoi.
    let guard = t.dirs().chezmoi_lock_file();
    let mode = |m| fs::set_permissions(&guard, fs::Permissions::from_mode(m)).unwrap();
    mode(0o000);
    let o = t.dw(&["pending", "apply", "--all", "--yes", "--json"]);
    mode(0o600);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap_or_else(|_| {
        panic!(
            "no JSON: {}\n{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        )
    });
    let applied = v["applied"].as_array().unwrap_or_else(|| panic!("{v}"));
    let kinds: Vec<_> = applied
        .iter()
        .map(|r| r["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["assign", "track", "track", "assign"], "{v}");
    assert_eq!(applied[0]["status"], "applied", "{v}");
    for r in &applied[1..3] {
        assert_eq!(r["status"], "failed", "{v}");
        assert!(
            r["message"].as_str().unwrap().contains("NOT PUT BACK"),
            "{v}"
        );
    }
    assert_eq!(applied[3]["status"], "failed", "{v}");
    let last = applied[3]["message"].as_str().unwrap();
    assert!(last.starts_with("not applied"), "{last}");
}
