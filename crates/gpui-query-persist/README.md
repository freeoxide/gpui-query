# gpui-query-persist

Reference disk-backed [`Persister`](https://docs.rs/gpui-query/latest/gpui_query/client/trait.Persister.html) for [gpui-query](https://crates.io/crates/gpui-query), modeled after [TanStack Query Persisters](https://tanstack.com/query/latest/docs/framework/react/plugins/persistQueryClient).

gpui-query's `persist` feature gives you the `Persister` trait and the `persist_with` driver, but leaves storage to you. This crate ships `FilePersister`, an atomic, durable, file-system adapter you can drop in: JSON or bincode, tolerant of missing or corrupt files, and safe to run on GPUI's background executor with no `tokio` required.

## Install

```sh
cargo add gpui-query-persist
```

```toml
[dependencies]
gpui-query-persist = "0.1.0"
```

The crate pulls in [gpui-query](https://crates.io/crates/gpui-query) with the `persist`, `client`, and `hook` features already enabled, plus `dirs`, `tempfile`, `bincode`, `serde`, and `serde_json`. Version 0.1.0 resolves to a gpui-query on gpui 0.2.2, where an app starts with `Application::new().run(...)`. Later versions use gpui 0.3 and `gpui_platform`, as the examples here do.

## What it does

- Atomic write: each save serializes the snapshot to a sibling `NamedTempFile` (via [tempfile](https://docs.rs/tempfile)), fsyncs it (`F_FULLFSYNC` on macOS, plain `fsync` elsewhere), then renames it over the target. On POSIX the parent directory is fsynced after the replace so the rename survives power loss. On Unix, newly created parent directories get mode `0o700`; pre-existing directories keep their mode.
- Tolerant load: a missing file yields an empty snapshot. A corrupt payload falls back to an empty snapshot (logged, no panic). A version mismatch returns `PersistError::VersionMismatch`, so callers can distinguish "corrupt" from "wrong format". Loads are capped at 64 MiB by default (`DEFAULT_MAX_LOAD_BYTES`); `FilePersister::with_max_load_bytes` changes the cap (`0` allows only empty files, `u64::MAX` removes the practical bound), while oversize files (over `max_load_bytes`) return `Err(PersistError::Deserialize)` loudly instead of loading empty.
- Split hydration: load with `load_persisted` (borrows no client or app, so it can run on the background executor), then apply the snapshot synchronously with `hydrate_with_snapshot`.
- Locking: saves on one persister are serialized through a `std::sync::Mutex`; loads skip the lock entirely. The rename is atomic, so a load concurrent with a save always sees a complete file, old or new. The persister performs synchronous `std::fs` I/O, which is what GPUI's background executor is designed for.

## Quick start

Register a serializer for each data type you want on disk, then hand a `FilePersister` to `QueryClient::persist_with` when your app starts. Saves stop when the returned `PersistHandle` drops, so keep it in a global.

```rust,no_run
use gpui::{BorrowAppContext, Global};
use gpui_platform::application;
use gpui_query::client::{PersistHandle, PersistOptions, QueryClient};
use gpui_query::core::QueryError;
use gpui_query_persist::FilePersister;

struct Persistence {
    _handle: PersistHandle,
}

impl Global for Persistence {}

application().run(|cx| {
    let mut client = QueryClient::new();
    client.register_serializer::<Vec<String>, QueryError>(|names| serde_json::json!(names));
    cx.set_global(client);

    let persister = FilePersister::json("cache/gpui-query.json");

    let _handle = cx.update_global::<QueryClient, _>(|client, cx| {
        client.persist_with(persister, PersistOptions::default(), cx)
    });
    cx.set_global(Persistence { _handle });
});
```

To load the data back, also register a deserializer and hydrate before `persist_with`. See [Restore on cold start](https://gpui-query.freeoxide.com/docs/guides/persistence/#restore-on-cold-start).

### Constructors

```rust,no_run
use gpui_query::client::PersistError;
use gpui_query_persist::{FilePersister, PersistFormat};

fn example() -> Result<(), PersistError> {
    FilePersister::new("path/to/cache.bin", PersistFormat::Bincode);

    FilePersister::json("path/to/cache.json");
    FilePersister::bincode("path/to/cache.bin");

    // Rooted at the OS cache dir: <cache_dir>/<app_name>/gpui-query-cache.json
    FilePersister::in_cache_dir("my-app")?;

    FilePersister::json("path/to/cache.json").path(); // -> &Path

    Ok(())
}
```

`PersistFormat` is `Json` (human-readable, the default for `in_cache_dir`) or `Bincode` (compact, not human-readable). `NoopPersister` is re-exported for tests or disabled modes. `in_cache_dir` accepts only a single normal path component as `app_name`, with no trailing dot or space and no Windows reserved device name (`CON`, `NUL`, `COM1` to `COM9`, `LPT1` to `LPT9`), and returns `PersistError::BadPath` otherwise.

## Links

- Website: <https://gpui-query.freeoxide.com>
- Docs: <https://gpui-query.freeoxide.com/docs/>
- Source: <https://github.com/freeoxide/gpui-query>
- gpui-query: <https://crates.io/crates/gpui-query>
- TanStack Query Persisters: <https://tanstack.com/query/latest/docs/framework/react/plugins/persistQueryClient>

## Author

**hmziqrs**

- Website: <https://hmziq.rs>
- GitHub: <https://github.com/hmziqrs>
- X: <https://x.com/hmziqrs>

## License

MIT. See the [LICENSE](../../LICENSE) file for details.
