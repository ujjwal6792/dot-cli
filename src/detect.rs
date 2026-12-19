//! Secret detection (spec §7): after track and stage, a scanner (known key
//! patterns, secret-looking assignments, high-entropy tokens) and exact matches
//! with existing secrets propose moving the value to the vault and replacing
//! it by a reference. Proposals are pending items; they never contain the
//! value, only where it is (file, line, byte range), and are re-verified when
//! applied. A commit is refused when staged files hold a high-confidence hit.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::sync::OnceLock;

use anyhow::{Context, Result};
use regex::Regex;

use crate::kinds;
use crate::pending::{FileChange, Item, Preview, Request};
use crate::store::Store;
use crate::track::{self, Ctx, new_item_old, refuse};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    /// 0-based line.
    pub line: usize,
    /// Byte range of the value within the line.
    pub start: usize,
    pub end: usize,
    /// A suggestion for the secret's name.
    pub hint: String,
    /// Known key format or private key: precise enough to refuse a commit.
    pub strong: bool,
    /// Only an entropy guess (never used to redact displayed text).
    pub generic: bool,
}

fn patterns() -> &'static [(Regex, &'static str)] {
    static P: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    P.get_or_init(|| {
        [
            (r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b", "AWS_ACCESS_KEY_ID"),
            (r"gh[pousr]_[A-Za-z0-9]{30,}", "GITHUB_TOKEN"),
            (r"github_pat_[A-Za-z0-9_]{40,}", "GITHUB_TOKEN"),
            (r"glpat-[A-Za-z0-9_-]{20,}", "GITLAB_TOKEN"),
            (r"sk-[A-Za-z0-9_-]{24,}", "API_KEY"),
            (r"\b[sr]k_live_[A-Za-z0-9]{24,}", "STRIPE_KEY"),
            (r"xox[baprs]-[A-Za-z0-9-]{10,}", "SLACK_TOKEN"),
            (r"AIza[0-9A-Za-z_-]{35}", "GOOGLE_API_KEY"),
            (r"\bnpm_[A-Za-z0-9]{36}\b", "NPM_TOKEN"),
            (r"\bpypi-[A-Za-z0-9_-]{50,}", "PYPI_TOKEN"),
        ]
        .iter()
        .map(|(r, n)| (Regex::new(r).expect("valid pattern"), *n))
        .collect()
    })
}

fn assignment() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(
            r#"(?i)\b([a-z0-9_.-]*(?:password|passwd|secret|token|api[_-]?key|credential|private[_-]?key|key[_-]?data)[a-z0-9_.-]*|[a-z0-9_.-]*_key|_?auth)["']?\s*[=:]\s*(["']?)([^\s"'#]{8,})"#,
        )
        .expect("valid pattern")
    })
}

/// The password of a URL (`https://user:PASSWORD@host`, `~/.git-credentials`).
fn url_password() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(r"\b[a-zA-Z][a-zA-Z0-9+.-]*://[^/\s:@]+:([^/\s@]+)@").expect("valid pattern")
    })
}

/// A `.netrc` line: `machine HOST login USER password PASSWORD`, or the tokens
/// on lines of their own.
fn netrc_password() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(r"^\s*(?:(?:machine|default|login|account)\b.*\s)?password\s+(\S{6,})")
            .expect("valid pattern")
    })
}

fn private_key_begin() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----").expect("valid pattern")
    })
}

fn token() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"[A-Za-z0-9+/_=-]{28,}").expect("valid pattern"))
}

fn entropy(s: &str) -> f64 {
    let mut counts: BTreeMap<char, f64> = BTreeMap::new();
    for c in s.chars() {
        *counts.entry(c).or_default() += 1.0;
    }
    let n = s.chars().count() as f64;
    -counts
        .values()
        .map(|c| (c / n) * (c / n).log2())
        .sum::<f64>()
}

fn mixed(s: &str) -> bool {
    s.chars().any(|c| c.is_ascii_digit()) && s.chars().any(|c| c.is_ascii_alphabetic())
}

fn hint_from_key(key: &str) -> String {
    let h: String = key
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    let h = h.trim_matches('_').to_string();
    if h.is_empty() { "SECRET".into() } else { h }
}

fn is_identifier_path(v: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    let re = R.get_or_init(|| {
        Regex::new(r"^[A-Za-z_$][A-Za-z0-9_$]*(\[\w+\])*(\.[A-Za-z_$][A-Za-z0-9_$]*(\[\w+\])*)*$")
            .expect("valid")
    });
    !v.starts_with("eyJ") && (v.contains('.') || v.contains('[')) && re.is_match(v)
}

fn is_env_name(v: &str) -> bool {
    v.starts_with(|c: char| c.is_ascii_uppercase())
        && v.chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && (v.contains('_') || !v.chars().any(|c| c.is_ascii_digit()))
}

fn is_placeholder(v: &str) -> bool {
    let l = v.to_ascii_lowercase();
    // `xxxxxxxx`, `********`: a run of one character that is most of the value
    // (AWS session tokens hold runs of `/` and are real).
    let longest = v
        .as_bytes()
        .chunk_by(|a, b| a == b)
        .map(<[u8]>::len)
        .max()
        .unwrap_or(0);
    let run = longest >= 8 && longest * 2 >= v.len();
    run || (v.contains('<') && v.contains('>'))
        || l.starts_with("your")
        || l.starts_with("xxx")
        || l.ends_with("here")
        || l.contains("***")
        || l.contains("changeme")
        || example_word(v)
        || l.contains('…')
        || l.contains("placeholder")
}

/// A value built around the word "example" (`example-token-value`), not a
/// random-looking value that happens to contain it, such as AWS's published
/// example keys, which people copy into real files.
fn example_word(v: &str) -> bool {
    let l = v.to_ascii_lowercase();
    l.contains("example")
        && !l
            .split("example")
            .any(|p| p.len() >= 8 && mixed(p) && entropy(p) >= 3.0)
}

/// A filesystem path (a reference to a file, not a secret).
fn is_path(v: &str) -> bool {
    v.starts_with(['/', '~']) || v.starts_with("./") || v.starts_with("../")
}

/// A word or an identifier (kebab, snake, lower or camel case) without digits,
/// or words joined by `-`/`_` that carry at most a short number (`my_test_key1`).
fn is_plain_word(v: &str) -> bool {
    let letters_only = v
        .chars()
        .all(|c| c.is_ascii_alphabetic() || c == '_' || c == '-')
        && v.chars().filter(char::is_ascii_uppercase).count() <= 3;
    let parts: Vec<&str> = v.split(['_', '-']).collect();
    let words = (2..=3).contains(&parts.len())
        && parts
            .iter()
            .filter(|p| p.chars().all(|c| c.is_ascii_lowercase()))
            .count()
            >= 1
        && parts.iter().all(|p| {
            let digits = p.trim_start_matches(|c: char| c.is_ascii_lowercase());
            !p.is_empty() && digits.len() <= 6 && digits.chars().all(|c| c.is_ascii_digit())
        });
    letters_only || words
}

/// Whether the value of a secret-looking assignment is probably a real secret
/// and not code, a placeholder or an ordinary word.
fn looks_like_secret(value: &str, quoted: bool) -> bool {
    if value.starts_with(['$', '{', '<', '[', '@', '%'])
        || value.contains(['(', ')'])
        || value.contains("${")
        || value.contains("://")
    {
        return false;
    }
    let v = value.trim_matches(['`', ',', ';', '!']);
    if is_identifier_path(v)
        || is_env_name(v)
        || is_placeholder(v)
        || is_path(v)
        || is_plain_word(v)
    {
        return false;
    }
    if quoted {
        entropy(v) >= 3.0 || v.len() >= 16
    } else {
        mixed(v) || entropy(v) >= 4.0
    }
}

/// True for a line that already uses references or looks like code, not data.
fn skip_line(line: &str) -> bool {
    line.contains("includeTemplate") || line.len() > 2000
}

/// A value in a known key format (or a private key), whatever its context.
pub fn is_key_format(value: &str) -> bool {
    is_private_key(value) || scan_text(value).iter().any(|h| h.strong)
}

/// A variable's value as shown: hidden when it looks like a secret.
pub fn shown_value(value: &str) -> String {
    if is_key_format(value) || !scan_text(&format!("token = {value}")).is_empty() {
        "«possible secret»".into()
    } else {
        value.to_string()
    }
}

/// A PEM private key block (OpenSSH, RSA, EC, PKCS#8, PGP).
pub fn is_private_key(text: &str) -> bool {
    private_key_begin().is_match(text)
}

/// Whether a file with secrets is stored whole as an encrypted file rather
/// than with references in place: a private key, JSON, or YAML whose secrets
/// sit in nested values (`~/.docker/config.json`, a kubeconfig,
/// `~/.config/gh/hosts.yml`). Line-oriented formats keep references.
pub fn store_whole(rel: &str, text: &str, hits: &[Hit]) -> bool {
    if is_private_key(text) {
        return true;
    }
    if hits.is_empty() {
        return false;
    }
    let name = rel.rsplit('/').next().unwrap_or(rel).to_ascii_lowercase();
    let json = name.ends_with(".json") || text.trim_start().starts_with('{');
    let yaml = name.ends_with(".yml") || name.ends_with(".yaml");
    let lines: Vec<&str> = text.lines().collect();
    let nested = hits.iter().any(|h| {
        lines.get(h.line).is_some_and(|l| {
            let before = &l[..h.start.min(l.len())];
            (l.starts_with([' ', '\t']) || l.starts_with("- "))
                && before
                    .trim_end_matches(['"', '\'', ' ', '\t'])
                    .ends_with(':')
        })
    });
    json || yaml || nested
}

/// Candidate secrets in `text`: every one on every line (non-overlapping).
pub fn scan_text(text: &str) -> Vec<Hit> {
    if text.len() > 1 << 20 || text.contains('\0') {
        return Vec::new();
    }
    let mut hits = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if skip_line(line) {
            continue;
        }
        let mut found: Vec<Hit> = Vec::new();
        let mut add = |start: usize, end: usize, hint: &str, strong: bool| {
            if !found.iter().any(|h| start < h.end && h.start < end) {
                found.push(Hit {
                    line: i,
                    start,
                    end,
                    hint: hint.into(),
                    strong,
                    generic: false,
                });
            }
        };
        for (re, hint) in patterns() {
            for m in re.find_iter(line) {
                add(m.start(), m.end(), hint, true);
            }
        }
        for c in url_password().captures_iter(line) {
            let v = c.get(1).expect("group");
            if !v.as_str().starts_with('$') && !is_placeholder(v.as_str()) {
                add(v.start(), v.end(), "URL_PASSWORD", true);
            }
        }
        if let Some(c) = netrc_password().captures(line) {
            let v = c.get(1).expect("group");
            if !v.as_str().starts_with('$') && !is_placeholder(v.as_str()) {
                add(v.start(), v.end(), "NETRC_PASSWORD", false);
            }
        }
        for c in assignment().captures_iter(line) {
            let (key, v) = (c.get(1).expect("group"), c.get(3).expect("group"));
            let quoted = !c.get(2).expect("group").as_str().is_empty();
            // npm's and Docker's base64 `user:password` keys hold nothing else.
            let auth = matches!(
                key.as_str().to_ascii_lowercase().as_str(),
                "auth" | "_auth" | "_password"
            ) && !v.as_str().contains('$')
                && !is_placeholder(v.as_str())
                && !is_path(v.as_str())
                && !is_plain_word(v.as_str());
            if auth || looks_like_secret(v.as_str(), quoted) {
                add(v.start(), v.end(), &hint_from_key(key.as_str()), false);
            }
        }
        if !found.is_empty() {
            found.sort_by_key(|h| h.start);
            hits.extend(found);
            continue;
        }
        if let Some(m) = token()
            .find_iter(line)
            .find(|m| mixed(m.as_str()) && entropy(m.as_str()) >= 4.3 && !m.as_str().contains('/'))
        {
            hits.push(Hit {
                line: i,
                start: m.start(),
                end: m.end(),
                hint: "SECRET".into(),
                strong: false,
                generic: true,
            });
        }
    }
    hits
}

fn value_at(text: &str, h: &Hit) -> Option<String> {
    text.lines()
        .nth(h.line)
        .and_then(|l| l.get(h.start..h.end))
        .map(str::to_string)
}

fn free_name(taken: &BTreeSet<String>, hint: &str) -> String {
    let base: String = hint.chars().take(56).collect();
    if !taken.iter().any(|t| t.eq_ignore_ascii_case(&base)) {
        return base;
    }
    (2..)
        .map(|n| format!("{base}_{n}"))
        .find(|c| !taken.iter().any(|t| t.eq_ignore_ascii_case(c)))
        .expect("unbounded")
}

fn taken_names(store: &Store) -> BTreeSet<String> {
    let repo = store.repo();
    let mut t: BTreeSet<String> = crate::secrets::read_meta(&repo).into_keys().collect();
    t.extend(
        crate::values::read_all(&repo)
            .unwrap_or_default()
            .into_keys(),
    );
    t
}

fn tilde(rel: &str) -> String {
    format!("~/{rel}")
}

/// Pending proposals for the secrets found in `text` (the HOME content of
/// `rel`). Needs a vault; without one nothing is proposed.
pub fn moves(store: &Store, ctx: &Ctx, rel: &str, text: &str, requester: &str) -> Vec<Item> {
    if !crate::vault::exists(store) {
        return Vec::new();
    }
    let Some(entry) = ctx.tracked.files.get(rel) else {
        return Vec::new();
    };
    if entry.symlink {
        return Vec::new();
    }
    let mut taken = taken_names(store);
    let mut seen_values = BTreeSet::new();
    let mut items = Vec::new();
    let flagged: Vec<Hit> = scan_text(text).into_iter().filter(|h| !h.generic).collect();
    if store_whole(rel, text, &flagged)
        && let Ok(hp) = track::resolve_home_path(store, &format!("~/{rel}"), &store.dirs.home)
        && let Ok(item) = crate::encfile::plan(store, ctx, &hp, requester)
    {
        items.push(item);
        return items;
    }
    // Only values that sit in the stored file as plain text (not behind a
    // reference) and are not already a secret of the vault.
    let stored = fs::read_to_string(store.repo().join(&entry.source)).unwrap_or_default();
    let known = known_values(store);
    for h in scan_text(text) {
        let Some(value) = value_at(text, &h) else {
            continue;
        };
        if !stored.contains(&value) || known.contains(&value) {
            continue;
        }
        if !seen_values.insert(value) {
            continue;
        }
        let name = free_name(&taken, &h.hint);
        if let Ok(item) = plan_move(store, ctx, rel, &h, &name, requester) {
            taken.insert(name);
            items.push(item);
        }
    }
    items
}

pub fn plan_move(
    store: &Store,
    ctx: &Ctx,
    rel: &str,
    h: &Hit,
    name: &str,
    requester: &str,
) -> Result<Item> {
    crate::values::check_name(name)?;
    let entry = ctx
        .tracked
        .files
        .get(rel)
        .ok_or_else(|| refuse(format!("{} is not a tracked file", tilde(rel))))?;
    let action = Request::SecretMove(kinds::SecretMove {
        key: format!("{rel}@{}:{}-{}", h.line + 1, h.start, h.end),
        path: rel.into(),
        name: name.into(),
        line: h.line,
        start: h.start,
        end: h.end,
    });
    let change = |a: &str, src: &str| FileChange {
        action: a.into(),
        target: rel.into(),
        source: src.into(),
        kind: "file".into(),
    };
    let preview = Preview {
        files: vec![
            change("change", &entry.source),
            change("add", &crate::secrets::file_of(name)),
            change("add", &crate::values::file_of(name)),
        ],
        notes: vec![
            format!(
                "line {} of {} holds a value that looks like a secret (hidden); it becomes secret {name} in the vault and the file keeps a reference",
                h.line + 1,
                tilde(rel)
            ),
            "the value is encrypted to the vault recipient (no unlock needed); HOME is not changed"
                .into(),
        ],
        ..Preview::default()
    };
    new_item_old(
        store,
        requester,
        action,
        format!(
            "Move a secret of {} (line {}) to the vault as {name}",
            tilde(rel),
            h.line + 1
        ),
        preview,
        ctx,
    )
}

pub fn guard(store: &Store, ctx: &Ctx, action: &Request) -> BTreeMap<String, String> {
    let repo = store.repo();
    let mut g = BTreeMap::new();
    match action {
        Request::SecretMove(kinds::SecretMove { path, name, .. }) => {
            g.insert(
                format!("value:{name}"),
                track::repo_fingerprint(&repo, &crate::values::file_of(name)),
            );
            if let Some(e) = ctx.tracked.files.get(path) {
                g.insert(
                    format!("tracked:{path}"),
                    track::repo_fingerprint(&repo, &e.source),
                );
            }
        }
        Request::Encrypt(kinds::Encrypt { path, .. }) => {
            if let Some(e) = ctx.tracked.files.get(path) {
                g.insert(
                    format!("tracked:{path}"),
                    track::repo_fingerprint(&repo, &e.source),
                );
            }
        }
        _ => {}
    }
    g
}

/// Make the repository change of a `SecretMove`; returns the files that change.
pub fn exec(store: &Store, action: &Request) -> Result<BTreeSet<String>> {
    let Request::SecretMove(kinds::SecretMove {
        path,
        name,
        line,
        start,
        end,
        ..
    }) = action
    else {
        unreachable!("not a secret move");
    };
    let text = fs::read_to_string(store.dirs.home.join(path))
        .with_context(|| format!("reading ~/{path}"))?;
    let hit = Hit {
        line: *line,
        start: *start,
        end: *end,
        hint: String::new(),
        strong: false,
        generic: false,
    };
    let value = value_at(&text, &hit)
        .filter(|_| {
            scan_text(&text)
                .iter()
                .any(|h| (h.line, h.start, h.end) == (*line, *start, *end))
        })
        .ok_or_else(|| {
            refuse(format!(
                "~/{path} changed since the proposal; the secret is no longer where it was"
            ))
        })?;
    let repo = store.repo();
    let mut files = BTreeSet::new();
    for (rel, bytes) in crate::secrets::prepare(store, name, None, &value, None)? {
        let p = repo.join(&rel);
        if let Some(d) = p.parent() {
            fs::create_dir_all(d)?;
        }
        fs::write(&p, bytes)?;
        files.insert(rel);
    }
    files.extend(crate::values::wire_in_repo(
        store,
        path,
        name,
        Some(&value),
    )?);
    Ok(files)
}

/// Remove unreachable git objects: the plaintext blob a track or stage added
/// before the value moved to the vault.
pub fn prune(store: &Store) -> Result<()> {
    let repo = store.repo();
    let git = |args: &[&str]| -> Result<()> {
        let mut cmd = store.git_command(&repo);
        cmd.args(args);
        crate::exec::run_ok(cmd, None)?;
        Ok(())
    };
    git(&["reflog", "expire", "--expire=now", "--all"])?;
    git(&["prune", "--expire=now"])
}

/// Refuse a commit that would record a key-like value, a private key or the
/// value of an existing secret (`DOTWARDEN_ALLOW_SECRETS=1`, humans only, accepts false positives); never prints the value.
pub fn commit_guard(store: &Store) -> Result<()> {
    // A human can accept false positives for one commit; an agent cannot.
    if crate::changes::agent(store).is_none()
        && store
            .env()
            .contains_key(std::ffi::OsStr::new("DOTWARDEN_ALLOW_SECRETS"))
    {
        return Ok(());
    }
    let repo = store.repo();
    let names = crate::exec::run_ok(
        {
            let mut c = store.git_command(&repo);
            c.args(["diff", "--cached", "--name-only", "--diff-filter=AM", "-z"]);
            c
        },
        None,
    )?
    .stdout;
    let known: Vec<String> = known_values(store);
    let mut bad = Vec::new();
    for rel in names.split('\0').filter(|n| !n.is_empty()) {
        if rel.starts_with(crate::vault::ROOT) || rel.starts_with(crate::values::DIR) {
            continue;
        }
        let Ok(o) = crate::exec::run_ok(
            {
                let mut c = store.git_command(&repo);
                c.args(["show", &format!(":{rel}")]);
                c
            },
            None,
        ) else {
            continue;
        };
        let t = &o.stdout;
        if is_private_key(t)
            || scan_text(t).iter().any(|h| !h.generic)
            || known.iter().any(|v| t.contains(v.as_str()))
        {
            bad.push(rel.to_string());
        }
    }
    if bad.is_empty() {
        return Ok(());
    }
    Err(refuse(format!(
        "staged files appear to contain secrets ({}); move them to the vault (see `dw pending`) or encrypt the file (`dw encrypt`)",
        bad.join(", ")
    )))
}

/// Values of existing secrets this machine receives (empty while locked).
fn known_values(store: &Store) -> Vec<String> {
    let Ok(r) = crate::values::Resolver::load(store) else {
        return Vec::new();
    };
    r.secrets
        .keys()
        .filter_map(|n| r.value(n).ok())
        .filter(|v| v.chars().count() >= 3)
        .collect()
}

/// `text` with every known secret value and every precise-looking secret
/// replaced by a marker. Used on anything displayed that came from files.
pub fn redact(text: &str, known: &[(String, String)]) -> String {
    let mut t = text.to_string();
    let mut by_len: Vec<_> = known.iter().filter(|(_, v)| !v.is_empty()).collect();
    by_len.sort_by_key(|(_, v)| std::cmp::Reverse(v.len()));
    for (n, v) in by_len {
        t = t.replace(v.as_str(), &crate::secrets::marker(n));
    }
    let mut out = Vec::new();
    let mut in_key = false;
    let mut hits: BTreeMap<usize, Vec<Hit>> = BTreeMap::new();
    for h in scan_text(&t).into_iter().filter(|h| !h.generic) {
        hits.entry(h.line).or_default().push(h);
    }
    for (i, line) in t.lines().enumerate() {
        if private_key_begin().is_match(line) {
            in_key = true;
        }
        if in_key {
            if line.contains("-----END ") {
                in_key = false;
            }
            out.push("«private key hidden»".to_string());
            continue;
        }
        let mut l = line.to_string();
        for h in hits.get(&i).into_iter().flatten().rev() {
            if l.get(h.start..h.end).is_some() {
                l.replace_range(h.start..h.end, "«possible secret»");
            }
        }
        out.push(l);
    }
    let mut s = out.join("\n");
    if t.ends_with('\n') {
        s.push('\n');
    }
    s
}

/// The secrets whose values this machine can read now, as (name, value).
pub fn known_pairs(store: &Store) -> Vec<(String, String)> {
    let Ok(r) = crate::values::Resolver::load(store) else {
        return Vec::new();
    };
    r.secrets
        .keys()
        .filter_map(|n| Some((n.clone(), r.value(n).ok()?)))
        .filter(|(_, v)| !v.is_empty())
        .collect()
}

// ---- never write detected secrets into the repository -----------------

static ALLOW_PLAINTEXT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `--allow-plaintext` (humans only): track and stage files as they are.
pub fn set_allow_plaintext(v: bool) {
    ALLOW_PLAINTEXT.store(v, std::sync::atomic::Ordering::SeqCst);
}

/// A HOME file whose content holds secrets: `values` are (value, existing
/// secret name if the vault already has it, name hint).
#[derive(Debug, Clone)]
pub struct Found {
    pub rel: String,
    pub private_key: bool,
    /// Stored whole as an encrypted file (see [`store_whole`]), not with
    /// references in place.
    pub whole: bool,
    pub values: Vec<(String, Option<String>, String)>,
    /// Where the secrets are: (1-based line, hint). Never the value.
    pub spots: Vec<(usize, String)>,
}

impl Found {
    /// "line 3, API_KEY; line 9, TOKEN" (or "a private key").
    pub fn where_text(&self) -> String {
        let mut parts: Vec<String> = self
            .spots
            .iter()
            .map(|(l, h)| format!("line {l}, {h}"))
            .collect();
        if self.private_key && parts.is_empty() {
            parts.push("a private key".into());
        }
        parts.join("; ")
    }
}

/// The files among `rels` that hold secrets. Without a vault (and without
/// `--allow-plaintext`) this refuses, so nothing is written anywhere; with one
/// the caller stores them sanitized. Only file names are ever reported.
pub fn inspect(store: &Store, rels: &[String]) -> Result<Vec<Found>> {
    let out = found_in(store, rels);
    if !out.is_empty() && !crate::vault::exists(store) {
        return Err(refuse(no_vault_message(&out, "track")));
    }
    Ok(out)
}

/// The refusal without a vault; `again` is the command to run again ("track").
pub fn no_vault_message(out: &[Found], again: &str) -> String {
    let files: Vec<String> = out
        .iter()
        .map(|f| format!("{} ({})", tilde(&f.rel), f.where_text()))
        .collect();
    format!(
        "possible secret in {} — run `dw vault init`, then {again} again: the secret \
         moves to the vault",
        files.join("; ")
    )
}

/// Like [`inspect`] without the vault check.
pub fn found_in(store: &Store, rels: &[String]) -> Vec<Found> {
    if ALLOW_PLAINTEXT.load(std::sync::atomic::Ordering::SeqCst) {
        return Vec::new();
    }
    let known = known_pairs(store);
    let mut out = Vec::new();
    for rel in rels {
        let p = store.dirs.home.join(rel);
        if fs::symlink_metadata(&p).is_ok_and(|m| !m.is_file()) {
            continue;
        }
        let Ok(text) = fs::read_to_string(&p) else {
            continue;
        };
        let mut values: Vec<(String, Option<String>, String)> = Vec::new();
        let mut spots: Vec<(usize, String)> = Vec::new();
        for (n, v) in &known {
            if v.chars().count() >= 3 && text.contains(v.as_str()) {
                values.push((v.clone(), Some(n.clone()), n.clone()));
                if let Some(l) = text.lines().position(|l| l.contains(v.as_str())) {
                    spots.push((l + 1, n.clone()));
                }
            }
        }
        let flagged: Vec<Hit> = scan_text(&text)
            .into_iter()
            .filter(|h| !h.generic)
            .collect();
        for h in &flagged {
            if let Some(v) = value_at(&text, h) {
                if !values.iter().any(|(x, _, _)| *x == v) {
                    values.push((v, None, h.hint.clone()));
                }
                if !spots.contains(&(h.line + 1, h.hint.clone())) {
                    spots.push((h.line + 1, h.hint.clone()));
                }
            }
        }
        spots.sort();
        let private_key = is_private_key(&text);
        if private_key && let Some(l) = text.lines().position(|l| private_key_begin().is_match(l)) {
            spots.insert(0, (l + 1, "PRIVATE KEY".into()));
        }
        if private_key || !values.is_empty() {
            out.push(Found {
                rel: rel.clone(),
                private_key,
                whole: store_whole(rel, &text, &flagged),
                values,
                spots,
            });
        }
    }
    out
}

/// What to store for a file with secrets: its new source content and the vault
/// files that go with it. The plaintext appears in none of them.
pub struct Sanitized {
    pub bytes: Vec<u8>,
    pub extra: Vec<(String, Vec<u8>)>,
    /// Names of the secrets created or referenced.
    pub names: Vec<String>,
}

pub fn sanitize(store: &Store, f: &Found, taken: &mut BTreeSet<String>) -> Result<Sanitized> {
    let text = fs::read_to_string(store.dirs.home.join(&f.rel))?;
    if f.whole {
        let raw: [u8; 8] = rand::random();
        let id: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        return Ok(Sanitized {
            bytes: crate::render::file_stub(&id).into_bytes(),
            extra: vec![(
                crate::encfile::age_file(&id),
                crate::vault::encrypt(store, text.as_bytes())?,
            )],
            names: Vec::new(),
        });
    }
    sanitize_segs(store, f, vec![crate::values::Seg::Lit(text)], taken)
}

/// `segs` (a file's new stored content) with every value of `f` in its literal
/// text replaced by a reference, and the vault files of the new secrets.
fn sanitize_segs(
    store: &Store,
    f: &Found,
    mut segs: Vec<crate::values::Seg>,
    taken: &mut BTreeSet<String>,
) -> Result<Sanitized> {
    let (mut extra, mut names) = (Vec::new(), Vec::new());
    // Longest first, so a value inside another one cannot split it.
    let mut values: Vec<_> = f.values.iter().collect();
    values.sort_by_key(|(v, _, _)| std::cmp::Reverse(v.len()));
    for (value, existing, hint) in values {
        let name = match existing {
            Some(n) => n.clone(),
            None => {
                let n = free_name(taken, hint);
                taken.insert(n.clone());
                extra.extend(crate::secrets::prepare(store, &n, None, value, None)?);
                n
            }
        };
        segs = crate::values::wire_segs(&segs, &name, value).0;
        names.push(name);
    }
    Ok(Sanitized {
        bytes: crate::values::to_template(&segs).into_bytes(),
        extra,
        names,
    })
}

/// The secrets of HOME's `rel` that staging would write as plain text into
/// `stored`, the file's new stored content (a template with references, or raw
/// variant text). Values already behind a reference do not count.
pub fn literal_secrets(store: &Store, rel: &str, stored: &str) -> Option<Found> {
    use crate::values::Seg;
    let mut f = found_in(store, &[rel.to_string()]).pop()?;
    let segs = if stored.contains(crate::values::MARKER) {
        crate::values::parse(stored)?
    } else {
        vec![Seg::Lit(stored.to_string())]
    };
    let lit = |v: &str| {
        segs.iter()
            .any(|s| matches!(s, Seg::Lit(l) if l.contains(v)))
    };
    let before = f.values.len();
    f.values.retain(|(v, _, _)| lit(v));
    if f.values.is_empty() && !(f.private_key && lit("PRIVATE KEY")) {
        return None;
    }
    if f.values.len() < before {
        let hints: BTreeSet<String> = f.values.iter().map(|(_, _, h)| h.clone()).collect();
        f.spots
            .retain(|(_, h)| hints.contains(h) || h == "PRIVATE KEY");
    }
    Some(f)
}

/// [`sanitize`] for a file whose new stored content `stored` may already hold
/// references: they are kept and the new secrets join them.
pub fn sanitize_stored(
    store: &Store,
    f: &Found,
    stored: &str,
    taken: &mut BTreeSet<String>,
) -> Result<Sanitized> {
    if f.whole || !stored.contains(crate::values::MARKER) {
        return sanitize(store, f, taken);
    }
    let segs = crate::values::parse(stored)
        .ok_or_else(|| refuse("a template dotwarden did not write".into()))?;
    sanitize_segs(store, f, segs, taken)
}

/// HOME's `rel` (`bytes`) about to be copied into the repository as it is (a
/// new variant file): refused when it holds a secret and there is no vault or
/// it would have to be an encrypted file; else returned with the secrets
/// replaced by references, plus the vault files to write.
pub fn sanitize_copy(store: &Store, rel: &str, bytes: Vec<u8>) -> Result<Sanitized> {
    let unchanged = |bytes| Sanitized {
        bytes,
        extra: Vec::new(),
        names: Vec::new(),
    };
    let Ok(text) = String::from_utf8(bytes.clone()) else {
        return Ok(unchanged(bytes));
    };
    let Some(f) = literal_secrets(store, rel, &text) else {
        return Ok(unchanged(bytes));
    };
    if !crate::vault::exists(store) {
        return Err(refuse(no_vault_message(&[f], "add the variant")));
    }
    if f.whole {
        return Err(refuse(format!(
            "possible secret in {} ({}): it can only be stored as an encrypted file, which a variant cannot be",
            tilde(rel),
            f.where_text()
        )));
    }
    sanitize(store, &f, &mut taken_names(store))
}

pub fn taken(store: &Store) -> BTreeSet<String> {
    taken_names(store)
}

pub fn write_extra(store: &Store, extra: &[(String, Vec<u8>)]) -> Result<()> {
    let repo = store.repo();
    for (rel, bytes) in extra {
        let p = repo.join(rel);
        if let Some(d) = p.parent() {
            fs::create_dir_all(d)?;
        }
        fs::write(&p, bytes)?;
    }
    Ok(())
}

/// Add a new HOME file to the source state with `bytes` as its (template)
/// content: chezmoi adds a sanitized copy in a throwaway destination, so the
/// plaintext never reaches the repository; its last-written record is then set
/// from HOME itself (the template renders to exactly that).
pub fn add_sanitized(store: &Store, rel: &str, bytes: &[u8]) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let raw: [u8; 8] = rand::random();
    let name: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    let tmp = store
        .dirs
        .state_dir()
        .join("run")
        .join(format!("add-{name}"));
    let dest = tmp.join("dest");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dest)?;
    let mut dir = dest.clone();
    let mut src = store.dirs.home.clone();
    let parts: Vec<&str> = rel.split('/').collect();
    for part in &parts[..parts.len() - 1] {
        dir = dir.join(part);
        src = src.join(part);
        let mode = fs::metadata(&src).map_or(0o755, |m| m.permissions().mode() & 0o777);
        fs::DirBuilder::new()
            .recursive(true)
            .mode(mode)
            .create(&dir)?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(mode))?;
    }
    let result = (|| -> Result<()> {
        let file = dest.join(rel);
        fs::write(&file, bytes)?;
        let mode = fs::metadata(store.dirs.home.join(rel))?
            .permissions()
            .mode()
            & 0o777;
        fs::set_permissions(&file, fs::Permissions::from_mode(mode))?;
        let _g = store.chezmoi_guard()?;
        let mut cmd = store.chezmoi_command_with(
            &store.dirs.chezmoi_config(),
            &tmp.join("state.db"),
            &tmp.join("cache"),
        );
        cmd.arg("--destination").arg(&dest);
        cmd.args(["add", "--template"]).arg(&file);
        crate::exec::run_ok(cmd, None)?;
        Ok(())
    })();
    let _ = fs::remove_dir_all(&tmp);
    result?;
    set_last_written(store, rel)
}

/// Record HOME's current content as what chezmoi last wrote for `rel`.
pub fn set_last_written(store: &Store, rel: &str) -> Result<()> {
    use sha2::{Digest, Sha256};
    use std::os::unix::fs::PermissionsExt;
    let p = store.dirs.home.join(rel);
    let data = fs::read(&p)?;
    let sha: String = Sha256::digest(&data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let mode = fs::metadata(&p)?.permissions().mode() & 0o777;
    let key = p.to_string_lossy().into_owned();
    let value = serde_json::json!({"type": "file", "mode": mode, "contentsSHA256": sha});
    store.chezmoi_locked(&[
        "state".to_string(),
        "set".into(),
        "--bucket=entryState".into(),
        format!("--key={key}"),
        format!("--value={value}"),
    ])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hits(line: &str) -> usize {
        scan_text(line).len()
    }

    #[test]
    fn real_looking_secrets_still_flag() {
        for line in [
            r#"token = "Zx9Qw3Er7Ty1Ui5Op2As8Df4Gh6Jk0Lz""#,
            r#"password: "correct-horse-battery-staple-9""#,
            "api_key=a8Fk3Lm9Qz2Xv7Bn",
            "SECRET_KEY=9f8e7d6c5b4a39281706f5e4d3c2b1a0",
            "key = AKIAABCDEFGHIJKLMNOP",
            "auth: ghp_abcdefghijklmnopqrstuvwxyz0123456789",
        ] {
            assert_eq!(hits(line), 1, "must flag: {line}");
        }
        assert!(is_private_key(
            "-----BEGIN OPENSSH PRIVATE KEY-----\nx\n-----END OPENSSH PRIVATE KEY-----"
        ));
    }

    #[test]
    fn code_and_placeholder_values_do_not_flag() {
        for line in [
            "secret: this.env.EMAIL_SECRET,",
            "const token = process.env.API_TOKEN;",
            "apiKey: env.OPENAI_API_KEY,",
            "apiToken: config.apiToken,",
            "token = getToken(request)",
            "password = ${DB_PASSWORD}",
            "API_TOKEN=CLOUDFLARE_API_TOKEN",
            "api_key = \"your-api-key-here\"",
            "token: <your token>",
            "secret = xxxxxxxxxxxxxxxx",
            "password = \"changeme\"",
            "token = \"example-token-value\"",
            "password: hunter-two-words",
            "secret_key = my_secret_name",
            "credentials-file: /home/user/.cloudflared/cert.json",
        ] {
            assert_eq!(hits(line), 0, "must not flag: {line}");
        }
    }

    fn flagged(text: &str) -> Vec<Hit> {
        scan_text(text).into_iter().filter(|h| !h.generic).collect()
    }

    /// (file, content, secrets flagged, stored whole as an encrypted file).
    #[test]
    fn credential_files_in_home_are_flagged_and_stored_safely() {
        let session = "IQoJb3JpZ2luX2VjEJr//////////wEaCXVzLWVhc3QtMSJHMEUCIQDz9Kq3Lm";
        let jwt = "eyJhbGciOiJSUzI1NiJ9.eyJzdWIiOiJtZTEyMyJ9.c2lnbmF0dXJlMTIzNDU2";
        let npm = "npm_Zq8x7Lm2Pq9wRt5vYb3nKd6HfJs1AaGcXy01";
        let pypi = "pypi-AgEIcHlwaS5vcmcCJGE4ZjJkYTlhLWY4ZGYtNGI0NC1hMzQ1LTU5MjU4ZWE1YjZhZQ";
        let cases: Vec<(&str, String, usize, bool)> = vec![
            (
                ".aws/credentials",
                "[default]\naws_access_key_id = AKIAIOSFODNN7EXAMPLE\n\
                 aws_secret_access_key = wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY\n"
                    .into(),
                2,
                false,
            ),
            (
                ".aws/credentials",
                format!("aws_session_token = {session}\n"),
                1,
                false,
            ),
            (
                ".netrc",
                "machine api.example.org login me password Zq8x7Lm2Pq9w\n".into(),
                1,
                false,
            ),
            (
                ".netrc",
                "machine h\n  login me\n  password Mm4Nn5Bb6Vv7\n".into(),
                1,
                false,
            ),
            (
                ".npmrc",
                format!("//registry.npmjs.org/:_authToken={npm}\n"),
                1,
                false,
            ),
            (
                ".npmrc",
                "_auth=dXNlcjpaeDlRdzNFcjdUeTE=\n_password=WnE4eDdMbTJQcTl3\n".into(),
                2,
                false,
            ),
            (
                ".pypirc",
                format!("[pypi]\nusername = __token__\npassword = {pypi}\n"),
                1,
                false,
            ),
            (
                ".docker/config.json",
                "{\n  \"auths\": {\n    \"https://index.docker.io/v1/\": {\n      \"auth\": \"dXNlcjpaeDlRdzNFcjdUeTE=\"\n    }\n  }\n}\n".into(),
                1,
                true,
            ),
            (
                ".config/gh/hosts.yml",
                "github.com:\n    oauth_token: gho_16C7e42F292c6912E7710c838347Ae178B4a\n    user: me\n"
                    .into(),
                1,
                true,
            ),
            (
                ".git-credentials",
                "https://me:Zq8x7Lm2Pq9wRt5v@github.com\nhttps://x:ghp_abcdefghijklmnopqrstuvwxyz0123456789@github.com\n"
                    .into(),
                2,
                false,
            ),
            (
                ".kube/config",
                format!(
                    "users:\n- name: me\n  user:\n    token: {jwt}\n    client-key-data: LS0tLS1CRUdJTiBSU0EgUFJJVkFURSBLRVktLS0tLQo=\n"
                ),
                2,
                true,
            ),
            (
                ".config/hub",
                "github.com:\n- user: me\n  oauth_token: 0123456789abcdef0123456789abcdef01234567\n  protocol: https\n"
                    .into(),
                1,
                true,
            ),
            (
                ".zshrc",
                "export GITHUB_TOKEN=ghp_abcdefghijklmnopqrstuvwxyz0123456789\n\
                 export APP_SECRET=Zq8x7Lm2Pq9w\nexport DB_PASSWORD=Mm4Nn5Bb6Vv7\n\
                 export OPENAI_API_KEY=a8Fk3Lm9Qz2Xv7Bn\nexport STRIPE_KEY=Rt5vYb3nKd6H\n"
                    .into(),
                5,
                false,
            ),
            (
                ".zshrc",
                "export A_TOKEN=Zq8x7Lm2Pq9w B_SECRET=Mm4Nn5Bb6Vv7\n".into(),
                2,
                false,
            ),
            (
                ".ssh/id_rsa",
                "-----BEGIN RSA PRIVATE KEY-----\nMIIEpAIBAAKCAQEA\n-----END RSA PRIVATE KEY-----\n"
                    .into(),
                0,
                true,
            ),
            (
                ".gnupg/key.asc",
                "-----BEGIN PGP PRIVATE KEY BLOCK-----\nlQOYBF\n-----END PGP PRIVATE KEY BLOCK-----\n"
                    .into(),
                0,
                true,
            ),
        ];
        for (file, text, n, whole) in cases {
            let hits = flagged(&text);
            assert_eq!(hits.len(), n, "{file}: {text}");
            assert_eq!(store_whole(file, &text, &hits), whole, "{file}: {text}");
        }
    }

    /// Ordinary shell and config lines stay unflagged: a false positive blocks a
    /// commit until the user accepts it, so these must never count.
    #[test]
    fn ordinary_configuration_is_not_flagged() {
        for line in [
            "export EDITOR=vim",
            "KEYTIMEOUT=1",
            "bindkey '^R' history-incremental-search-backward",
            "export SSH_AUTH_SOCK=/private/tmp/com.apple.launchd.Xy7Qz/Listeners",
            "export GPG_TTY=$(tty)",
            "export AWS_PROFILE=default",
            "aws_region = eu-west-1",
            "region = eu-west-1",
            "# export API_KEY=",
            "export PASSWORD_STORE_DIR=~/.password-store",
            "export HISTFILE=~/.zsh_history",
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIGq3Lm9Qz2Xv7Bn8Fk3Lm9Qz2Xv7Bn8Fk3Lm9Qz2X me@host",
            "-----BEGIN PUBLIC KEY-----",
            "-----BEGIN CERTIFICATE-----",
            "certificate-authority-data: LS0tLS1CRUdJTiBDRVJUSUZJQ0FURS0tLS0tCg==",
            "  \"auths\": {",
            "auth: required",
            "author = Jane Doe",
            "credential.helper = osxkeychain",
            "git_protocol: https",
            "url = https://github.com/me/dotfiles.git",
            "export TOKEN_CACHE=~/.cache/tokens",
        ] {
            assert!(flagged(line).is_empty(), "must not flag: {line}");
        }
    }
}
