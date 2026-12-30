---
title: Query Keys
lede: "Hierarchical, cheap-to-clone cache keys and the QueryKeyFilter for bulk operations"
group: Guides
order: 12
---

Every cached resource in gpui-query is identified by a [`QueryKey`](/docs/api/queries/), a structured, hierarchical key inspired by TanStack Query's array keys (`["users", "42", "posts"]`). Keys drive caching, deduplication, and the bulk operations (`invalidate_queries`, `cancel_queries`, `reset_queries`, `remove_queries`) that the [`QueryClient`](/docs/api/query-client/) exposes.

## Creating a key

A `QueryKey` is an ordered sequence of string segments. The simplest case is a single string:

```rust
use gpui_query::QueryKey;

let key = QueryKey::from("users");
```

For resources scoped by an identifier, build a multi-segment key. The key records the order of the segments, so `["users", "42"]` and `["42", "users"]` are different keys.

```rust
let user_key    = QueryKey::from(["users", "42"]);
let user_posts  = QueryKey::from(["users", "42", "posts"]);
let post_detail = QueryKey::from(["posts", "7"]);
```

You can construct a key from any of:

- `&str` / `String` (single segment)
- `[&str; N]`, `Vec<&str>`, `Vec<String>` (multiple segments)
- `QueryKey::new(iterator)` (panics on an empty iterator: a key must have at least one segment)

## Cheap cloning

Internally a `QueryKey` stores its segments in an `Arc<[Arc<str>]>`, so cloning a key is a single atomic ref-count increment regardless of how many segments it holds. The hook layer and the `QueryClient` both clone keys freely (into buckets, into fetch tasks, into diagnostics).

```rust
let key = QueryKey::from(["users", "42", "posts", "comments"]);
let cloned = key.clone();
assert!(std::sync::Arc::ptr_eq(&key.parts()[0], &cloned.parts()[0]));
```

## Prefix matching

Two methods make hierarchical keys useful:

- `starts_with(prefix)`: `true` when this key begins with `prefix`. This is the primitive the bulk operations use to invalidate a whole subtree.
- `to_path()`: a `users::42::posts`-style display string for DevTools and logs. Segments are joined with `::`, and any `:` or `\` inside a segment is escaped, so two different keys never share a path.

```rust
use gpui_query::QueryKey;

let posts = QueryKey::from(["users", "42", "posts"]);

assert!(posts.starts_with(&QueryKey::from(["users"])));
assert!(posts.starts_with(&QueryKey::from(["users", "42"])));
assert!(!posts.starts_with(&QueryKey::from(["posts"])));

assert_eq!(posts.to_path(), "users::42::posts");
```

> [!TIP]
> Adopt a convention where each segment narrows the scope: `["resource", "id", "view"]`. Then `["users"]` is the whole users subtree, `["users", "42"]` is everything for user 42, and `["users", "42", "posts"]` is that user's posts. Bulk invalidation falls out of this naturally.

## Using keys with hooks

The options-first query hooks (`use_query`, `use_query_with_policy`, `use_query_select`, `use_query_manual_opts`, `use_query_unsignalled_opts`) take `impl Into<QueryOptions>`, so you can pass a bare string for the simple case or a structured key for a scoped resource. `use_infinite_query` is the exception: it takes `InfiniteQueryOptions` by value, so build one with `InfiniteQueryOptions::new(QueryKey::from([...]))` rather than passing a key directly. `&str`, `String`, `QueryKey`, `QueryOptions`, and `(QueryKey, CachePolicy, RequestPolicy)` tuples all convert; array and `Vec` keys convert only into `QueryKey`, so pass them as `QueryKey::from(...)` or build them through `QueryOptions::new(...)`:

```rust
use gpui::{Context, Entity, Subscription};
use gpui_query::hook::use_query;
use gpui_query::{QueryKey, QueryOptions, QueryResource};

#[derive(Clone)]
struct User;

#[derive(Clone, Debug)]
struct MyError;

struct View {
    users: Entity<QueryResource<Vec<User>, MyError>>,
    user: Entity<QueryResource<User, MyError>>,
    posts: Entity<QueryResource<Vec<String>, MyError>>,
    _subs: [Subscription; 3],
}

impl View {
    fn new(cx: &mut Context<Self>) -> Self {
        let (users, users_sub) = use_query("users", |_signal| async move { Ok(vec![]) }, cx);

        let (user, user_sub) = use_query(
            QueryKey::from(["users", "42"]),
            |_signal| async move { Ok(User) },
            cx,
        );

        let (posts, posts_sub) = use_query(
            QueryOptions::new(["users", "42", "posts"]),
            |_signal| async move { Ok(vec![]) },
            cx,
        );
        Self { users, user, posts, _subs: [users_sub, user_sub, posts_sub] }
    }
}
```

## QueryKeyFilter

The bulk operations on `QueryClient` do not take a raw key; they take a [`QueryKeyFilter`](/docs/api/query-client/), which is how you say *which* keys to act on. There are three variants:

| Filter     | Matches                                                   |
| ---------- | -------------------------------------------------------- |
| `Exact(k)` | Only the key that is exactly equal to `k`.               |
| `Prefix(k)`| Every key that `starts_with(k)`: the whole subtree.    |
| `All`      | Every key in the cache.                                  |

`QueryKeyFilter` is `Copy`, so you can build it inline at the call site:

```rust
use gpui_query::client::QueryClient;
use gpui_query::core::{QueryKey, QueryKeyFilter};

fn example(client: &mut QueryClient, cx: &mut gpui::App) {
    let users = QueryKey::from(["users"]);
    client.invalidate_queries(&QueryKeyFilter::Prefix(&users), cx);

    let one = QueryKey::from(["users", "42"]);
    client.invalidate_queries(&QueryKeyFilter::Exact(&one), cx);

    client.remove_queries(&QueryKeyFilter::All);
}
```

### Choosing a filter

- **`Exact`** when you know the full key (for example, after a mutation that updates a single record). Invalidating the exact key `["users", "42"]` marks only that user stale; it refetches on its next mount or `fetch_query`.
- **`Prefix`** when a mutation affects a family of resources. For example, after creating a user, invalidating the prefix `["users"]` marks the users list and every cached user stale; each refetches on its next mount or `fetch_query`, since invalidation itself starts no request.
- **`All`** for global resets, most commonly on logout. Use `reset_queries`: it clears the data, cancels running requests and updates mounted views. `remove_queries` leaves the data in views that are open. If you [persist the cache](/docs/guides/persistence/#clear-saved-data), clear the saved copy too.

## Patterns

### Scoped keys for list + detail

Keep the list and a detail view under a shared prefix so one invalidation marks both stale:

```rust
let list = QueryKey::from(["users"]);
let detail = QueryKey::from(["users", id.as_str()]);
```

After an update mutation, `client.invalidate_queries(&QueryKeyFilter::Prefix(&list), cx)` marks the list and any cached detail pages stale in one call; each refetches on its next mount or `fetch_query`.

### Dynamic segments

`QueryKey` only stores strings. To scope by a non-string id, format it into the key:

```rust
let key = QueryKey::from(["projects", &project_id.to_string(), "members"]);
```

### Avoid empty keys

`QueryKey::new` with a zero-length iterator panics. Every key must have at least one segment; there is no "root" key. Use `QueryKeyFilter::All` when you mean "everything".

## Next steps

- [`QueryClient`](/docs/api/query-client/): the bulk operations that consume a `QueryKeyFilter`.
- [Caching](/docs/guides/caching/): how `CachePolicy` interacts with keys.
- [Error handling](/docs/guides/error-handling/): surfacing failures keyed by resource.
