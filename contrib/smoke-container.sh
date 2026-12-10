#!/usr/bin/env bash
set -euo pipefail
container="$(docker run -d --network none --cap-drop ALL --security-opt no-new-privileges "$1")"
trap 'docker rm -fv "$container" >/dev/null' EXIT
for ((attempt=0; attempt<30; attempt++)); do
  if docker exec "$container" sh -c 'curl -fsS -H "Accept: application/nostr+json" http://127.0.0.1:13131/ | jq -e ".supported_nips | index(1)"' >/dev/null 2>&1; then
    echo "Relay image served the NIP-11 information document."
    exit 0
  fi
  sleep 1
done
docker logs "$container" >&2
exit 1
