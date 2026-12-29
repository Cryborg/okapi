#!/usr/bin/env bash
# Builds Okapi's Debian package from this checkout, in an Ubuntu 24.04
# container: target/deb/okapi_<version>_amd64.deb. Needs podman, no root.
# The container sees the sources read-only, and nothing else of this machine;
# its downloads and its build stay in target/deb for the next time.
set -euo pipefail

readonly IMAGE=okapi-deb-build

workspace=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
readonly workspace
readonly output="$workspace/target/deb"

if ! command -v podman > /dev/null; then
    echo "podman is needed: sudo apt install podman" >&2
    exit 1
fi
rust_version=$(sed -n 's/^rust-version = "\(.*\)"$/\1/p' "$workspace/Cargo.toml")
readonly rust_version
if [[ -z $rust_version ]]; then
    echo "$workspace/Cargo.toml names no rust-version." >&2
    exit 1
fi

podman build --tag "$IMAGE" --build-arg "RUST_VERSION=$rust_version" \
    --file "$workspace/packaging/linux/deb/Containerfile" "$workspace/packaging/linux/deb"
mkdir -p "$output/cargo" "$output/build"
podman run --rm \
    --volume "$workspace:/okapi:ro" \
    --volume "$output/cargo:/cargo" \
    --volume "$output/build:/target" \
    --volume "$output:/output" \
    "$IMAGE" /okapi/packaging/linux/deb/assemble.sh
