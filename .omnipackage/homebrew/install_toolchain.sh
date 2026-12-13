#!/usr/bin/env bash
# Installs rust with the macOS targets and the osxcross Open SDK (no Apple code) into the macos build container.
# Runs as before_build_script, so image_cache keeps the result.

set -xEeuo pipefail

RUST_VERSION=1.98.1
SDK_URL=https://github.com/tpoechtrager/osxcross-open-sdk/releases/download/232a9d8/MacOSX26.5-open-sdk-232a9d8.tar.xz
SDK_SHA256=e05e37e1f41d77b72fd74ad2ed952439b1f15e2fca50abe3cb943e90348fbff2

cd /tmp
for component in "rust-${RUST_VERSION}-$(uname -m)-unknown-linux-gnu" "rust-std-${RUST_VERSION}-aarch64-apple-darwin" "rust-std-${RUST_VERSION}-x86_64-apple-darwin"; do
    curl -fsSLO "https://static.rust-lang.org/dist/${component}.tar.gz"
    tar -xzf "${component}.tar.gz"
    "./${component}/install.sh" --prefix=/usr
    rm -rf "${component}" "${component}.tar.gz"
done

curl -fsSL -o sdk.tar.xz "$SDK_URL"
echo "${SDK_SHA256}  sdk.tar.xz" | sha256sum -c -
mkdir -p /opt/MacOSX.sdk
tar -xJf sdk.tar.xz -C /opt/MacOSX.sdk --strip-components=1
rm sdk.tar.xz
