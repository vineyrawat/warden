#!/usr/bin/env bash
# Builds a signed release and writes latest.json for the in-app updater.
#
#   scripts/release.sh            # key from ~/.tauri/warden.key
#
# Upload to the GitHub release v<version>:
#   target/release/bundle/dmg/Warden_<version>_aarch64.dmg
#   target/release/bundle/macos/Warden_<version>_aarch64.app.tar.gz   (+ .sig)
#   target/release/bundle/macos/latest.json
# The app reads releases/latest/download/latest.json, so the newest release must carry it.
set -euo pipefail
cd "$(dirname "$0")/.."

KEY="${TAURI_SIGNING_KEY_PATH:-$HOME/.tauri/warden.key}"
[ -f "$KEY" ] || { echo "no signing key at $KEY" >&2; exit 1; }
export TAURI_SIGNING_PRIVATE_KEY="$(cat "$KEY")"
export TAURI_SIGNING_PRIVATE_KEY_PASSWORD="${TAURI_SIGNING_PRIVATE_KEY_PASSWORD:-}"

pnpm tauri build

VERSION="$(node -p "require('./src-tauri/tauri.conf.json').version")"
B=target/release/bundle/macos
ASSET="Warden_${VERSION}_aarch64.app.tar.gz"
cp "$B/Warden.app.tar.gz" "$B/$ASSET"
cp "$B/Warden.app.tar.gz.sig" "$B/$ASSET.sig"

VERSION="$VERSION" ASSET="$ASSET" SIG="$(cat "$B/$ASSET.sig")" python3 - > "$B/latest.json" <<'PY'
import datetime, json, os
v = os.environ["VERSION"]
print(json.dumps({
    "version": v,
    "notes": f"Warden {v}: see https://github.com/vineyrawat/warden/releases/tag/v{v}",
    "pub_date": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    "platforms": {
        "darwin-aarch64": {
            "signature": os.environ["SIG"],
            "url": f"https://github.com/vineyrawat/warden/releases/download/v{v}/{os.environ['ASSET']}",
        }
    },
}, indent=2))
PY
echo "built $VERSION"
ls -1 "$B/$ASSET" "$B/$ASSET.sig" "$B/latest.json" target/release/bundle/dmg/*"${VERSION}"*.dmg
