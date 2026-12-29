---
title: Error handling
lede: "Handle query errors in gpui-query: the error status lifecycle, retries with backoff, cooperative cancellation, and rendering failures in GPUI views."
group: Guides
order: 8
---

Queries fail. Networks drop, servers return 500, users go offline. gpui-query tracks errors as part of the resource state so your UI can respond to them without extra bookkeeping.

## QueryError and QueryErrorKind

Every query and mutation uses [`QueryError`](/docs/api/queries/) as the default error type. It wraps two fields: a [`QueryErrorKind`](/docs/api/queries/) and a message string.

```rust
use gpui_query::{QueryError, QueryErrorKind};

let err = QueryError::response("not found");
assert_eq!(err.kind(), QueryErrorKind::Response);
assert_eq!(err.message(), "not found");
```

The four variants of `QueryErrorKind` are:

- `Response` for server-side errors (HTTP 4xx/5xx, application-level rejections)
- `Transport` for network failures, timeouts, DNS errors
- `Cancelled` for errors you build with `QueryError::cancelled`, such as a fetcher that stops on its signal. The library never creates one
- `Unknown` for anything that does not fit the above

Each variant has a constructor helper so you do not spell out the kind explicitly:

```rust
// These all produce the correct QueryErrorKind
QueryError::response("permission denied");
QueryError::transport("connection refused");
QueryError::cancelled("request invalidated");
QueryError::unknown("something went wrong");
```

`QueryError` implements `std::fmt::Display` and `std::error::Error`. The display format is `"{kind}: {message}"`, so it prints cleanly in logs and works with the `?` operator:

```rust
async fn fetch_users() -> Result<Vec<User>, QueryError> {
    let resp = http::get("/users").await
        .map_err(|e| QueryError::transport(e.to_string()))?;

    if !resp.is_success() {
        return Err(QueryError::response(resp.status_text()));
    }

    Ok(resp.json().await?)
}
```

Because it implements `std::error::Error`, you can also return it through `anyhow`:

```rust
async fn do_work() -> anyhow::Result<()> {
    let users = fetch_users().await?; // QueryError -> anyhow::Error, no wrapper needed
    Ok(())
}
```

Internally the message uses `Arc<str>`, so cloning a `QueryError` is a pointer bump. This matters in high-retry scenarios where the same error ends up stored in multiple locations.

## Error sanitization

Error messages often contain data you do not want in logs: database credentials, file paths, auth tokens. `QueryError::sanitized()` returns a new `QueryError` with known sensitive patterns redacted:

```rust
let err = QueryError::transport(
    "connection to postgres://admin:s3cret@db.host/mydb failed"
);
let clean = err.sanitized();

assert_eq!(
    clean.message(),
    "connection to [REDACTED_CONNECTION] failed"
);
```

It handles these patterns:

- Connection strings: `postgres://...`, `postgresql://...`, `mysql://...`, `mysql2://...`, `mongodb://...`, `mongodb+srv://...`, `redis://...`, `rediss://...`, `amqp://...`, `mssql://...`
- Bearer tokens and token assignments: `Bearer ...`, `token=...`
- File paths: `/home/...`, `/users/...`, `/etc/...`, `/var/...`, plus the same segments with Windows backslashes (`\home\...`, `\users\...`, `\etc\...`, `\var\...`)
- Email addresses
- Long hex sequences (16+ hex chars, likely API keys or secrets)

Messages longer than 512 bytes get truncated at the nearest preceding char boundary, with `...[truncated]` appended. The kind is preserved, only the message changes.

```rust
let err = QueryError::unknown(&*"x".repeat(600));
let clean = err.sanitized();

assert!(clean.message().ends_with("...[truncated]"));
assert_eq!(clean.kind(), QueryErrorKind::Unknown);
```

The sanitization runs a scan without depending on the `regex` crate. The connection and path needles match ASCII case-insensitively, so `/Users/...` redacts too.

## Reading errors from QueryResource

When a query fails, the error is stored on the [`QueryResource`](/docs/api/queries/). Read it inside `read_with`:

```rust
entity.read_with(cx, |resource, _| {
    if let Some(err) = resource.error() {
        // err is &QueryError
        println!("Error: {}", err);

        // Sanitized version for logs or analytics
        println!("Safe: {}", err.sanitized());
    }
});
```

The `error()` method returns `Option<&E>`. It is `Some` whenever the resource is in a failure state. You can also check the kind to branch your UI:

```rust
entity.read_with(cx, |resource, _| {
    if let Some(err) = resource.error() {
        match err.kind() {
            QueryErrorKind::Transport => show_offline_banner(),
            QueryErrorKind::Response => show_error_panel(err.message()),
            QueryErrorKind::Cancelled => {}
            QueryErrorKind::Unknown => show_generic_error(),
        }
    }
});
```

## Error states in QueryStatus

[QueryStatus](/docs/api/queries/) has three states relevant to errors:

- `Failure` means the query completed with an error. `error()` will return `Some`.
- `LoadingWithData` means a fetch is in progress while data from an earlier fetch is still available via `data()`. Any fetch that starts with existing data enters this state, typically a refetch or a background revalidation, and the previous error is cleared at that moment, so no prior failure is implied. This is the "show old data while refetching" scenario.
- `Cancelled` means either `cancel_queries` stopped the request, which records no error, or `cancel()` was called on the resource with an error attached. A new query with the same key superseding the current one does not produce this state: the resource moves straight into the new request's loading state and the superseded fetch's result is dropped.

When a refetch fails, gpui-query keeps the last successful data around. You can show it to the user while also surfacing the error:

```rust
entity.read_with(cx, |resource, _| {
    if resource.error().is_some() && resource.has_data() {
        // The refetch failed, but the previous data is still there
        show_stale_data_warning();
        render_from(resource.data().unwrap());
    }
});
```

## Mutation errors

`MutationResource<V, T, E>` tracks errors the same way. After a mutation fails, `status()` returns `MutationStatus::Failure` and `error()` returns the error:

```rust
mutation_entity.read_with(cx, |mutation, _| {
    if mutation.is_failure() {
        if let Some(err) = mutation.error() {
            log::error!("mutation failed: {}", err.sanitized());
        }
    }
});
```

Mutations also track a retry count. To try again after a failure, call `mutate` again. `retry()` only moves the resource back to `Loading` for code that drives it by hand; it does not run the mutator. See [Retry](/docs/guides/retry/) for the full retry configuration.

## Best practices

**Sanitize before logging.** Any error that leaves your app (logs, analytics, crash reporting) should go through `sanitized()`.

```rust
// Good: sanitized before logging
log::error!("query failed: {}", err.sanitized());

// Bad: might leak secrets
log::error!("query failed: {}", err);
```

**Check `has_data()` alongside `error()`.** A resource can have both data and an error at the same time (the `Failure` state, which keeps the previous data; `LoadingWithData` always has its error cleared on entry). If you only check `error()`, you might hide good data that is still valid to show.

**Match on `QueryErrorKind` to decide what to show.** Transport errors warrant a different UI response than server errors. Cancelled errors usually do not need to be shown at all.

For retry configuration, see the [Retry](/docs/guides/retry/) guide. For the full query and mutation API, see [Queries](/docs/api/queries/) and [Mutations](/docs/api/mutations/).
