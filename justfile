set positional-arguments

# List available recipes
default:
    @just --list

# Run everything rust.yml runs, except the apt install
check: _lint test release-check wasm-check

_lint:
    cargo fmt --all -- --check
    cargo clippy -p gpui-query --no-default-features --features core --all-targets -- -D warnings
    cargo clippy -p gpui-query --no-default-features --features client --all-targets -- -D warnings
    cargo clippy -p gpui-query --no-default-features --features hook --all-targets -- -D warnings
    RUSTDOCFLAGS="-D warnings" cargo doc --all-features --no-deps

# Run all tests with all features
test:
    cargo test --all-features

# Run tests for a specific feature
test-feature feature:
    cargo test --features "{{ feature }}"

# Release-profile build and clippy (the rust.yml release job)
release-check:
    cargo build --all-features --release
    cargo clippy --all-features --all-targets --release -- -D warnings

# Build core and the http satellite for wasm32 (the rust.yml wasm job)
wasm-check:
    cargo build --target wasm32-unknown-unknown -p gpui-query --no-default-features --features core
    cargo build --target wasm32-unknown-unknown -p gpui-query-http
    cargo build --target wasm32-unknown-unknown -p gpui-query-http --features reqwest

# Install web dependencies
web-install:
    cd web && bun install

# Run all web gates from web.yml, in order
web-check:
    cd web && bun run fmt:check
    cd web && bun run lint
    cd web && bun run brand:check:source
    cd web && bun run i18n:check
    cd web && bun run typecheck
    cd web && bun run test
    cd web && bun run build
    cd web && bun run brand:check
    cd web && bun run doctor

# Build the website into web/dist
web-build:
    cd web && bun run build

# Start the web dev server on port 3000
web-dev:
    cd web && bun run dev

# Preview the built site
web-preview:
    cd web && bun run preview

# Trigger a manual crate publish for a given tag (e.g. just publish v0.1.1)
publish tag:
    gh workflow run "Publish Crate (Manual)" --field tag="{{ tag }}"

# Manually trigger the Website workflow, which deploys from master
deploy:
    gh workflow run "Website"

# Check status of recent workflow runs
ci-status:
    gh run list --limit 10

# Watch a specific workflow run by its ID
ci-watch run_id:
    gh run watch {{ run_id }}

# View logs for a specific run
ci-logs run_id:
    gh run view {{ run_id }} --log

# Open the GitHub releases page
releases:
    open "https://github.com/freeoxide/gpui-query/releases"

# Commit the newest CHANGELOG section and push master to start the release (e.g. just release 0.1.2)
release version:
    @echo "Preparing release {{ version }}..."
    @first="$(sed -nE 's/^## \[([0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?)\].*/\1/p' CHANGELOG.md | head -n 1)" && [ "$first" = "{{ version }}" ] || (echo "Error: the newest CHANGELOG section is [$first], not [{{ version }}]. Add a [{{ version }}] section at the top." && exit 1)
    git add CHANGELOG.md
    @if git diff --cached --quiet; then echo "Nothing staged. Make sure CHANGELOG.md has changes."; exit 1; fi
    git commit -m "chore: release v{{ version }}"
    git push origin master
    @echo "Pushed. The Changelog Release workflow will handle the rest: tag, GitHub Release, publish, deploy."

# Set CARGO_REGISTRY_TOKEN (prompts for the token value)
set-cargo-token:
    gh secret set CARGO_REGISTRY_TOKEN

# List configured secrets
secrets:
    gh secret list
