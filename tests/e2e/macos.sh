#!/bin/sh
# Manual end-to-end test of the `macos` (Homebrew) target. Builds and publishes on this Linux host with podman or docker,
# then installs and upgrades with brew on a Mac over ssh like an end user:
#   cargo build && MAC_HOST=user@mac sh tests/e2e/macos.sh
set -eu

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
BIN=${OMNIPACKAGE_BIN:-$ROOT/target/debug/omnipackage}
ENV_FILE=${ENV_FILE:-$ROOT/.env}
MAC_HOST=${MAC_HOST:?set MAC_HOST to the ssh destination of a Mac with Homebrew}
REPOSITORY="R2 test"
PKG=omnipackage-macos-hello
TAP=omnipackage/$PKG
WORK=$(mktemp -d)
PROJECT=$WORK/project
MAC_BIN='$(brew --prefix)/bin/'$PKG

step() { printf '\n===== %s =====\n' "$*"; }
fail() { echo "macos e2e: FAIL: $*" >&2; exit 1; }
mac() { ssh -o BatchMode=yes "$MAC_HOST" "export PATH=/opt/homebrew/bin:/usr/local/bin:\$PATH HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_ENV_HINTS=1; $*"; }
gone() { ! curl -fsI "$1" >/dev/null 2>&1; }
cleanup() { mac "brew uninstall --force $TAP/$PKG >/dev/null 2>&1; brew untap $TAP >/dev/null 2>&1; true"; }
check_installed() {
  ! grep -q "Pouring" "$2" || fail "$1 was poured from a bottle, expected the prebuilt binary"
  ! mac "xattr -p com.apple.quarantine $MAC_BIN" >/dev/null 2>&1 || fail "$1 binary is quarantined"
  mac "codesign -v $MAC_BIN" || fail "$1 binary has no valid ad-hoc signature"
  archs=$(mac "lipo -archs $MAC_BIN")
  case "$archs" in *arm64*x86_64* | *x86_64*arm64*) ;; *) fail "$1 binary is not universal: $archs" ;; esac
  out=$(mac "$MAC_BIN")
  echo "$out" | grep -q "^$PKG $1 " || fail "expected '$PKG $1 <tz>', got: $out"
}

[ -x "$BIN" ] || fail "no omnipackage binary at $BIN (cargo build first)"
command -v podman >/dev/null || command -v docker >/dev/null || fail "podman or docker not found"
[ -r "$ENV_FILE" ] || fail "no env file at $ENV_FILE (needs the CLOUDFLARE_* vars of the $REPOSITORY repository)"
mac "command -v brew >/dev/null" || fail "brew not found on $MAC_HOST"
cleanup
trap cleanup EXIT

cp -R "$ROOT/tests/fixtures/macos_project" "$PROJECT"
for f in install_toolchain.sh build.sh; do
  sed "s/__INIT_PACKAGE_NAME__/$PKG/g" "$ROOT/src/init/templates/rust/homebrew/$f" > "$PROJECT/.omnipackage/homebrew/$f"
  chmod +x "$PROJECT/.omnipackage/homebrew/$f"
done
cp "$ENV_FILE" "$WORK/.env"
printf 'GPG_KEY=%s\n' "$("$BIN" gpg generate -n E2E -e e2e@example.com --format base64 | tr -d '\n')" >> "$WORK/.env"
set_version() { sed -i "s/^version = .*/version = \"$1\"/" "$PROJECT/Cargo.toml"; }
omni() { "$BIN" "$@" "$PROJECT" --env-file "$WORK/.env"; }

PAGE=$(omni info --show-install-page-url --repository "$REPOSITORY")
BASE=${PAGE%/install.html}
TAP_URL=$BASE/macos/tap.git
echo "repository: $REPOSITORY, base: $BASE, mac: $MAC_HOST"

step "release 1.0.0"
set_version 1.0.0
omni release --distros macos --repository "$REPOSITORY" --build-dir "$WORK/build-1"

step "build 1.0.1"
set_version 1.0.1
omni build --distros macos --build-dir "$WORK/build-2"

step "mac: tap and install 1.0.0"
mac "brew tap $TAP $TAP_URL"
mac "brew install $TAP/$PKG" > "$WORK/install.log" 2>&1 || { cat "$WORK/install.log"; fail "brew install"; }
cat "$WORK/install.log"
check_installed 1.0.0 "$WORK/install.log"

step "publish 1.0.1, mac: brew update && brew upgrade"
omni publish --distros macos --repository "$REPOSITORY" --build-dir "$WORK/build-2"
gone "$BASE/macos/$PKG-1.0.0-macos.tar.gz" || fail "retention did not remove the 1.0.0 archive"
mac "brew update"
mac "brew upgrade $TAP/$PKG" > "$WORK/upgrade.log" 2>&1 || { cat "$WORK/upgrade.log"; fail "brew upgrade"; }
cat "$WORK/upgrade.log"
check_installed 1.0.1 "$WORK/upgrade.log"
mac "brew test $TAP/$PKG"

step "mac: install.sh"
cleanup
mac "curl -fsSL $BASE/install.sh | sh -s -- -y" > "$WORK/install-sh.log" 2>&1 || { cat "$WORK/install-sh.log"; fail "install.sh"; }
cat "$WORK/install-sh.log"
check_installed 1.0.1 "$WORK/install-sh.log"

step "report"
ls "$WORK"/build-2/*/output/
mac "brew info $TAP/$PKG" | head -3
echo "install page: $PAGE"
echo "macos e2e: PASS (workdir $WORK)"
echo "remove published files: ruby $ROOT/scripts/clear_bucket.rb repositories-test macos-e2e"
