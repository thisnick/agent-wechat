#!/usr/bin/env bash
# Run a generated-audio fixture in a dedicated container, with no physical devices.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../../../../.." && pwd)
BINARY=${1:?Supply the built isolated_loopback example path}
BINARY=$(realpath "$BINARY")
if [ ! -f "$BINARY" ] || [ ! -x "$BINARY" ]; then
  echo 'Expected an executable isolated_loopback example.' >&2
  exit 1
fi
container="agent-wechat-audio-fixture-$(date +%s)-$$"
cli_mount=()
if [ -n "${2:-}" ]; then
  cli=$(realpath "$2")
  test -f "$cli" && test -x "$cli"
  cli_mount=(--mount "type=bind,src=$cli,dst=/wx,readonly")
fi
# CI passes an image it already built or restored from its cache, so the
# fixture's packages aren't downloaded on every run. Otherwise build a
# throwaway image here and remove it afterwards.
if [ -n "${AUDIO_FIXTURE_IMAGE:-}" ] && docker image inspect "$AUDIO_FIXTURE_IMAGE" >/dev/null 2>&1; then
  image=$AUDIO_FIXTURE_IMAGE
else
  image="agent-wechat-audio-fixture:$(date +%s)-$$"
  trap 'docker image rm "$image" >/dev/null 2>&1 || true' EXIT
  docker build --tag "$image" "$ROOT/packages/native-client-rust/crates/wechat-audio/tests/pulse"
fi
# --rm removes only this new container, never existing services or volumes.
docker run --rm --name "$container" --network none --read-only \
  --cap-drop ALL --security-opt no-new-privileges --pids-limit 64 --memory 256m --cpus 1 \
  --tmpfs /tmp:rw,nosuid,nodev,size=64m,mode=1777 \
  --mount "type=bind,src=$BINARY,dst=/probe,readonly" "${cli_mount[@]}" "$image"
