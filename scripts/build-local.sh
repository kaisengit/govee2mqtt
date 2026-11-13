#!/bin/bash
# Build and test a local-only govee2mqtt image without installing Rust on the host.
#
# The toolchain runs in a container with a memory limit, and a watchdog stops
# the build if the host itself runs low on memory, so that a build on a small
# machine (eg: a Raspberry Pi that also runs other services) fails safely.
#
# Usage: scripts/build-local.sh [test|fmt|clippy|build|image|all]
set -euo pipefail

cd "$(dirname "$0")/.."

IMAGE_NAME=${IMAGE_NAME:-govee2mqtt-custom}
RUST_IMAGE=${RUST_IMAGE:-rust:1-bookworm}
BUILDENV_IMAGE=${BUILDENV_IMAGE:-govee2mqtt-buildenv}
CACHE_DIR=${CACHE_DIR:-$(dirname "$(pwd)")/.cache/govee2mqtt}
BUILD_MEMORY=${BUILD_MEMORY:-1400m}
BUILD_CPUS=${BUILD_CPUS:-3}
BUILD_JOBS=${BUILD_JOBS:-2}
MIN_HOST_AVAILABLE_MB=${MIN_HOST_AVAILABLE_MB:-100}
CONTAINER=govee2mqtt-build

case "$(uname -m)" in
  aarch64|arm64) PLATFORM=linux/arm64 ;;
  x86_64) PLATFORM=linux/amd64 ;;
  *) echo "unsupported machine $(uname -m)" >&2; exit 1 ;;
esac

version_tag() {
  local tag
  tag="$(git show -s --format=%cd --date=format:%Y.%m.%d HEAD)-$(git rev-parse --short=8 HEAD)-custom"
  if [ -n "$(git status --porcelain --untracked-files=no)" ]; then
    tag="$tag-dirty"
  fi
  echo "$tag"
}

ensure_buildenv() {
  if ! docker image inspect "$BUILDENV_IMAGE" >/dev/null 2>&1; then
    docker build -t "$BUILDENV_IMAGE" - <<EOF
FROM $RUST_IMAGE
RUN rustup component add rustfmt clippy
EOF
  fi
}

watch_host_memory() {
  local low=0 avail
  while sleep 5; do
    avail=$(awk '/MemAvailable/ {print int($2/1024)}' /proc/meminfo)
    if [ "$avail" -lt "$MIN_HOST_AVAILABLE_MB" ]; then
      low=$((low + 1))
    else
      low=0
    fi
    if [ "$low" -ge 2 ]; then
      echo "Host has only ${avail} MiB available; stopping the build" >&2
      docker kill "$CONTAINER" >/dev/null 2>&1 || true
      return
    fi
  done
}

in_buildenv() {
  ensure_buildenv
  mkdir -p "$CACHE_DIR"

  watch_host_memory &
  local watchdog=$!
  local rc=0

  # memory.peak reports the high-water mark of the container, which is
  # the number to look at when deciding whether this machine can build.
  docker run --rm --name "$CONTAINER" \
    --memory "$BUILD_MEMORY" --memory-swap "$BUILD_MEMORY" \
    --cpus "$BUILD_CPUS" --oom-score-adj 1000 \
    --user "$(id -u):$(id -g)" \
    -e CARGO_HOME=/cache/cargo \
    -e CARGO_TARGET_DIR=/cache/target \
    -e CARGO_BUILD_JOBS="$BUILD_JOBS" \
    -e CARGO_TERM_COLOR=never \
    -v "$(pwd)":/src -v "$CACHE_DIR":/cache -w /src \
    "$BUILDENV_IMAGE" \
    sh -c '"$@"; rc=$?; echo "peak build memory: $(( $(cat /sys/fs/cgroup/memory.peak 2>/dev/null || echo 0) / 1048576 )) MiB"; exit $rc' sh "$@" \
    || rc=$?

  kill "$watchdog" 2>/dev/null || true
  return "$rc"
}

do_test() {
  in_buildenv cargo test --release --all
}

do_build() {
  version_tag > .tag
  in_buildenv cargo build --release --bin govee
  mkdir -p "docker-target/$PLATFORM"
  cp "$CACHE_DIR/target/release/govee" "docker-target/$PLATFORM/govee"
}

do_image() {
  do_build
  local tag
  tag=$(cat .tag)
  docker build -t "$IMAGE_NAME:$tag" -t "$IMAGE_NAME:latest" .
  echo "Built $IMAGE_NAME:$tag"
}

case "${1:-all}" in
  test) do_test ;;
  fmt) in_buildenv cargo fmt --all ;;
  clippy) in_buildenv cargo clippy --release --all -- -D warnings ;;
  build) do_build ;;
  image) do_image ;;
  all) do_test; do_image ;;
  *) echo "usage: $0 [test|fmt|clippy|build|image|all]" >&2; exit 1 ;;
esac
