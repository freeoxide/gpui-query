---
title: "gpui-query on gpui 0.3"
description: "GPUI 0.3.0 is out on crates.io. App startup moved to gpui_platform, async context calls return plain values, and gpui-query follows with its next release."
date: "2026-12-16"
category: Releases
art: window
author: "hmziqrs"
tags:
  - gpui
  - rust
  - release
---

GPUI 0.3.0 landed on crates.io on December 9. GPUI now lives in the `zed-industries/gpui` repository, and 0.3.0 changes a few APIs that app code touches every day. `gpui-query` moves to it in the next release. The `gpui-query` API itself does not change. Your query code stays put. The adjustments sit in app startup and in async tasks that touch globals.

## Start the app through gpui_platform

gpui 0.3 splits the platform backends into their own crates. `Application::new()` is gone. The convenience constructor lives in `gpui_platform` now:

```toml
[dependencies]
gpui = "0.3"
gpui_platform = "0.3"
```

```rust
use gpui::BorrowAppContext;
use gpui_platform::application;
use gpui_query::QueryClient;

application().run(|cx| {
    cx.set_global(QueryClient::new());
});
```

That is the same entry point the gpui examples use. If you prefer to build the platform yourself, `Application::with_platform(gpui_platform::current_platform(false))` does the same job with more typing.

## Async context calls return plain values

gpui 0.2.2 routed async context calls through an associated `Result` type. `has_global` on an `AsyncApp` came back as `Result<bool>`, and `update_global` wrapped your return value the same way. gpui 0.3 drops the wrapper. Calls return what your closure returns:

```rust
// gpui 0.2.2, on an AsyncApp
if matches!(cx.has_global::<QueryClient>(), Ok(true)) {
    // ...
}
let delta = cx.update_global::<QueryClient, _>(|client, cx| compute(client, cx));
let Some(delta) = delta.ok().flatten() else { return };

// gpui 0.3
if cx.has_global::<QueryClient>() {
    // ...
}
let delta = cx.update_global::<QueryClient, _>(|client, cx| compute(client, cx));
let Some(delta) = delta else { return };
```

One knock-on effect shows up in async tasks. `Entity::update` used to return `Result<()>` there, so plenty of code carries a `let _ =` to swallow it. It returns `()` now. Clippy's `let_unit_value` lint will point at each one and the fix is to delete the binding.

## What did not change

`QueryClient`, the hooks, cache policies, retry, and persistence all keep their signatures. The `core` layer has no gpui dependency and builds as before, including for wasm. One thing to watch: the published `gpui-query` 0.3.1 still asks for gpui 0.2.2. Move your app to gpui 0.3 once the release carrying this change is out. It will be a minor bump, since the gpui requirement moves under it.

The deprecated `gpui-query-legacy` crate stays frozen on gpui 0.2.2 for apps that cannot move yet.