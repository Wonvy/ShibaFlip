#!/bin/bash
# 在 Mac 上编译两种芯片都能用的 ShibaFlip.app，并压缩成 ShibaFlip-mac.zip
set -euo pipefail
cd "$(dirname "$0")/.."
export MACOSX_DEPLOYMENT_TARGET=13.0
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
for target in aarch64-apple-darwin x86_64-apple-darwin; do
  cargo build --release --locked --target "$target"
done
app=target/ShibaFlip.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
lipo -create -output "$app/Contents/MacOS/shibaflip" target/{aarch64,x86_64}-apple-darwin/release/shibaflip
sed "s/VERSION/$version/" mac/Info.plist > "$app/Contents/Info.plist"
cp mac/icon.icns "$app/Contents/Resources/"
# 没有苹果开发者证书，只做本地签名；Apple 芯片的 Mac 要求至少有这个
codesign --force --sign - "$app"
codesign --verify --strict "$app"
rm -f target/ShibaFlip-mac.zip
ditto -c -k --keepParent "$app" target/ShibaFlip-mac.zip
