//! Vault file fingerprints (spec §6a, T28): with the vault locked, a vault file
//! needs it only when it changed. For each vault file this machine keeps a keyed
//! hash of its HOME content and one of its repository content, taken when the
//! vault was unlocked and HOME held exactly what the repository renders. While
//! locked, a file whose two hashes still match is unchanged.
//!
//! Both live in the state directory, never in the repository. The hashes are
//! HMAC-SHA256 with a random key made once per machine (`0600`, beside them), so
//! the state reveals nothing about the content. Anything uncertain (no key, no
//! or unreadable record, a missing file) counts as changed.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::changes::Target;
use crate::source::Tracked;
use crate::store::Store;
use crate::variants::Variants;

const KEY_FILE: &str = "vault-fingerprint.key";
const FILE: &str = "vault-fingerprints.json";
const CHECK: &[u8] = b"dotwarden vault fingerprint key";

#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
struct Prints {
    /// Keyed hash of [`CHECK`]: records made with another key are dropped.
    check: String,
    files: BTreeMap<String, Print>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct Print {
    home: String,
    repo: String,
}

type Key = [u8; 32];

fn key_path(store: &Store) -> PathBuf {
    store.dirs.state_dir().join(KEY_FILE)
}

fn file_path(store: &Store) -> PathBuf {
    store.dirs.state_dir().join(FILE)
}

/// The machine's key; `None` when it is missing, malformed or readable by others.
fn read_key(store: &Store) -> Option<Key> {
    let path = key_path(store);
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 {
        return None;
    }
    let text = fs::read_to_string(&path).ok()?;
    let text = text.trim();
    if text.len() != 64 {
        return None;
    }
    let mut key = [0u8; 32];
    for (i, b) in key.iter_mut().enumerate() {
        *b = u8::from_str_radix(text.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(key)
}

fn key_or_new(store: &Store) -> Option<Key> {
    if let Some(k) = read_key(store) {
        return Some(k);
    }
    let key: Key = rand::random();
    write_private(&key_path(store), hex(&key).as_bytes()).ok()?;
    Some(key)
}

/// Write `data` through an owner-only temporary file renamed over `path`.
fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let tmp = parent.join(format!(".{name}.tmp.{}", std::process::id()));
    let _ = fs::remove_file(&tmp);
    let result = (|| {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// HMAC-SHA256 (RFC 2104) of `data`.
fn mac(key: &Key, data: &[u8]) -> String {
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for (i, k) in key.iter().enumerate() {
        ipad[i] ^= k;
        opad[i] ^= k;
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner.finalize());
    hex(&outer.finalize())
}

/// Appends length-prefixed fields, so that no two inputs encode alike.
#[derive(Default)]
struct Material(Sha256);

impl Material {
    fn field(&mut self, bytes: &[u8]) {
        self.0.update((bytes.len() as u64).to_le_bytes());
        self.0.update(bytes);
    }
    fn digest(self) -> Vec<u8> {
        self.0.finalize().to_vec()
    }
}

fn load(store: &Store, key: &Key) -> Prints {
    fs::read(file_path(store))
        .ok()
        .and_then(|b| serde_json::from_slice::<Prints>(&b).ok())
        .filter(|p| p.check == mac(key, CHECK))
        .unwrap_or_default()
}

/// The HOME side: type, mode and content as read now; `None` when it is
/// neither a file nor a symlink.
fn home_material(path: &Path) -> Option<(Vec<u8>, Vec<u8>)> {
    let meta = fs::symlink_metadata(path).ok()?;
    let mut m = Material::default();
    let content = if meta.file_type().is_symlink() {
        m.field(b"symlink");
        fs::read_link(path)
            .ok()?
            .into_os_string()
            .into_encoded_bytes()
    } else if meta.is_file() {
        m.field(b"file");
        m.field(&(meta.permissions().mode() & 0o7777).to_le_bytes());
        fs::read(path).ok()?
    } else {
        return None;
    };
    m.field(&content);
    Some((m.digest(), content))
}

/// What a vault file renders from, besides its own source: this machine's
/// chezmoi configuration and the repository's chezmoi data (of the machine
/// registry, this machine's entry), templates and vault. `None` when something
/// cannot be read.
fn shared_material(store: &Store) -> Option<Vec<u8>> {
    let repo = store.repo();
    let root = crate::source::source_root(&repo);
    let mut m = Material::default();
    m.field(&fs::read(store.dirs.chezmoi_config()).ok()?);
    m.field(root.as_bytes());
    let mut files = Vec::new();
    let top = fs::read_dir(repo.join(&root)).ok()?;
    for e in top {
        let name = e.ok()?.file_name().to_string_lossy().into_owned();
        if name.starts_with(".chezmoi") {
            walk(&repo, &format!("{root}/{name}"), &mut files)?;
        }
    }
    walk(&repo, crate::vault::ROOT, &mut files)?;
    // Encrypted files and secrets count for the files that use them only.
    let own = [
        format!("{}/", crate::vault::rel("files")),
        format!("{}/", crate::vault::rel("secrets")),
    ];
    files.retain(|f| !own.iter().any(|d| f.starts_with(d.as_str())));
    // Only this machine's registry entry is rendered (the `targets` template).
    if let Ok(Some(name)) = store.local_machine_name() {
        let own = format!("{}/{name}.toml", crate::repo::MACHINES_DIR);
        let dir = format!("{}/", crate::repo::MACHINES_DIR);
        files.retain(|f| !f.starts_with(&dir) || *f == own);
    }
    files.sort();
    for f in files {
        m.field(f.as_bytes());
        m.field(&fs::read(repo.join(&f)).ok()?);
    }
    Some(m.digest())
}

/// Files at or under `rel` (relative to `repo`); a missing path adds nothing.
fn walk(repo: &Path, rel: &str, out: &mut Vec<String>) -> Option<()> {
    let meta = match fs::symlink_metadata(repo.join(rel)) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(()),
        Err(_) => return None,
    };
    if meta.is_dir() {
        for e in fs::read_dir(repo.join(rel)).ok()? {
            let name = e.ok()?.file_name().to_string_lossy().into_owned();
            walk(repo, &format!("{rel}/{name}"), out)?;
        }
    } else {
        out.push(rel.to_string());
    }
    Some(())
}

/// The repository side of one vault file: the shared material, its source and
/// variant files, and the encrypted file and secrets they use.
fn repo_material(
    repo: &Path,
    shared: &[u8],
    tracked: &Tracked,
    vars: &Variants,
    names: Option<&BTreeSet<String>>,
    path: &str,
) -> Option<Vec<u8>> {
    let mut m = Material::default();
    m.field(shared);
    let mut add = |rel: &str| -> Option<Vec<u8>> {
        let bytes = fs::read(repo.join(rel)).ok()?;
        m.field(rel.as_bytes());
        m.field(&bytes);
        Some(bytes)
    };
    let mut sources = vec![tracked.files.get(path)?.source.clone()];
    sources.extend(
        vars.get(path)
            .iter()
            .map(|v| crate::variants::repo_path(&v.file)),
    );
    for source in &sources {
        let text = add(source)?;
        if let Some(id) = crate::render::file_id(&String::from_utf8_lossy(&text)) {
            add(&crate::encfile::age_file(id))?;
        }
    }
    // Variables and placeholder secrets have no file: their absence is recorded.
    for name in names.into_iter().flatten() {
        let rel = crate::secrets::file_of(name);
        match fs::read(repo.join(&rel)) {
            Ok(bytes) => {
                m.field(rel.as_bytes());
                m.field(&bytes);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => m.field(b"absent"),
            Err(_) => return None,
        }
    }
    Some(m.digest())
}

fn repo_sides(
    store: &Store,
    tracked: &Tracked,
    files: &BTreeSet<String>,
) -> BTreeMap<String, Vec<u8>> {
    let repo = store.repo();
    let (Some(shared), Ok(vars)) = (shared_material(store), Variants::read(&repo)) else {
        return BTreeMap::new();
    };
    let refs = crate::values::references(&repo, tracked, &vars);
    files
        .iter()
        .filter_map(|p| {
            let m = repo_material(&repo, &shared, tracked, &vars, refs.get(p), p)?;
            Some((p.clone(), m))
        })
        .collect()
}

/// Of `files` (vault files, the vault locked), those that changed since their
/// fingerprints were taken, or have none.
pub fn changed(store: &Store, files: &BTreeSet<String>) -> BTreeSet<String> {
    let Some(key) = read_key(store) else {
        return files.clone();
    };
    let prints = load(store, &key);
    let repo = store.repo();
    let sides = match crate::source::load(&repo) {
        Ok(tracked) => repo_sides(store, &tracked, files),
        Err(_) => BTreeMap::new(),
    };
    files
        .iter()
        .filter(|p| {
            let Some(print) = prints.files.get(*p) else {
                return true;
            };
            let home = home_material(&store.dirs.home.join(p));
            let same_home = home.is_some_and(|(d, _)| mac(&key, &d) == print.home);
            let same_repo = sides.get(*p).is_some_and(|d| mac(&key, d) == print.repo);
            !(same_home && same_repo)
        })
        .cloned()
        .collect()
}

/// The repository side of every vault file, read before rendering, so that a
/// repository change while chezmoi renders is not recorded as in sync.
pub(crate) struct Before {
    files: BTreeSet<String>,
    sides: BTreeMap<String, Vec<u8>>,
}

/// Start recording: `None` unless a vault exists and is unlocked.
pub(crate) fn before(store: &Store, tracked: &Tracked) -> Option<Before> {
    if !crate::vault::exists(store) || !crate::vault::is_unlocked(store) {
        return None;
    }
    let files = crate::values::vault_files(&store.repo(), tracked).ok()?;
    if files.is_empty() {
        return None;
    }
    let sides = repo_sides(store, tracked, &files);
    Some(Before { files, sides })
}

/// Render and record now, for a command whose last scan came before it wrote
/// the repository or HOME (stage, applied pending items).
pub(crate) fn refresh(store: &Store) {
    let Ok(tracked) = crate::source::load(&store.repo()) else {
        return;
    };
    let Some(before) = before(store, &tracked) else {
        return;
    };
    if let Ok(targets) = crate::changes::targets(store) {
        record(store, before, &tracked, &targets);
    }
}

/// Record the fingerprints of vault files whose HOME file holds exactly what
/// `targets` (rendered with the vault unlocked, after [`before`]) says.
/// Failures leave the old records: they can only make a file count as changed.
pub(crate) fn record(
    store: &Store,
    before: Before,
    tracked: &Tracked,
    targets: &BTreeMap<String, Target>,
) {
    let Some(key) = key_or_new(store) else {
        return;
    };
    let old = load(store, &key);
    let after = repo_sides(store, tracked, &before.files);
    let mut new = Prints {
        check: mac(&key, CHECK),
        files: old
            .files
            .iter()
            .filter(|(p, _)| before.files.contains(*p))
            .map(|(p, v)| (p.clone(), v.clone()))
            .collect(),
    };
    for path in &before.files {
        let (Some(t), Some(repo)) = (targets.get(path), after.get(path)) else {
            continue;
        };
        if before.sides.get(path) != Some(repo) {
            continue;
        }
        let abs = store.dirs.home.join(path);
        let Some((home, content)) = home_material(&abs) else {
            continue;
        };
        let is_link = fs::symlink_metadata(&abs).is_ok_and(|m| m.file_type().is_symlink());
        if is_link != t.link
            || content != t.text.as_bytes()
            || (!t.link && !crate::changes::same_storable_mode(&abs, t))
        {
            continue;
        }
        new.files.insert(
            path.clone(),
            Print {
                home: mac(&key, &home),
                repo: mac(&key, repo),
            },
        );
    }
    if new != old
        && let Ok(json) = serde_json::to_vec_pretty(&new)
    {
        let _ = write_private(&file_path(store), &json);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_is_hmac_sha256() {
        // RFC 4231 test case 2: HMAC pads the key "Jefe" with zeros, as here.
        let mut key = [0u8; 32];
        key[..4].copy_from_slice(b"Jefe");
        assert_eq!(
            mac(&key, b"what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }
}
