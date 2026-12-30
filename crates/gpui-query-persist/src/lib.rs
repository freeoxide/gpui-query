//! Reference disk persistence adapter for [`gpui_query`]: [`FilePersister`],
//! an atomic, durable [`Persister`] over one JSON or bincode file, plus a
//! re-exported [`NoopPersister`] for tests and disabled modes.

#![deny(missing_docs)]
#![cfg_attr(docsrs, feature(doc_cfg))]

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use gpui_query::client::{
    PERSIST_VERSION, PersistError, PersistSnapshot, PersistedEntry, Persister,
};
use gpui_query::core::CachePolicy;

/// Default maximum cache file size read by [`FilePersister::load`] (64 MiB).
pub const DEFAULT_MAX_LOAD_BYTES: u64 = 64 * 1024 * 1024;

/// On-disk serialization format for [`FilePersister`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PersistFormat {
    /// Human-readable JSON (`serde_json`). Default; easy to inspect/debug.
    Json,
    /// Compact binary (`bincode`). Smaller and faster; not human-readable.
    Bincode,
}

/// Atomic, durable [`Persister`]: each save writes a sibling `O_EXCL` temp file, fsyncs it,
/// renames it over the target and, on Unix, fsyncs the parent directory, so a crash never
/// leaves a truncated file. Owner-only (`0o600` on Unix). A missing or corrupt file loads as
/// an empty snapshot, while an oversize file over the load cap returns
/// [`PersistError::Deserialize`] instead of loading empty; a version mismatch returns
/// [`PersistError::VersionMismatch`]; Windows `ERROR_ACCESS_DENIED`
/// (antivirus, concurrent reader) maps to retryable [`PersistError::Permission`].
pub struct FilePersister {
    path: PathBuf,
    format: PersistFormat,
    write_lock: Mutex<()>,
    max_load_bytes: u64,
}

impl FilePersister {
    /// Construct a persister writing to `path` in the given `format`.
    pub fn new(path: impl Into<PathBuf>, format: PersistFormat) -> Self {
        Self {
            path: path.into(),
            format,
            write_lock: Mutex::new(()),
            max_load_bytes: DEFAULT_MAX_LOAD_BYTES,
        }
    }

    /// Construct a JSON persister at `path`.
    pub fn json(path: impl Into<PathBuf>) -> Self {
        Self::new(path, PersistFormat::Json)
    }

    /// Construct a bincode persister at `path`.
    pub fn bincode(path: impl Into<PathBuf>) -> Self {
        Self::new(path, PersistFormat::Bincode)
    }

    /// Sets the maximum cache file size read during load. `0` allows only
    /// empty files. `u64::MAX` removes the practical bound. A file over the cap
    /// fails the load with [`PersistError::Deserialize`]; corrupt files within
    /// the cap load as an empty snapshot.
    pub fn with_max_load_bytes(mut self, max_bytes: u64) -> Self {
        self.max_load_bytes = max_bytes;
        self
    }

    /// JSON persister at `<cache_dir>/<app_name>/gpui-query-cache.json`.
    ///
    /// Cache dirs are per OS: Linux `$XDG_CACHE_HOME` or `~/.cache`, macOS
    /// `~/Library/Caches`, and Windows `%LOCALAPPDATA%`, a per-machine
    /// disposable cache that does not roam. For roaming data, construct
    /// [`FilePersister::json`] with a path under `dirs::config_dir()` or
    /// `dirs::data_dir()`.
    ///
    /// `app_name` must be a single normal path component, with no trailing
    /// dot or space and no Windows reserved device name (`CON`, `NUL`,
    /// `COM1`). Invalid names and a missing OS cache dir return
    /// [`PersistError::BadPath`].
    pub fn in_cache_dir(app_name: impl AsRef<str>) -> Result<Self, PersistError> {
        let app_name = app_name.as_ref();
        let path = Path::new(app_name);
        let mut components = path.components();
        let is_valid = !app_name.is_empty()
            && !app_name.contains(['/', '\\', '\0'])
            && !app_name.ends_with('.')
            && !app_name.ends_with(' ')
            && !is_reserved_device_name(app_name)
            && !path.is_absolute()
            && matches!(components.next(), Some(std::path::Component::Normal(_)))
            && components.next().is_none();
        if !is_valid {
            return Err(PersistError::BadPath("invalid app name".to_string()));
        }
        let dir = dirs::cache_dir()
            .ok_or_else(|| PersistError::BadPath("no OS cache dir available".to_string()))?;
        Ok(Self::json(dir.join(app_name).join("gpui-query-cache.json")))
    }

    /// The on-disk path this persister writes to.
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn write_atomic(&self, snapshot: &PersistSnapshot) -> Result<(), PersistError> {
        let _guard = self
            .write_lock
            .lock()
            .map_err(|_| PersistError::Permission("write lock poisoned".to_string()))?;

        let parent = effective_parent(&self.path);
        create_parent_dir(parent)?;

        let bytes: Vec<u8> = match self.format {
            PersistFormat::Json => serde_json::to_vec(snapshot)?,
            PersistFormat::Bincode => {
                let adapter = BincodeSnapshot::from_snapshot(snapshot)?;
                bincode::serialize(&adapter).map_err(|e| {
                    use serde::ser::Error as _;
                    PersistError::Serialize(serde_json::Error::custom(e.to_string()))
                })?
            }
        };

        let mut tmp = tempfile::Builder::new()
            .prefix(
                self.path
                    .file_name()
                    .map(Path::new)
                    .unwrap_or_else(|| Path::new("cache")),
            )
            .suffix(".tmp")
            .tempfile_in(parent)?;
        tmp.write_all(&bytes)?;
        tmp.as_file().sync_all()?;
        tmp.persist(&self.path).map_err(|persist_err| {
            let io_err = persist_err.error;
            let denied = io_err.kind() == std::io::ErrorKind::PermissionDenied
                || is_windows_access_denied(io_err.raw_os_error());
            if denied {
                PersistError::Permission(format!(
                    "atomic persist of cache file was denied (retryable): {io_err}"
                ))
            } else {
                PersistError::Io(io_err)
            }
        })?;

        #[cfg(unix)]
        fsync_parent(parent);

        Ok(())
    }

    // Lock-free: the atomic rename means a concurrent save only swaps in a complete file.
    fn read_tolerant(&self) -> Result<PersistSnapshot, PersistError> {
        let file = match File::open(&self.path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(PersistSnapshot::new());
            }
            Err(e) => return Err(e.into()),
        };

        let mut buf = Vec::new();
        file.take(self.max_load_bytes.saturating_add(1))
            .read_to_end(&mut buf)?;
        if buf.len() as u64 > self.max_load_bytes {
            return Err(PersistError::Deserialize(format!(
                "cache file exceeds {} byte limit",
                self.max_load_bytes
            )));
        }

        let (label, parsed): (&str, Result<PersistSnapshot, String>) = match self.format {
            PersistFormat::Json => (
                "JSON",
                serde_json::from_slice(&buf).map_err(|e| e.to_string()),
            ),
            PersistFormat::Bincode => ("bincode", bincode_load(&buf, self.max_load_bytes)),
        };
        let snapshot = match parsed {
            Ok(s) => s,
            Err(detail) => {
                eprintln!(
                    "FilePersister: corrupt {label} cache at {}: {}; treating as empty",
                    gpui_query::sanitize_persist_text(&self.path.display().to_string()),
                    gpui_query::sanitize_persist_text(&detail)
                );
                return Ok(PersistSnapshot::new());
            }
        };

        if snapshot.version != PERSIST_VERSION {
            return Err(PersistError::VersionMismatch {
                expected: PERSIST_VERSION,
                found: snapshot.version,
            });
        }
        Ok(snapshot)
    }
}

impl Persister for FilePersister {
    async fn load(&self) -> Result<PersistSnapshot, PersistError> {
        self.read_tolerant()
    }

    async fn save(&self, snapshot: &PersistSnapshot) -> Result<(), PersistError> {
        self.write_atomic(snapshot)
    }
}

pub use gpui_query::client::NoopPersister;

// bincode cannot drive `serde_json::Value`'s `deserialize_any`; `value` and
// `meta` are carried as JSON strings. Lossless.
#[derive(serde::Serialize, serde::Deserialize)]
struct BincodeSnapshot<K: Eq + std::hash::Hash = String> {
    entries: HashMap<K, BincodeEntry>,
    version: u32,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct BincodeEntry {
    value_json: String,
    cached_at: u64,
    cache_policy: CachePolicy,
    meta_json: Option<String>,
}

impl BincodeSnapshot {
    fn from_snapshot(s: &PersistSnapshot) -> Result<BincodeSnapshot<&str>, PersistError> {
        let mut entries = HashMap::with_capacity(s.entries.len());
        for (k, e) in &s.entries {
            entries.insert(
                k.as_str(),
                BincodeEntry {
                    value_json: serde_json::to_string(&e.value)?,
                    cached_at: e.cached_at,
                    cache_policy: e.cache_policy,
                    meta_json: e.meta.as_ref().map(serde_json::to_string).transpose()?,
                },
            );
        }
        Ok(BincodeSnapshot {
            entries,
            version: s.version,
        })
    }

    fn into_snapshot(self) -> Result<PersistSnapshot, PersistError> {
        let mut entries = HashMap::with_capacity(self.entries.len());
        for (k, e) in self.entries {
            let value: serde_json::Value = serde_json::from_str(&e.value_json)?;
            let meta = e.meta_json.map(|m| serde_json::from_str(&m)).transpose()?;
            entries.insert(
                k,
                PersistedEntry {
                    value,
                    cached_at: e.cached_at,
                    cache_policy: e.cache_policy,
                    meta,
                },
            );
        }
        Ok(PersistSnapshot {
            entries,
            version: self.version,
        })
    }
}

fn bincode_load(buf: &[u8], limit: u64) -> Result<PersistSnapshot, String> {
    use bincode::Options as _;
    let adapter: BincodeSnapshot = bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .allow_trailing_bytes()
        .with_limit(limit)
        .deserialize(buf)
        .map_err(|e| e.to_string())?;
    adapter.into_snapshot().map_err(|e| e.to_string())
}

// std maps `ERROR_ACCESS_DENIED` (5) to `PermissionDenied`; errors built
// via `from_raw_os_error` on older toolchains may not be.
#[cfg(windows)]
const ERROR_ACCESS_DENIED: i32 = 5;
fn is_windows_access_denied(raw: Option<i32>) -> bool {
    #[cfg(windows)]
    {
        raw == Some(ERROR_ACCESS_DENIED)
    }
    #[cfg(not(windows))]
    {
        let _ = raw;
        false
    }
}

// fsync the parent directory so the rename is durable across power loss.
#[cfg(unix)]
fn fsync_parent(parent: &Path) {
    match OpenOptions::new().read(true).open(parent) {
        Ok(dir) => {
            if let Err(e) = dir.sync_all() {
                eprintln!("FilePersister: parent-dir fsync failed: {e}");
            }
        }
        Err(e) => {
            eprintln!("FilePersister: could not open parent dir for fsync: {e}");
        }
    }
}

#[cfg(unix)]
fn create_parent_dir(parent: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    std::fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(parent)
}

#[cfg(not(unix))]
fn create_parent_dir(parent: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(parent)
}

fn is_reserved_device_name(app_name: &str) -> bool {
    let stem = app_name.split('.').next().unwrap_or(app_name);
    let upper = stem.to_ascii_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    let Some(rest) = upper
        .strip_prefix("COM")
        .or_else(|| upper.strip_prefix("LPT"))
    else {
        return false;
    };
    matches!(rest, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")
}

// A bare filename has `parent() == Some("")`, which `open`/`create_dir_all` reject or skip.
fn effective_parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bincode_corrupt_inner_json_is_tolerated() {
        let adapter = BincodeSnapshot {
            entries: HashMap::from([(
                "users::42".to_string(),
                BincodeEntry {
                    value_json: "{ this is not valid json".to_string(),
                    cached_at: 1_700_000_000_000,
                    cache_policy: CachePolicy::NoCache,
                    meta_json: None,
                },
            )]),
            version: PERSIST_VERSION,
        };
        let bytes = bincode::serialize(&adapter).expect("serialize adapter frame");
        assert!(
            bincode_load(&bytes, DEFAULT_MAX_LOAD_BYTES).is_err(),
            "corrupt inner JSON must surface as a load error"
        );

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("cache.bin");
        std::fs::write(&path, &bytes).expect("write framed payload");
        let p = FilePersister::bincode(&path);
        let loaded = pollster::block_on(p.load()).expect("tolerant load");
        assert!(
            loaded.entries.is_empty(),
            "corrupt inner JSON -> empty snapshot"
        );
    }

    #[test]
    fn bincode_corrupt_meta_json_is_tolerated() {
        let adapter = BincodeSnapshot {
            entries: HashMap::from([(
                "users::42".to_string(),
                BincodeEntry {
                    value_json: "null".to_string(),
                    cached_at: 0,
                    cache_policy: CachePolicy::NoCache,
                    meta_json: Some("{ this is not valid json".to_string()),
                },
            )]),
            version: PERSIST_VERSION,
        };
        let bytes = bincode::serialize(&adapter).expect("serialize adapter frame");
        assert!(bincode_load(&bytes, DEFAULT_MAX_LOAD_BYTES).is_err());
    }

    #[test]
    fn bincode_save_bytes_match_owned_adapter_frame() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("cache.bin");
        let snapshot = PersistSnapshot {
            entries: HashMap::from([(
                "users::42".to_string(),
                PersistedEntry {
                    value: serde_json::json!({"name": "Alice"}),
                    cached_at: 1_700_000_000_000,
                    cache_policy: CachePolicy::Ttl { ttl_ms: 60_000 },
                    meta: Some(serde_json::json!("etag")),
                },
            )]),
            version: PERSIST_VERSION,
        };
        let owned = BincodeSnapshot {
            entries: HashMap::from([(
                "users::42".to_string(),
                BincodeEntry {
                    value_json: r#"{"name":"Alice"}"#.to_string(),
                    cached_at: 1_700_000_000_000,
                    cache_policy: CachePolicy::Ttl { ttl_ms: 60_000 },
                    meta_json: Some(r#""etag""#.to_string()),
                },
            )]),
            version: PERSIST_VERSION,
        };

        pollster::block_on(FilePersister::bincode(&path).save(&snapshot)).expect("save");

        assert_eq!(
            std::fs::read(&path).expect("read saved file"),
            bincode::serialize(&owned).expect("serialize owned frame")
        );
    }

    #[test]
    fn effective_parent_of_bare_filename_is_dot() {
        assert_eq!(effective_parent(Path::new("cache.json")), Path::new("."));
        assert_eq!(
            effective_parent(Path::new("a/b/cache.json")),
            Path::new("a/b")
        );
    }
}

#[cfg(doctest)]
mod readme_doctests {
    #[doc = include_str!("../README.md")]
    struct Readme;
}
