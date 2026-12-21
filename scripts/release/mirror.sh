#!/usr/bin/env bash
set -euo pipefail

if [[ -z "$SERVER_SSH_KEY_B64$MIRROR_HOST$MIRROR_USER$MIRROR_PATH" ]]; then
  echo "::notice::Mirror disabled. GitHub release and update feeds are available."
  exit 0
fi
: "${SERVER_SSH_KEY_B64:?}" "${MIRROR_HOST:?}" "${MIRROR_USER:?}" "${MIRROR_PATH:?}"
[[ "$MIRROR_PATH" =~ ^[a-zA-Z0-9_./-]+$ ]]
key=$(mktemp)
trap 'rm -f "$key"' EXIT
printf '%s' "$SERVER_SSH_KEY_B64" | base64 -d > "$key"
printf '\n' >> "$key"
opts=(-i "$key" -o BatchMode=yes -o StrictHostKeyChecking=accept-new)
host="$MIRROR_USER@$MIRROR_HOST"
scp "${opts[@]}" mirror/*.exe "$host:$MIRROR_PATH/"
for file in mirror/*.json; do
  dest="$MIRROR_PATH/${file##*/}"
  scp "${opts[@]}" "$file" "$host:$dest.tmp"
  ssh "${opts[@]}" "$host" "mv -f '$dest.tmp' '$dest'"
done
