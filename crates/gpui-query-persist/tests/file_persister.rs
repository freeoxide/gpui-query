use std::collections::HashMap;

use gpui_query::client::{
    PERSIST_VERSION, PersistError, PersistSnapshot, PersistedEntry, Persister,
};
use gpui_query::core::CachePolicy;
use gpui_query_persist::{DEFAULT_MAX_LOAD_BYTES, FilePersister, PersistFormat};

fn sample_snapshot() -> PersistSnapshot {
    let mut entries = HashMap::new();
    entries.insert(
        "users::42".to_string(),
        PersistedEntry {
            value: serde_json::json!({"name": "Alice"}),
            cached_at: 1_700_000_000_000,
            cache_policy: CachePolicy::Ttl { ttl_ms: 60_000 },
            meta: None,
        },
    );
    PersistSnapshot {
        entries,
        version: PERSIST_VERSION,
    }
}

#[test]
fn file_persister_round_trip_json() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("cache.json");
    let p = FilePersister::json(&path);

    let loaded = pollster::block_on(p.load()).expect("load missing");
    assert!(loaded.entries.is_empty());
    assert_eq!(loaded.version, PERSIST_VERSION);

    let snap = sample_snapshot();
    pollster::block_on(p.save(&snap)).expect("save");
    let reloaded = pollster::block_on(p.load()).expect("reload");
    assert_eq!(reloaded.entries.len(), 1);
    assert_eq!(reloaded.version, PERSIST_VERSION);
    let entry = reloaded.entries.get("users::42").expect("entry present");
    assert_eq!(entry.cached_at, 1_700_000_000_000);
    assert_eq!(entry.cache_policy, CachePolicy::Ttl { ttl_ms: 60_000 });
}

#[test]
fn file_persister_round_trip_bincode() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("cache.bin");
    let p = FilePersister::bincode(&path);

    let snap = sample_snapshot();
    pollster::block_on(p.save(&snap)).expect("save");
    let reloaded = pollster::block_on(p.load()).expect("reload");
    assert_eq!(reloaded.entries.len(), 1);
    let entry = reloaded.entries.get("users::42").expect("entry present");
    assert_eq!(entry.value, serde_json::json!({"name": "Alice"}));
}

#[test]
fn file_persister_corrupt_file_yields_empty_snapshot() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("cache.json");
    std::fs::write(&path, b"{ this is not valid json").expect("write garbage");

    let p = FilePersister::json(&path);
    let loaded = pollster::block_on(p.load()).expect("tolerant load");
    assert!(loaded.entries.is_empty(), "corrupt cache -> empty snapshot");
}

#[test]
fn file_persister_version_mismatch_is_typed_error() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("cache.json");
    let wrong = serde_json::json!({
        "entries": {},
        "version": 9999,
    });
    std::fs::write(&path, serde_json::to_vec(&wrong).unwrap()).expect("write wrong-version");

    let p = FilePersister::json(&path);
    let err = pollster::block_on(p.load()).expect_err("version mismatch should error");
    match err {
        PersistError::VersionMismatch { expected, found } => {
            assert_eq!(expected, PERSIST_VERSION);
            assert_eq!(found, 9999);
        }
        other => panic!("expected VersionMismatch, got {other:?}"),
    }
}

#[test]
fn file_persister_concurrent_saves_do_not_corrupt() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("cache.json");
    let p = std::sync::Arc::new(FilePersister::json(&path));

    let mut handles = Vec::new();
    for i in 0..16u64 {
        let p = std::sync::Arc::clone(&p);
        handles.push(std::thread::spawn(move || {
            let mut snap = sample_snapshot();
            snap.entries.insert(
                format!("k{i}"),
                PersistedEntry {
                    value: serde_json::json!(i),
                    cached_at: i,
                    cache_policy: CachePolicy::NoCache,
                    meta: None,
                },
            );
            pollster::block_on(p.save(&snap)).expect("save");
        }));
    }
    for h in handles {
        h.join().expect("thread");
    }

    let final_ = pollster::block_on(p.load()).expect("final load");
    assert!(
        !final_.entries.is_empty(),
        "final snapshot should have at least one entry"
    );
    assert_eq!(final_.version, PERSIST_VERSION);
}

#[test]
fn file_persister_large_snapshot_round_trips() {
    const N: usize = 10_000;

    let mut entries = HashMap::with_capacity(N);
    for i in 0..N {
        let key = format!("users::{i}");
        let value = serde_json::json!({
            "id": i,
            "name": format!("User {i}"),
            "email": format!("user{i}@example.test"),
            "active": i % 2 == 0,
            "tags": [format!("tag-{i}"), "member", "persisted"],
            "profile": {
                "bio": format!("Auto-generated biography for user {i}."),
                "followers": i as u64 * 3,
            },
        });
        entries.insert(
            key,
            PersistedEntry {
                value,
                cached_at: 1_700_000_000_000 + i as u64,
                cache_policy: if i % 2 == 0 {
                    CachePolicy::Ttl { ttl_ms: 60_000 }
                } else {
                    CachePolicy::NoCache
                },
                meta: None,
            },
        );
    }
    let snap = PersistSnapshot {
        entries,
        version: PERSIST_VERSION,
    };

    for fmt in [PersistFormat::Json, PersistFormat::Bincode] {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("cache");
        let p = FilePersister::new(&path, fmt);

        pollster::block_on(p.save(&snap)).expect("save");
        let reloaded = pollster::block_on(p.load()).expect("reload");

        assert_eq!(
            reloaded.entries.len(),
            N,
            "format {fmt:?}: all {N} entries survived the round-trip"
        );
        assert_eq!(reloaded.version, PERSIST_VERSION);

        let sample_key = "users::9000";
        let entry = reloaded
            .entries
            .get(sample_key)
            .unwrap_or_else(|| panic!("format {fmt:?}: sampled entry {sample_key} present"));
        assert_eq!(entry.cached_at, 1_700_000_000_000 + 9000);
        assert_eq!(entry.cache_policy, CachePolicy::Ttl { ttl_ms: 60_000 });
        assert_eq!(
            entry.value,
            serde_json::json!({
                "id": 9000,
                "name": "User 9000",
                "email": "user9000@example.test",
                "active": true,
                "tags": ["tag-9000", "member", "persisted"],
                "profile": {
                    "bio": "Auto-generated biography for user 9000.",
                    "followers": 27000,
                },
            })
        );
    }
}

#[test]
fn file_persister_corrupt_bincode_yields_empty_snapshot() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("cache.bin");
    std::fs::write(
        &path,
        b"\x00\x01\x02 this is definitely not bincode \xff\xfe garbage",
    )
    .expect("write garbage");

    let p = FilePersister::bincode(&path);
    let loaded = pollster::block_on(p.load()).expect("tolerant load");
    assert!(
        loaded.entries.is_empty(),
        "corrupt bincode -> empty snapshot"
    );
    assert_eq!(loaded.version, PERSIST_VERSION);
}

#[test]
fn file_persister_save_creates_missing_parent_dirs() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("nested/deeper/cache.json");
    let p = FilePersister::json(&path);

    pollster::block_on(p.save(&sample_snapshot())).expect("save");
    let reloaded = pollster::block_on(p.load()).expect("load");
    assert_eq!(reloaded.entries.len(), 1);
}

#[test]
fn file_persister_save_leaves_no_temp_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("cache.json");
    let p = FilePersister::json(&path);

    pollster::block_on(p.save(&sample_snapshot())).expect("save");

    let mut names: Vec<_> = std::fs::read_dir(dir.path())
        .expect("read_dir")
        .map(|e| e.expect("dir entry").file_name())
        .collect();
    names.sort();
    assert_eq!(names, vec!["cache.json"], "only the target file remains");
}

#[cfg(unix)]
#[test]
fn file_persister_cache_file_is_owner_only() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("cache.json");
    let p = FilePersister::json(&path);

    pollster::block_on(p.save(&sample_snapshot())).expect("save");

    let mode = std::fs::metadata(&path)
        .expect("metadata")
        .permissions()
        .mode();
    assert_eq!(
        mode & 0o777,
        0o600,
        "query cache holds app-private data and must not be group/other-readable"
    );
}

#[test]
fn file_persister_non_utf8_json_yields_empty_snapshot() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("cache.json");
    std::fs::write(&path, [0xFF, 0xFE, b'{', b'}']).expect("write non-utf8 bytes");

    let p = FilePersister::json(&path);
    let loaded = pollster::block_on(p.load()).expect("tolerant load");
    assert!(
        loaded.entries.is_empty(),
        "non-UTF8 cache -> empty snapshot"
    );
}

#[test]
fn file_persister_deeply_nested_json_yields_empty_snapshot() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("cache.json");
    let mut deep = Vec::with_capacity(20_091);
    deep.extend_from_slice(br#"{"entries":{"k":{"value":"#);
    deep.extend(std::iter::repeat_n(b'[', 10_000));
    deep.extend(std::iter::repeat_n(b']', 10_000));
    deep.extend_from_slice(
        br#","cached_at":0,"cache_policy":"NoCache","meta":null}},"version":1}"#,
    );
    std::fs::write(&path, deep).expect("write deep nesting");

    let p = FilePersister::json(&path);
    let loaded = pollster::block_on(p.load()).expect("tolerant load");
    assert!(
        loaded.entries.is_empty(),
        "10k-deep nesting inside an entry value -> empty snapshot"
    );
}

#[test]
fn file_persister_truncated_bincode_yields_empty_snapshot() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("cache.bin");
    let p = FilePersister::bincode(&path);

    pollster::block_on(p.save(&sample_snapshot())).expect("save");
    let full = std::fs::read(&path).expect("read saved");

    for cut in [full.len() / 2, full.len() - 1] {
        std::fs::write(&path, &full[..cut]).expect("write truncated");
        let loaded = pollster::block_on(p.load()).expect("tolerant load");
        assert!(
            loaded.entries.is_empty(),
            "truncated at {cut} of {} bytes -> empty snapshot",
            full.len()
        );
    }
}

#[test]
fn file_persister_hostile_bincode_length_claims_yield_empty_snapshot() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("cache.bin");

    let count_claim = u64::MAX.to_le_bytes().to_vec();
    let mut string_len_claim = 1u64.to_le_bytes().to_vec();
    string_len_claim.extend_from_slice(&u64::MAX.to_le_bytes());

    for (claim, bytes) in [
        ("map count", count_claim),
        ("string length", string_len_claim),
    ] {
        std::fs::write(&path, bytes).expect("write hostile frame");

        let p = FilePersister::bincode(&path);
        let loaded = pollster::block_on(p.load()).expect("tolerant load");
        assert!(
            loaded.entries.is_empty(),
            "hostile {claim} claim -> empty snapshot without unbounded allocation"
        );
    }
}

#[test]
fn file_persister_bincode_at_exact_load_cap_still_loads() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("cache.bin");
    let p = FilePersister::bincode(&path);

    pollster::block_on(p.save(&sample_snapshot())).expect("save");

    let len = std::fs::metadata(&path).expect("metadata").len();
    let at_cap = FilePersister::bincode(&path).with_max_load_bytes(len);
    let loaded = pollster::block_on(at_cap.load()).expect("load at exact cap");
    assert_eq!(loaded.entries.len(), 1);
    assert_eq!(loaded.version, PERSIST_VERSION);
    let entry = loaded.entries.get("users::42").expect("entry present");
    assert_eq!(entry.value, serde_json::json!({"name": "Alice"}));
    assert_eq!(entry.cached_at, 1_700_000_000_000);
}

#[test]
fn file_persister_bincode_lengths_over_load_cap_yield_empty_snapshot() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("cache.bin");

    let map_count_claim = (1u64 << 40).to_le_bytes().to_vec();
    let mut string_len_claim = 1u64.to_le_bytes().to_vec();
    string_len_claim.extend_from_slice(&(1u64 << 40).to_le_bytes());

    for (claim, bytes) in [
        ("map count", map_count_claim),
        ("string length", string_len_claim),
    ] {
        assert!(bytes.len() < 64, "hostile frame stays under 64 bytes");
        std::fs::write(&path, &bytes).expect("write hostile frame");

        let p = FilePersister::bincode(&path).with_max_load_bytes(1024);
        let loaded = pollster::block_on(p.load()).expect("tolerant load");
        assert!(
            loaded.entries.is_empty(),
            "hostile {claim} claim over cap -> empty snapshot"
        );
        assert_eq!(loaded.version, PERSIST_VERSION);
    }
}

#[test]
fn file_persister_bincode_extreme_load_caps_still_load() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("cache.bin");
    let p = FilePersister::bincode(&path);

    pollster::block_on(p.save(&sample_snapshot())).expect("save");

    let unbounded = FilePersister::bincode(&path).with_max_load_bytes(u64::MAX);
    let loaded = pollster::block_on(unbounded.load()).expect("load with unbounded cap");
    assert_eq!(loaded.entries.len(), 1);
    assert_eq!(loaded.version, PERSIST_VERSION);

    std::fs::write(&path, b"").expect("write empty");
    let zero = FilePersister::bincode(&path).with_max_load_bytes(0);
    let loaded = pollster::block_on(zero.load()).expect("load empty with zero cap");
    assert!(
        loaded.entries.is_empty(),
        "empty file with zero cap -> empty snapshot"
    );
    assert_eq!(loaded.version, PERSIST_VERSION);
}

#[test]
fn file_persister_second_instance_overwrite_stays_parseable() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("cache.json");
    let a = FilePersister::json(&path);
    let b = FilePersister::json(&path);

    pollster::block_on(a.save(&sample_snapshot())).expect("save a");
    pollster::block_on(b.save(&PersistSnapshot::new())).expect("save b");

    let loaded = pollster::block_on(b.load()).expect("load");
    assert!(loaded.entries.is_empty(), "last writer wins whole-file");
    assert_eq!(loaded.version, PERSIST_VERSION);
}

#[cfg(unix)]
#[test]
fn file_persister_new_nested_dirs_are_owner_only() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("a/b/cache.json");
    let p = FilePersister::json(&path);

    pollster::block_on(p.save(&sample_snapshot())).expect("save");

    for sub in ["a", "a/b"] {
        let mode = std::fs::metadata(dir.path().join(sub))
            .expect("metadata")
            .permissions()
            .mode();
        assert_eq!(
            mode & 0o077,
            0,
            "newly created {sub} must grant no group/other access"
        );
        assert_ne!(
            mode & 0o700,
            0,
            "newly created {sub} must grant owner access"
        );
    }
}

#[cfg(unix)]
#[test]
fn file_persister_pre_existing_parent_keeps_mode_new_child_is_owner_only() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().expect("tempdir");
    let shared = dir.path().join("shared");
    std::fs::create_dir(&shared).expect("create shared");
    std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o755))
        .expect("set shared mode");

    let path = shared.join("child/cache.json");
    let p = FilePersister::json(&path);
    pollster::block_on(p.save(&sample_snapshot())).expect("save");

    let shared_mode = std::fs::metadata(&shared)
        .expect("shared metadata")
        .permissions()
        .mode();
    assert_eq!(
        shared_mode & 0o777,
        0o755,
        "pre-existing parent dir must keep its mode"
    );
    let child_mode = std::fs::metadata(shared.join("child"))
        .expect("child metadata")
        .permissions()
        .mode();
    assert_eq!(
        child_mode & 0o077,
        0,
        "newly created child dir must grant no group/other access"
    );
    assert_ne!(
        child_mode & 0o700,
        0,
        "newly created child dir must grant owner access"
    );
}

#[test]
fn file_persister_load_rejects_oversize_json_and_bincode() {
    let dir = tempfile::tempdir().expect("tempdir");

    for format in [PersistFormat::Json, PersistFormat::Bincode] {
        let name = match format {
            PersistFormat::Json => "cache.json",
            PersistFormat::Bincode => "cache.bin",
        };
        let path = dir.path().join(name);
        std::fs::write(&path, vec![b'x'; 9]).expect("write oversize");

        let p = FilePersister::new(&path, format).with_max_load_bytes(8);
        let err = pollster::block_on(p.load()).expect_err("oversize load should error");
        assert!(
            matches!(err, PersistError::Deserialize(_)),
            "format {format:?}: oversize file must return Deserialize, got {err:?}"
        );
    }
}

#[test]
fn file_persister_load_accepts_file_at_exact_cap_and_rejects_one_byte_over() {
    assert_eq!(DEFAULT_MAX_LOAD_BYTES, 64 * 1024 * 1024);

    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("cache.json");
    let p = FilePersister::json(&path);
    pollster::block_on(p.save(&sample_snapshot())).expect("save");

    let len = std::fs::metadata(&path).expect("metadata").len();
    let at_cap = FilePersister::json(&path).with_max_load_bytes(len);
    let loaded = pollster::block_on(at_cap.load()).expect("load at exact cap");
    assert_eq!(loaded.entries.len(), 1);

    let over_cap = FilePersister::json(&path).with_max_load_bytes(len - 1);
    let err = pollster::block_on(over_cap.load()).expect_err("load over cap should error");
    assert!(
        matches!(err, PersistError::Deserialize(_)),
        "file one byte over cap must return Deserialize, got {err:?}"
    );
}

#[test]
fn file_persister_load_with_zero_cap_rejects_non_empty_and_allows_empty() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("cache.json");
    std::fs::write(&path, b"x").expect("write non-empty");

    let p = FilePersister::json(&path).with_max_load_bytes(0);
    let err = pollster::block_on(p.load()).expect_err("non-empty load with zero cap should error");
    assert!(
        matches!(err, PersistError::Deserialize(_)),
        "non-empty file with zero cap must return Deserialize, got {err:?}"
    );

    std::fs::write(&path, b"").expect("write empty");
    let loaded = pollster::block_on(p.load()).expect("empty load with zero cap");
    assert!(
        loaded.entries.is_empty(),
        "empty file with zero cap loads as empty"
    );
    assert_eq!(loaded.version, PERSIST_VERSION);
}

#[test]
fn file_persister_in_cache_dir_rejects_invalid_app_names() {
    for app_name in [
        "",
        ".",
        "..",
        "../escape",
        "a/b",
        "a\\b",
        "/abs",
        "foo\0bar",
        "CON",
        "nul.txt",
        "COM1",
        "app.",
        "app ",
    ] {
        match FilePersister::in_cache_dir(app_name) {
            Err(PersistError::BadPath(_)) => {}
            Err(other) => panic!("expected BadPath for {app_name:?}, got {other:?}"),
            Ok(_) => panic!("expected BadPath for {app_name:?}, got a persister"),
        }
    }
}
