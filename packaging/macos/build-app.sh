#!/bin/sh
# Build NexoraBridge.app and the .dmg with the daemon inside the bundle.
#
#   packaging/macos/build-app.sh            # this Mac's architecture
#   TARGET=x86_64-apple-darwin packaging/macos/build-app.sh
#
# Output: crates/nb-ui/src-tauri/target/<target>/release/bundle/{macos,dmg}/
# Signing: ad-hoc ("-") by default, see packaging/macos/README.md.
set -eu
# The dmg step runs shell tools; a `head` from XAMPP or Perl's libwww earlier in PATH breaks it.
PATH="/usr/bin:/bin:/usr/sbin:/sbin:$PATH"

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
TARGET=${TARGET:-$(rustc -vV | sed -n 's/^host: //p')}
UI="$ROOT/crates/nb-ui"

echo "==> daemon for $TARGET"
cargo build --release --locked -p nb-core --target "$TARGET" --manifest-path "$ROOT/Cargo.toml"

# Tauri wants the external binary named after the target and drops the suffix in the bundle,
# so it ends up as Contents/MacOS/nexora-bridge-daemon.
mkdir -p "$UI/src-tauri/binaries"
cp "$ROOT/target/$TARGET/release/nexora-bridge-daemon" \
   "$UI/src-tauri/binaries/nexora-bridge-daemon-$TARGET"

echo "==> app and dmg"
cd "$UI"
npm ci --no-audit --no-fund
# externalBin is in its own file, given only here: tauri-build checks that the file exists,
# which would break clippy and the tests wherever the daemon has not been built.
npx tauri build --target "$TARGET" --config src-tauri/tauri.bundle.conf.json

BUNDLE="$UI/src-tauri/target/$TARGET/release/bundle"
APP=$(ls -d "$BUNDLE"/macos/*.app)
test -x "$APP/Contents/MacOS/nexora-bridge-daemon"
echo "==> done"
echo "$APP"
ls "$BUNDLE"/dmg/*.dmg
