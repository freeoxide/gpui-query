---
title: Persistence
lede: "Save and restore cached query data across app restarts with the async Persister trait, persist_with, and hydrate."
group: Guides
order: 10
---

Persistence lets your app start with data already in the cache instead of an empty loading state. Enable the `persist` feature and gpui-query drives a snapshot of your `Success` entries through an async backend you implement (the filesystem, a database, or a KV store). It saves on a debounce and restores on cold start.

> [!NOTE]
> Persistence is gated behind the `persist` feature. Add it alongside `hook`:
>
> ```toml
> gpui-query = { version = "0.3.1", features = ["hook", "persist"] }
> ```

## How it fits together

The cache stores type-erased buckets, so persistence has to move typed data (`Vec<User>`, `Config`, …) through an opaque shape. gpui-query splits that into these pieces:

| Piece | Role |
| ----- | ---- |
| `Persister` | Async trait **you implement**: `load() -> Result<PersistSnapshot, PersistError>` and `save(&PersistSnapshot) -> Result<(), PersistError>`. |
| `PersistSnapshot` / `PersistedEntry` | The on-wire shape: a map of key → `{ value (JSON), cached_at, cache_policy, meta }`. |
| `QueryClient::persist_with` | A debounced driver that reacts to cache mutations, collecting one snapshot per debounce window (bursts coalesce into a single save of the latest state) and handing it to the persister. Returns a `PersistHandle` drop-guard. |
| `load_persisted` (free fn) | Load and version-check a snapshot. No client or `App` borrow, so the load can run on the background executor. |
| `hydrate_with_snapshot` (free fn) | Apply a loaded snapshot synchronously, in a short lease. |
| `hydrate` (free fn) | Cold-start restore: load then apply. It holds `&mut` across the load await, so prefer the split pair inside a running app. |
| `SerializerRegistry` / `DeserializerRegistry` | Typed `T -> JSON` and `JSON -> T` conversions; serializers keyed by `T`, deserializers are unkeyed steps that `hydrate` tries in registration order. Required for the value-carrying round-trip. |
| `PersistOptions` / `PersistFilter` | Tuning: which keys (`Exact` / `Prefix` / `All`), max age, debounce. |
| `PersistError` / `PERSIST_VERSION` | Typed errors; the snapshot format version loaders check. |

## Register the typed (de)serializers

Only resources whose data type `T` has a registered serializer are emitted, and only types with a registered deserializer come back on `hydrate`. Register both. Serializers are keyed by the concrete `T` alone: registering the same `T` under two error types overwrites the first, and the surviving closure applies to every `(T, E)` bucket. Deserializers are not keyed at all; each registration appends a step, and `hydrate` tries them on each on-disk entry in registration order and stops at the first that decodes it. The `E` in `register_deserializer` only picks the bucket that gets primed on success:

```rust
use gpui_query::client::QueryClient;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct User { id: u64, name: String }
#[derive(Clone, Debug)] struct MyError;

let mut client = QueryClient::new();

// T -> JSON (used when collecting a snapshot).
client.register_serializer::<Vec<User>, MyError>(
    |users| serde_json::to_value(users).unwrap(),
);

// JSON -> T (used by hydrate to re-prime the cache).
client.register_deserializer::<Vec<User>, MyError>(
    |v| serde_json::from_value(v.clone()).ok(),
);
```

> [!WARNING] Caution
> `hydrate` gives each on-disk entry to the first registered deserializer that accepts it. There is no type tag on `PersistedEntry`, so routing is by trial. A deserializer must return `None` for any shape that is not its own, or a foreign entry can be mis-primed. Keep them strict and cheap.

## Implement a Persister

`Persister` is async and `Send + Sync + 'static`; the save future runs on GPUI's background executor, so blocking I/O is fine there. Be tolerant on load. A missing or corrupt store should yield an empty snapshot, not an error:

```rust
use gpui_query::client::{Persister, PersistSnapshot, PersistError};

struct DbPersister;

impl Persister for DbPersister {
    async fn load(&self) -> Result<PersistSnapshot, PersistError> {
        Ok(PersistSnapshot::new())
    }

    async fn save(&self, snapshot: &PersistSnapshot) -> Result<(), PersistError> {
        Ok(())
    }
}
```

For tests or a disabled mode, `NoopPersister` persists nothing and loads an empty snapshot.

## Save with persist_with

`QueryClient::persist_with(persister, opts, cx)` observes cache mutations and, after a short debounce, collects a fresh snapshot and calls `persister.save`. Bursts coalesce into one save per window. It returns a `PersistHandle`. Hold it for as long as you want saves to continue; dropping it stops new changes from being saved. A save that is already waiting may still finish, and one that fails keeps retrying.

```rust
use std::time::Duration;

use gpui::{App, BorrowAppContext, Global};
use gpui_query::client::{PersistFilter, PersistHandle, PersistOptions, QueryClient};

struct Persistence {
    _handle: PersistHandle,
}

impl Global for Persistence {}

fn start_saving(cx: &mut App) {
    let opts = PersistOptions {
        filter: PersistFilter::Prefix("users".into()),
        max_age: Duration::from_secs(60 * 60),
        debounce: Duration::from_millis(250),
    };
    let _handle = cx.update_global::<QueryClient, _>(|client, cx| {
        client.persist_with(DbPersister, opts, cx)
    });
    cx.set_global(Persistence { _handle });
}
```

The global keeps the handle for the life of the app. `PersistOptions::default()` saves every key, with a 24 hour max age and a 500 ms debounce.

For a one-shot snapshot without the driver, call `client.collect_persist_snapshot(&filter, max_age, cx)` and persist it yourself.

## Restore on cold start

Restore in two steps so no `&mut` is held across the load await. `load_persisted` loads and version-checks the snapshot with no client or `App` borrow, so it can run on the background executor while the app keeps working. `hydrate_with_snapshot` then applies that snapshot synchronously through the registered deserializers in a short `update_global` lease. Hydrating skips a query that is loading or already holds data, and it does not schedule a save. Hydrate before arming `persist_with`: its first save replaces the stored snapshot with what is in the cache at that point.

```rust
use std::sync::Arc;
use std::time::Duration;

use gpui_query::client::{hydrate_with_snapshot, load_persisted, PersistFilter, QueryClient};

fn example(cx: &mut gpui::App) {
    let persister = Arc::new(DbPersister);
    cx.spawn(async move |cx| {
        let bg = cx.background_executor().clone();
        let p2 = persister.clone();
        let snapshot = bg.spawn(async move { load_persisted(&*p2).await }).await;
        let snapshot = match snapshot {
            Ok(snapshot) => snapshot,
            Err(e) => {
                eprintln!("hydrate failed: {e}");
                return;
            }
        };
        let result = cx.update_global::<QueryClient, _>(|client, cx| {
            hydrate_with_snapshot(
                client,
                &snapshot,
                &PersistFilter::All,
                Duration::from_secs(86_400),
                cx,
            )
        });
        if let Err(e) = result {
            eprintln!("hydrate failed: {e}");
        }
    })
    .detach();
}
```

The combined `hydrate` function still exists and delegates over the pair. It is fine before the client becomes a global, but inside a running app prefer the split: `hydrate` holds `&mut QueryClient` and `&mut App` across the load await, so other `update_global` leases wait until the load finishes.

Entries older than `max_age`, excluded by `filter`, or without a matching deserializer are skipped. A snapshot whose `version` does not match `PERSIST_VERSION` returns `PersistError::VersionMismatch`.

## Clear saved data

`reset_queries` clears the cache in memory, but the saved copy can stay: right after a restore, the driver has saved nothing yet and sees no change to write. On logout, also save an empty snapshot:

```rust
use gpui_query::client::{PersistError, PersistSnapshot, Persister};

async fn clear_saved<P: Persister>(persister: &P) -> Result<(), PersistError> {
    persister.save(&PersistSnapshot::new()).await
}
```

## Reference adapter: FilePersister

The companion crate [`gpui-query-persist`](https://crates.io/crates/gpui-query-persist) ships a disk adapter, so you usually do not implement `Persister` yourself:

```sh
cargo add gpui-query-persist
```

```rust
use gpui_query_persist::FilePersister;
use gpui_query::client::{PersistHandle, PersistOptions, QueryClient};

fn save_to_disk(client: &QueryClient, cx: &mut gpui::App) -> PersistHandle {
    // JSON (human-readable) or Bincode (compact); in_cache_dir roots at the OS cache dir.
    let persister = FilePersister::json("path/to/cache.json");
    client.persist_with(persister, PersistOptions::default(), cx)
}
```

Each save is atomic and durable: it writes a sibling temp file, `fsync`s it (issuing `F_FULLFSYNC` on macOS), renames it over the target, and `fsync`s the parent directory on POSIX, so a crash mid-write never leaves a corrupt cache. Loading is tolerant: a missing file yields an empty snapshot, a corrupt file is logged and treated as empty, and a version mismatch surfaces as a typed `PersistError::VersionMismatch`.

Loads are capped at 64 MiB by default. Override the cap with `FilePersister::json(path).with_max_load_bytes(n)`; a file over the cap fails the load with a typed error instead of being read unbounded. Newly created parent directories get mode `0o700` on Unix (pre-existing directories keep their mode), and the cache file itself stays owner-only. `FilePersister::in_cache_dir(app_name)` validates `app_name` as a single path component (not empty, no separators, no `..`, not absolute) and returns `PersistError::BadPath` otherwise.

## Opaque metadata (ETags, etc.)

If you fetch over HTTP, you can attach opaque metadata to a fetched value with `Fetched::with_meta`. It lands in `PersistedEntry::meta`, where you can read it from a loaded snapshot. See [Persisting ETags](/docs/guides/http-caching/#persisting-etags).

## When to persist

- **Continuously, debounced**: for long-running apps that may be killed without a clean shutdown. The default 500ms debounce keeps write volume bounded.
- **On quit**: `persist_with` does not flush when the app quits, so a change made inside the last debounce window can be lost. Save `collect_persist_snapshot` yourself if that matters.
- **Scoped**: use `PersistFilter::Prefix` to persist only a subtree (e.g. user data, not ephemeral feed pages).

## Next steps

- [HTTP cache headers](/docs/guides/http-caching/): derive a `CachePolicy` from `Cache-Control` and persist `ETag`s.
- [Caching](/docs/guides/caching/): how `CachePolicy` travels with each persisted entry.
- [Query keys](/docs/guides/query-keys/): keys are what make a restored entry addressable.
