#!/usr/bin/env bash
# Cross-compiles a universal (arm64 + x86_64) macOS binary into $OMNIPACKAGE_OUTPUT_DIR.
# Only libSystem and the SDK's frameworks can be linked: vendor or statically link C dependencies.

set -xEeuo pipefail

export SDKROOT=/opt/MacOSX.sdk MACOSX_DEPLOYMENT_TARGET=11.0 PACKAGE_VERSION="$OMNIPACKAGE_VERSION"
PATH="$(ls -d /usr/lib/llvm-*/bin | tail -1):$PATH"
export PATH

for target in aarch64-apple-darwin x86_64-apple-darwin; do
    env_target=${target//-/_}
    export "CARGO_TARGET_${env_target^^}_LINKER=rust-lld" "CARGO_TARGET_${env_target^^}_RUSTFLAGS=-Clink-arg=-adhoc_codesign" "CC_${env_target}=clang" "AR_${env_target}=llvm-ar"
    cargo build --release --target "$target"
done

llvm-lipo -create -output "$OMNIPACKAGE_OUTPUT_DIR/omnipackage" target/aarch64-apple-darwin/release/omnipackage target/x86_64-apple-darwin/release/omnipackage
