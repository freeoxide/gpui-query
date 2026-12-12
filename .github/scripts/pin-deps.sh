#!/usr/bin/env bash
set -euo pipefail

if [ $# -ge 1 ] && [ -n "${1:-}" ]; then
  case "$1" in
    --manifest-path=*) cd "$(dirname "${1#--manifest-path=}")" ;;
    *) cd "$1" ;;
  esac
fi

workspace_manifest="$(cargo locate-project --workspace --message-format plain)"
lockfile="$(dirname "$workspace_manifest")/Cargo.lock"

if [ ! -f "$lockfile" ]; then
  cargo generate-lockfile
fi

pins=(
  "ahash@0.8 0.8.12"
  "uuid@1 1.11.0"
  "proptest@1 1.6.0"
  "tempfile@3 3.20.0"
  "const-random@0.1 0.1.17"
  "const-random-macro@0.1 0.1.16"
  "reqwest@0.12 0.12.24"
  "hyper-util@0.1 0.1.14"
  "quinn@0.11 0.11.6"
  "quinn-proto@0.11 0.11.9"
  "tokio-util@0.7 0.7.13"
  "tokio@1 1.47.1"
  "socket2@0.6 0.6.3"
  "mio@1 1.0.3"
  "jobserver@0.1 0.1.33"
  "libc@0.2 0.2.189"
)

for pin in "${pins[@]}"; do
  spec="${pin%% *}"
  version="${pin##* }"
  package="${spec%%@*}"
  if grep -q "^name = \"$package\"" "$lockfile"; then
    cargo update -p "$spec" --precise "$version"
  fi
done
