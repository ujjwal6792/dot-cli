//! Stat-keyed memos, git's index idea: a file whose `lstat` is unchanged still
//! has the content hash computed before, and a set of inputs whose stats are
//! unchanged still produces what it produced before. Looking a stat up is a
//! hash-map probe; reading, hashing and running chezmoi are what it saves.
//!
//! "Racy" stats are never trusted (git's racy-git rule): a file changed within
//! [`RACY_SECS`] of being looked at could change again without its size or
//! times moving, so its result is not remembered.

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

const RACY_SECS: i64 = 2;

/// What `lstat` says about a file, as far as a change of content shows in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Stat {
    dev: u64,
    ino: u64,
    mode: u32,
    size: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
}

impl Stat {
    pub fn of(m: &fs::Metadata) -> Self {
        Self {
            dev: m.dev(),
            ino: m.ino(),
            mode: m.mode(),
            size: m.size(),
            mtime: (m.mtime(), m.mtime_nsec()),
            ctime: (m.ctime(), m.ctime_nsec()),
        }
    }

    /// Changed so recently that the same stat could still hide a new content.
    pub fn racy(&self) -> bool {
        now() - self.mtime.0.max(self.ctime.0) < RACY_SECS
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn shas() -> &'static Mutex<HashMap<PathBuf, (Stat, String)>> {
    static SHAS: OnceLock<Mutex<HashMap<PathBuf, (Stat, String)>>> = OnceLock::new();
    SHAS.get_or_init(Default::default)
}

/// SHA-256 (hex) of a file's content, or of a symlink's target, as chezmoi
/// computes it; read again only when the file's `lstat` changed.
pub fn content_sha(path: &Path, meta: &fs::Metadata) -> std::io::Result<String> {
    let stat = Stat::of(meta);
    if let Some((s, sha)) = shas().lock().expect("sha cache").get(path)
        && *s == stat
    {
        return Ok(sha.clone());
    }
    let sha = if meta.file_type().is_symlink() {
        let target = fs::read_link(path)?;
        crate::changes::sha256(target.as_os_str().as_encoded_bytes())
    } else {
        crate::changes::sha256(&fs::read(path)?)
    };
    if !stat.racy() {
        shas()
            .lock()
            .expect("sha cache")
            .insert(path.to_path_buf(), (stat, sha.clone()));
    }
    Ok(sha)
}

/// A fingerprint of inputs: paths (by `lstat`), whole trees and plain values.
/// [`Inputs::key`] is `None` when an input is racy, so nothing is remembered.
pub struct Inputs {
    hasher: DefaultHasher,
    racy: bool,
}

impl Default for Inputs {
    fn default() -> Self {
        Self::new()
    }
}

impl Inputs {
    pub fn new() -> Self {
        Self {
            hasher: DefaultHasher::new(),
            racy: false,
        }
    }

    pub fn value(&mut self, v: impl Hash) -> &mut Self {
        v.hash(&mut self.hasher);
        self
    }

    /// One path: its stat, or that it is missing.
    pub fn path(&mut self, p: &Path) -> &mut Self {
        p.hash(&mut self.hasher);
        match fs::symlink_metadata(p) {
            Ok(m) => {
                let s = Stat::of(&m);
                self.racy |= s.racy();
                s.hash(&mut self.hasher);
            }
            Err(_) => 0u8.hash(&mut self.hasher),
        }
        self
    }

    /// Every entry below `dir` (sorted, so the order is stable), leaving out
    /// the directories named in `skip`. Returns the file names seen, for
    /// callers that must know what the tree holds.
    pub fn tree(&mut self, dir: &Path, skip: &[&str]) -> Vec<String> {
        let mut names = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            self.path(&d);
            let Ok(rd) = fs::read_dir(&d) else { continue };
            let mut entries: Vec<_> = rd.flatten().collect();
            entries.sort_by_key(|e| e.file_name());
            for e in entries {
                let name = e.file_name().to_string_lossy().into_owned();
                let p = e.path();
                match e.file_type() {
                    Ok(t) if t.is_dir() => {
                        if !skip.contains(&name.as_str()) {
                            stack.push(p);
                        }
                    }
                    _ => {
                        self.path(&p);
                        names.push(name);
                    }
                }
            }
        }
        names
    }

    pub fn key(&self) -> Option<u64> {
        (!self.racy).then(|| self.hasher.finish())
    }
}

/// One remembered value per `slot` (a repository, say), valid while its key
/// is unchanged.
pub struct Memo<T> {
    slots: Mutex<HashMap<PathBuf, (u64, T)>>,
}

impl<T: Clone> Default for Memo<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Clone> Memo<T> {
    pub fn new() -> Self {
        Self {
            slots: Mutex::new(HashMap::new()),
        }
    }

    /// The value remembered for `slot` under `key`, else `make`'s, remembered
    /// when `key` is not racy.
    pub fn get_or<E>(
        &self,
        slot: &Path,
        key: Option<u64>,
        make: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        if let Some(k) = key
            && let Some((had, v)) = self.slots.lock().expect("memo").get(slot)
            && *had == k
        {
            return Ok(v.clone());
        }
        let v = make()?;
        if let Some(k) = key {
            self.slots
                .lock()
                .expect("memo")
                .insert(slot.to_path_buf(), (k, v.clone()));
        }
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait_out_racy() {
        std::thread::sleep(std::time::Duration::from_secs(RACY_SECS as u64 + 1));
    }

    #[test]
    fn a_rewrite_of_the_same_size_misses_both_memos() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir_all(d.path().join("a/b")).unwrap();
        let f = d.path().join("a/b/f");
        fs::write(&f, "1111").unwrap();
        let key = || {
            let mut i = Inputs::new();
            i.tree(d.path(), &[]);
            i.key()
        };
        let sha = || content_sha(&f, &fs::symlink_metadata(&f).unwrap()).unwrap();
        assert_eq!(key(), None, "just written: racy, nothing is remembered");
        wait_out_racy();
        let before = key().expect("settled");
        assert_eq!(sha(), crate::changes::sha256(b"1111"));

        fs::write(&f, "2222").unwrap();
        assert_eq!(
            sha(),
            crate::changes::sha256(b"2222"),
            "not the cached hash"
        );
        assert_eq!(key(), None);
        wait_out_racy();
        assert_ne!(key(), Some(before));
    }
}
