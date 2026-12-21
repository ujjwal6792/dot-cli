//! Golden files of every command's `--json` output and of its text beside it
//! (T35): each scenario runs twice in fresh machines, once with `--json` on
//! every step and once without, and both records must equal the files in
//! `tests/golden/` byte for byte once scrubbed (see `scrub`).
//!
//! `DOTWARDEN_BLESS=1 cargo test --test golden` writes the files instead. The
//! scenes record this computer's detection as a Mac, so they run on macOS only;
//! never bless them elsewhere.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;

use regex::Regex;

use common::TestEnv;

const PASS: &str = "correct horse battery";
const SECRET: &str = "Golden-Secret-77aa";

/// One machine of a scenario, with its name in the record.
struct Machine {
    name: &'static str,
    t: TestEnv,
}

/// A scenario being recorded: its machines, the shared remote and the record.
struct Scene {
    json: bool,
    machines: Vec<Machine>,
    /// Where the bare remotes and other files outside every HOME live.
    outside: tempfile::TempDir,
    record: String,
    /// The last step's stdout before scrubbing.
    last: String,
}

fn machine_env() -> TestEnv {
    let mut t = TestEnv::new();
    let rt = t.root.path().canonicalize().unwrap().join("rt");
    fs::create_dir_all(&rt).unwrap();
    t.set("XDG_RUNTIME_DIR", rt);
    t.set("DOTWARDEN_TEST_WORK_FACTOR", "4");
    t.set("DOTWARDEN_TEST_NEW_PASSPHRASE", PASS);
    t.set("DOTWARDEN_TEST_PASSPHRASE", PASS);
    t.set("DOTWARDEN_TEST_SECRET_VALUE", SECRET);
    t
}

impl Scene {
    fn new(json: bool, names: &[&'static str]) -> Self {
        Scene {
            json,
            machines: names
                .iter()
                .map(|&name| Machine {
                    name,
                    t: machine_env(),
                })
                .collect(),
            outside: tempfile::Builder::new()
                .prefix("dw-out-")
                .tempdir()
                .unwrap(),
            record: String::new(),
            last: String::new(),
        }
    }

    fn m(&self, name: &str) -> &TestEnv {
        &self.machines.iter().find(|m| m.name == name).unwrap().t
    }

    fn outside(&self) -> PathBuf {
        self.outside.path().canonicalize().unwrap()
    }

    /// A bare repository outside every HOME.
    fn bare(&self, name: &str) -> String {
        let p = self.outside().join(name);
        let t = &self.machines[0].t;
        t.git(
            &self.outside(),
            &[
                "init",
                "--bare",
                "--quiet",
                "--initial-branch=main",
                p.to_str().unwrap(),
            ],
        );
        p.display().to_string()
    }

    fn set(&mut self, on: &str, key: &str, value: &str) {
        let m = self.machines.iter_mut().find(|m| m.name == on).unwrap();
        m.t.set(key, value);
    }

    fn write(&self, on: &str, rel: &str, content: &str) {
        let p = self.m(on).home.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, content).unwrap();
    }

    /// Run `dw args` on machine `on` as a human and record it.
    fn dw(&mut self, on: &str, args: &[&str]) {
        self.run(on, None, args);
    }

    /// The same, asked by the agent `fable`.
    fn agent(&mut self, on: &str, args: &[&str]) {
        self.run(on, Some("fable"), args);
    }

    fn run(&mut self, on: &str, agent: Option<&str>, args: &[&str]) {
        let mut all = args.to_vec();
        if self.json {
            all.push("--json");
        }
        let t = self.m(on);
        let mut c = Command::new(env!("CARGO_BIN_EXE_dotwarden"));
        c.args(&all)
            .env_clear()
            .envs(&t.env)
            .current_dir(&t.home)
            .stdin(Stdio::null());
        if let Some(a) = agent {
            c.env("DOTWARDEN_AGENT", a);
        }
        let o = c.output().unwrap();
        let who = agent.map_or(String::new(), |a| format!(" (agent {a})"));
        let entry = format!(
            "$ [{on}]{who} dw {}\nexit {}\n--- stdout\n{}--- stderr\n{}\n",
            all.join(" "),
            o.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr),
        );
        self.last = String::from_utf8_lossy(&o.stdout).into_owned();
        let entry = self.scrub(&entry);
        self.record.push_str(&entry);
    }

    /// A JSON answer read for the scenario's own use, not recorded.
    fn read(&self, on: &str, args: &[&str]) -> serde_json::Value {
        self.m(on).dw_json(args)
    }

    /// Every object id the scenario's repositories know, newest first.
    fn object_ids(&self) -> Vec<String> {
        let mut ids = Vec::new();
        let mut repos: Vec<PathBuf> = self
            .machines
            .iter()
            .flat_map(|m| [m.t.dirs().repo(), m.t.home.join(".cfg")])
            .collect();
        if let Ok(rd) = fs::read_dir(self.outside()) {
            repos.extend(rd.flatten().map(|e| e.path()));
        }
        for repo in repos {
            if !repo.join("HEAD").exists() && !repo.join(".git").exists() {
                continue;
            }
            let t = &self.machines[0].t;
            let mut c = t.store().git_command(&repo);
            c.args(["rev-list", "--all", "--reflog", "--objects"]);
            if let Ok(o) = c.output() {
                ids.extend(
                    String::from_utf8_lossy(&o.stdout)
                        .lines()
                        .filter_map(|l| l.split(' ').next())
                        .map(str::to_string),
                );
            }
        }
        ids
    }

    /// The one place output is made deterministic:
    /// - each machine's temporary root becomes `<name>` (its HOME `<name>/home`),
    ///   the folder outside every HOME `<outside>`, as `/private/var` or `/var`,
    ///   and this checkout `<checkout>`;
    /// - object ids (commits, trees, blobs) of the scenario's repositories,
    ///   7 to 40 digits, and every full 40-digit id become `<id>`;
    /// - the random names of vault files become `<file-id>`, a recovery code
    ///   `<recovery-code>` and an archive's compressed size `"bytes": <n>`;
    /// - times (RFC 3339, git's dates, snapshot names, stash ids, ages) become
    ///   `<time>`, as do the nanosecond mtimes in fingerprints and state names.
    fn scrub(&self, s: &str) -> String {
        let mut s = s.to_string();
        let mut roots: Vec<(PathBuf, String)> = self
            .machines
            .iter()
            .map(|m| {
                (
                    m.t.root.path().canonicalize().unwrap(),
                    format!("<{}>", m.name),
                )
            })
            .collect();
        roots.push((self.outside(), "<outside>".into()));
        roots.push((env!("CARGO_MANIFEST_DIR").into(), "<checkout>".into()));
        for (root, name) in roots {
            let canon = root.display().to_string();
            let short = canon.strip_prefix("/private").unwrap_or(&canon).to_string();
            s = s.replace(&canon, &name).replace(&short, &name);
        }
        let mut files = self.vault_file_ids();
        files.extend(VAULT_FILE.captures_iter(&s).map(|c| c[1].to_string()));
        for id in files {
            s = s.replace(&id, "<file-id>");
        }
        let ids = self.object_ids();
        s = HEX
            .replace_all(&s, |c: &regex::Captures| {
                let h = &c[0];
                if h.len() == 40 || ids.iter().any(|id| id.starts_with(h)) {
                    "<id>".to_string()
                } else {
                    h.to_string()
                }
            })
            .into_owned();
        for re in TIMES.iter() {
            s = re.replace_all(&s, "<time>").into_owned();
        }
        s = RECOVERY.replace_all(&s, "<recovery-code>").into_owned();
        BYTES.replace_all(&s, "\"bytes\": <n>").into_owned()
    }

    /// The random names of the files the scenario's vaults hold now; names
    /// held only earlier are found in the output by `VAULT_FILE`.
    fn vault_file_ids(&self) -> Vec<String> {
        let mut ids = Vec::new();
        for m in &self.machines {
            let dir = m.t.dirs().repo().join("home/.dotwarden/vault/files");
            for e in fs::read_dir(dir).into_iter().flatten().flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if let Some(id) = name.strip_suffix(".age") {
                    ids.push(id.to_string());
                }
            }
        }
        ids
    }

    fn finish(self, name: &str) {
        let kind = if self.json { "json" } else { "text" };
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/golden")
            .join(format!("{name}.{kind}"));
        if std::env::var_os("DOTWARDEN_BLESS").is_some() {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, &self.record).unwrap();
            return;
        }
        let want = fs::read_to_string(&path)
            .unwrap_or_else(|_| panic!("{} is missing: bless it", path.display()));
        if want != self.record {
            let new = path.with_extension(format!("{kind}.new"));
            fs::write(&new, &self.record).unwrap();
            let first = want
                .lines()
                .zip(self.record.lines())
                .position(|(a, b)| a != b)
                .unwrap_or(want.lines().count().min(self.record.lines().count()));
            panic!(
                "{} differs from the golden file at line {}: see {}",
                path.display(),
                first + 1,
                new.display()
            );
        }
    }
}

static HEX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b[0-9a-f]{7,40}\b").unwrap());

static RECOVERY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b[A-Z2-7]{4}(-[A-Z2-7]{4}){7}\b").unwrap());

static VAULT_FILE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"vault/files/([0-9a-f]{16})\.age").unwrap());

static BYTES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""bytes": \d+"#).unwrap());

static TIMES: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"\d{4}-\d\d-\d\d[T ]\d\d:\d\d(:\d\d)?(\.\d+)?(Z|[+-]\d\d:?\d\d)?",
        r"\d{8}T\d{6}Z?(-\d+)?",
        r"\b\d+ (seconds?|minutes?|hours?|days?) ago\b",
        r"\bjust now\b",
        r"\b\d{10}-[0-9a-f]{16}\b",
        r"\b\d{16,20}\b",
        r#""[a-z_]*(time|created|at|when|push|unix)[a-z_]*": ?\d{9,}"#,
    ]
    .iter()
    .map(|r| Regex::new(r).unwrap())
    .collect()
});

// ---- One machine -------------------------------------------------------------

fn one_machine(json: bool) {
    let mut s = Scene::new(json, &["alpha"]);
    let a = "alpha";
    s.dw(a, &["status"]);
    s.dw(a, &["init", "--name", "alpha", "--dry-run"]);
    s.dw(a, &["init", "--name", "alpha", "--no-vault", "--no-remote"]);
    s.dw(a, &["status"]);
    s.write(a, ".a", "one\n");
    s.write(a, ".b", "bee\n");
    s.write(a, ".config/app/x.conf", "x=1\n");
    s.write(a, ".config/app/y.conf", "y=1\n");
    s.dw(a, &["track", ".a", "--dry-run"]);
    s.dw(a, &["track", ".a"]);
    s.dw(a, &["pending", "list"]);
    s.dw(a, &["pending", "show", "1"]);
    s.dw(a, &["pending", "apply", "1", "--dry-run"]);
    s.dw(a, &["pending", "apply", "1"]);
    s.agent(a, &["track", ".b"]);
    s.dw(a, &["pending", "drop", "2"]);
    s.agent(a, &["track", ".b", "--apply"]);
    s.dw(a, &["track", ".config/app", "--apply"]);
    s.dw(a, &["ls"]);
    s.dw(a, &["ls", ".config"]);
    s.dw(a, &["status"]);
    s.dw(a, &["diff"]);
    s.dw(a, &["commit", "-m", "base", "--dry-run"]);
    s.dw(a, &["commit", "-m", "base"]);
    s.dw(a, &["log"]);
    s.dw(a, &["show", "HEAD"]);
    s.write(a, ".a", "two\n");
    s.write(a, ".config/app/z.conf", "z=1\n");
    s.dw(a, &["status"]);
    s.dw(a, &["diff", ".a"]);
    s.dw(a, &["stage", ".a", "--dry-run"]);
    s.dw(a, &["stage", ".a"]);
    s.dw(a, &["unstage", ".a"]);
    s.dw(a, &["stage", "--all"]);
    s.dw(a, &["commit", "-m", "second"]);
    s.dw(a, &["undo", "--list"]);
    s.dw(a, &["undo", "--dry-run"]);
    s.dw(a, &["undo"]);
    s.dw(a, &["commit", "-m", "second again"]);

    s.dw(a, &["hide", "list"]);
    s.dw(a, &["hide", "add", "*.log", "--dry-run"]);
    s.dw(a, &["hide", "add", "*.log", "--apply"]);
    s.dw(a, &["hide", "remove", "*.log", "--apply"]);
    s.dw(a, &["settings", "list"]);
    s.dw(a, &["settings", "get", "theme"]);
    s.dw(a, &["settings", "set", "theme", "light", "--dry-run"]);
    s.dw(a, &["settings", "set", "theme", "light"]);
    s.dw(a, &["settings", "unset", "theme"]);
    s.dw(a, &["settings", "set", "default_branch", "trunk"]);
    s.dw(a, &["pending", "drop", "--all"]);
    s.dw(a, &["settings", "keys"]);
    s.dw(a, &["settings", "get", "nonsense"]);

    s.dw(a, &["machine", "list"]);
    s.dw(
        a,
        &[
            "machine",
            "add",
            "beta",
            "--platform",
            "linux",
            "--distribution",
            "ubuntu",
            "--apply",
        ],
    );
    s.dw(a, &["machine", "rename", "beta", "gamma", "--apply"]);
    s.dw(a, &["machine", "preview", "gamma"]);
    s.dw(
        a,
        &["assign", ".b", "--include", "platform:darwin", "--dry-run"],
    );
    s.dw(
        a,
        &["assign", ".b", "--include", "platform:darwin", "--apply"],
    );
    s.dw(
        a,
        &[
            "variant",
            "add",
            ".b",
            "--target",
            "machine:gamma",
            "--apply",
        ],
    );
    s.dw(a, &["variant", "list"]);
    s.dw(
        a,
        &[
            "variant",
            "remove",
            ".b",
            "--target",
            "machine:gamma",
            "--apply",
        ],
    );
    s.dw(a, &["values", "list"]);
    s.write(a, ".a", "size=12\n");
    s.dw(a, &["stage", ".a"]);
    s.dw(a, &["commit", "-m", "size"]);
    s.dw(a, &["values", "set-variable", "FONT", "12", "--apply"]);
    s.dw(a, &["values", "show", "FONT"]);
    s.dw(a, &["values", "wire", ".a", "FONT", "--dry-run"]);
    s.dw(a, &["values", "wire", ".a", "FONT"]);
    s.dw(a, &["values", "unset-variable", "FONT", "--apply"]);
    s.dw(a, &["values", "set-variable", "SIZE", "3", "--apply"]);
    s.dw(a, &["values", "remove", "SIZE", "--apply"]);
    s.dw(a, &["vault", "status"]);
    s.dw(a, &["vault", "init"]);
    let code = RECOVERY.find(&s.last).unwrap().as_str().to_string();
    s.dw(a, &["values", "add-secret", "TOKEN"]);
    s.dw(a, &["values", "show", "TOKEN"]);
    s.agent(a, &["values", "show", "TOKEN"]);
    s.dw(a, &["vault", "lock"]);
    s.dw(a, &["values", "show", "TOKEN"]);
    s.dw(a, &["vault", "unlock"]);
    s.dw(
        a,
        &[
            "values",
            "unset-secret",
            "TOKEN",
            "--target",
            "machine:gamma",
            "--dry-run",
        ],
    );
    s.set(a, "DOTWARDEN_TEST_NEW_PASSPHRASE", "second passphrase");
    s.dw(a, &["vault", "passwd"]);
    s.set(a, "DOTWARDEN_TEST_PASSPHRASE", "second passphrase");
    s.set(a, "DOTWARDEN_TEST_RECOVERY_CODE", &code);
    s.set(a, "DOTWARDEN_TEST_NEW_PASSPHRASE", PASS);
    s.dw(a, &["vault", "recover"]);
    s.set(a, "DOTWARDEN_TEST_PASSPHRASE", PASS);
    s.dw(a, &["vault", "unlock"]);
    let file = s.outside().join("alpha.age");
    let file = file.to_str().unwrap();
    s.dw(a, &["archive", "export", file]);
    s.dw(a, &["archive", "import", file, "--dry-run"]);
    s.dw(a, &["encrypt", ".b", "--dry-run"]);
    s.dw(a, &["encrypt", ".b", "--apply"]);
    s.dw(a, &["untrack", ".config/app", "--dry-run"]);
    s.dw(a, &["untrack", ".config/app", "--apply"]);
    s.dw(a, &["upgrade-templates", "--dry-run"]);
    s.dw(a, &["commit", "-m", "more"]);

    s.write(a, ".a", "three\n");
    s.dw(a, &["discard", ".a", "--dry-run"]);
    s.dw(a, &["discard", ".a"]);
    s.agent(a, &["discard", ".a"]);
    s.dw(a, &["discard", ".a", "--yes"]);
    s.dw(a, &["snapshot", "list"]);
    let snap = s.read(a, &["snapshot", "list"]);
    let id = snap["snapshots"][0]["id"]
        .as_str()
        .or_else(|| snap[0]["id"].as_str())
        .unwrap_or("none")
        .to_string();
    s.dw(a, &["snapshot", "restore", &id, "--dry-run"]);
    s.dw(a, &["revert", "HEAD", "--dry-run"]);
    s.dw(a, &["revert", "HEAD"]);
    s.dw(a, &["restore", "--at", "HEAD~2", ".a", "--dry-run"]);
    s.dw(a, &["restore", "--at", "HEAD~2", ".a"]);
    s.dw(a, &["restore", "--clear", ".a"]);

    s.dw(a, &["branch", "list"]);
    s.dw(a, &["branch", "create", "topic"]);
    s.dw(a, &["branch", "switch", "topic"]);
    s.dw(a, &["branch", "switch", "main"]);
    s.dw(a, &["branch", "delete", "topic", "--dry-run"]);
    s.dw(a, &["branch", "delete", "topic"]);
    s.agent(a, &["branch", "delete", "topic"]);
    s.dw(a, &["branch", "delete", "topic", "--yes"]);
    s.dw(a, &["stash", "list"]);
    s.write(a, ".a", "stashed\n");
    s.dw(a, &["stash", "push", "--dry-run"]);
    s.dw(a, &["stash", "push", "--yes"]);
    s.dw(a, &["stash", "list"]);
    s.dw(a, &["stash", "pop"]);
    s.dw(a, &["stash", "pop", "--yes"]);
    s.dw(a, &["stash", "push", "--yes"]);
    s.agent(a, &["stash", "drop"]);
    s.dw(a, &["stash", "drop"]);

    s.dw(a, &["machine", "retire", "gamma", "--dry-run"]);
    s.agent(a, &["machine", "retire", "gamma"]);
    s.dw(a, &["approve"]);
    s.dw(a, &["pending", "list"]);
    s.dw(a, &["machine", "retire", "gamma", "--yes"]);
    s.dw(a, &["pending", "drop", "--all"]);
    s.dw(a, &["apply", "--all"]);
    s.dw(a, &["machine", "use", "alpha", "--dry-run"]);
    s.dw(a, &["machine", "use", "alpha"]);
    s.dw(a, &["skill"]);
    let dir = s.outside().join("skills");
    s.dw(a, &["skill", "--install", dir.to_str().unwrap()]);
    s.dw(a, &["activity"]);
    s.dw(a, &["doctor"]);
    s.dw(a, &["status", "--bogus"]);
    s.finish("one_machine");
}

#[test]
#[cfg_attr(
    not(target_os = "macos"),
    ignore = "records this computer's detection as a Mac"
)]
fn one_machine_json() {
    one_machine(true);
}

#[test]
#[cfg_attr(
    not(target_os = "macos"),
    ignore = "records this computer's detection as a Mac"
)]
fn one_machine_text() {
    one_machine(false);
}

// ---- Two machines and a remote -----------------------------------------------

fn two_machines(json: bool) {
    let mut s = Scene::new(json, &["alpha", "beta"]);
    let (a, b) = ("alpha", "beta");
    let url = s.bare("remote.git");
    s.dw(a, &["init", "--name", "alpha"]);
    s.dw(a, &["remote", "list"]);
    s.agent(a, &["remote", "add", "origin", &url]);
    s.dw(a, &["pending", "list"]);
    s.dw(a, &["pending", "drop", "--all"]);
    s.dw(a, &["remote", "add", "origin", &url, "--dry-run"]);
    s.dw(a, &["remote", "add", "origin", &url]);
    s.dw(a, &["remote", "add", "origin", &url, "--yes"]);
    s.dw(a, &["remote", "list"]);
    s.write(a, ".a", "base\n");
    s.dw(a, &["track", ".a", "--apply"]);
    s.dw(a, &["commit", "-m", "base"]);
    s.dw(a, &["push", "--dry-run"]);
    s.dw(a, &["push"]);
    s.agent(a, &["push"]);
    s.dw(a, &["pending", "list"]);
    s.dw(a, &["push", "--yes"]);
    s.dw(a, &["pending", "list"]);
    s.dw(a, &["push", "--yes"]);
    s.dw(a, &["status"]);

    s.dw(b, &["clone", &url, "--name", "beta", "--dry-run"]);
    s.dw(b, &["clone", &url, "--name", "beta"]);
    s.dw(b, &["status"]);
    s.dw(b, &["apply", "--all"]);
    s.write(b, ".a", "from beta\n");
    s.dw(b, &["stage", ".a"]);
    s.dw(b, &["commit", "-m", "beta edit"]);
    s.dw(b, &["push", "--yes"]);

    s.dw(a, &["fetch", "--dry-run"]);
    s.dw(a, &["fetch"]);
    s.dw(a, &["status"]);
    s.dw(a, &["pull", "--dry-run"]);
    s.dw(a, &["pull"]);
    s.dw(a, &["status"]);
    s.dw(a, &["apply", "--all", "--dry-run"]);
    s.dw(a, &["apply", ".a"]);
    s.dw(a, &["status"]);

    // A conflict: an incoming change over a local one.
    s.write(b, ".a", "beta again\n");
    s.dw(b, &["sync", "-m", "beta again", "--yes"]);
    s.write(a, ".a", "alpha local\n");
    s.dw(a, &["pull"]);
    s.dw(a, &["status"]);
    s.dw(a, &["apply", ".a"]);
    s.dw(a, &["resolve", ".a", "--dry-run"]);
    s.agent(a, &["resolve", ".a", "--take", "local"]);
    s.dw(a, &["resolve", ".a", "--take", "local"]);
    s.dw(a, &["status"]);
    s.dw(a, &["commit", "-m", "alpha wins"]);

    // Diverged history, taken in by a merge.
    s.write(b, ".b", "bee\n");
    s.dw(b, &["track", ".b", "--apply"]);
    s.dw(b, &["sync", "-m", "beta b", "--yes"]);
    s.dw(a, &["push", "--yes"]);
    s.dw(a, &["pull"]);
    s.dw(a, &["pull", "--merge", "--dry-run"]);
    s.dw(a, &["pull", "--merge"]);
    s.dw(a, &["status"]);
    s.dw(a, &["pull", "--continue"]);
    s.dw(a, &["pull", "--abort"]);
    s.dw(a, &["status"]);

    // Sync, then stale requests.
    s.write(a, ".a", "alpha synced\n");
    s.dw(a, &["sync", "--dry-run"]);
    s.agent(a, &["sync", "-m", "agent sync"]);
    s.dw(a, &["pending", "list"]);
    s.write(a, ".a", "alpha later\n");
    s.dw(a, &["stage", ".a"]);
    s.dw(a, &["commit", "-m", "later"]);
    s.dw(a, &["pending", "apply", "--all", "--yes"]);
    s.dw(a, &["pending", "list"]);
    s.dw(a, &["sync", "--yes"]);
    s.dw(a, &["sync"]);
    s.dw(b, &["sync"]);

    s.agent(a, &["remote", "remove", "origin"]);
    s.dw(a, &["remote", "remove", "origin", "--dry-run"]);
    s.dw(a, &["remote", "remove", "origin", "--yes"]);
    s.dw(a, &["pending", "drop", "--all"]);
    s.dw(a, &["push", "--yes"]);
    s.finish("two_machines");
}

#[test]
#[cfg_attr(
    not(target_os = "macos"),
    ignore = "records this computer's detection as a Mac"
)]
fn two_machines_json() {
    two_machines(true);
}

#[test]
#[cfg_attr(
    not(target_os = "macos"),
    ignore = "records this computer's detection as a Mac"
)]
fn two_machines_text() {
    two_machines(false);
}

// ---- Import ------------------------------------------------------------------

fn import(json: bool) {
    let mut s = Scene::new(json, &["gamma"]);
    let g = "gamma";
    s.write(g, ".zshrc", "export A=1\n");
    s.write(g, ".config/nvim/init.lua", "-- init\n");
    let t = s.m(g);
    let cfg = t.home.join(".cfg");
    t.git(
        &t.home,
        &["init", "--bare", "--quiet", cfg.to_str().unwrap()],
    );
    let work = format!("--work-tree={}", t.home.display());
    let dir = format!("--git-dir={}", cfg.display());
    t.git(
        &t.home,
        &[&dir, &work, "add", ".zshrc", ".config/nvim/init.lua"],
    );
    t.git(&t.home, &[&dir, &work, "commit", "--quiet", "-m", "dots"]);
    s.dw(g, &["init", "--name", "gamma"]);
    s.dw(g, &["import", "--bare", "~/.cfg", "--dry-run"]);
    s.agent(g, &["import", "--bare", "~/.cfg"]);
    s.dw(g, &["pending", "list"]);
    s.dw(g, &["pending", "apply", "--all"]);
    s.dw(g, &["status"]);
    s.finish("import");
}

#[test]
#[cfg_attr(
    not(target_os = "macos"),
    ignore = "records this computer's detection as a Mac"
)]
fn import_json() {
    import(true);
}

#[test]
#[cfg_attr(
    not(target_os = "macos"),
    ignore = "records this computer's detection as a Mac"
)]
fn import_text() {
    import(false);
}
