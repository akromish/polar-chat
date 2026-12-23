#!/bin/sh
set -eu

cd "$(dirname "$0")/.."
target="${CARGO_TARGET_DIR:-target}"
bundle="$target/bundle/Polar Code.app"
contents="$bundle/Contents"
plist="$contents/Info.plist"
version="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)"

cargo build --release --package polar-code

rm -rf "$bundle"
mkdir -p "$contents/MacOS" "$contents/Resources"
cp "$target/release/polar-code" "$contents/MacOS/polar-code"
cp crates/app/assets/brand/AppIcon.icns "$contents/Resources/AppIcon.icns"
cp LICENSE "$contents/Resources/LICENSE"
cp crates/app/assets/fonts/OFL.txt "$contents/Resources/SourceSerif-OFL.txt"
cp crates/app/Info.plist "$plist"

put() {
  plutil -insert "$1" "$2" "$3" "$plist"
}

put CFBundleIdentifier -string "${POLAR_CODE_BUNDLE_ID:-dev.polarcode.app}"
put CFBundleName -string "Polar Code"
put CFBundleDisplayName -string "Polar Code"
put CFBundleExecutable -string "polar-code"
put CFBundleIconFile -string "AppIcon"
put CFBundlePackageType -string "APPL"
put CFBundleInfoDictionaryVersion -string "6.0"
put CFBundleShortVersionString -string "$version"
put CFBundleVersion -string "$version"
put LSApplicationCategoryType -string "public.app-category.developer-tools"
put NSPrincipalClass -string "NSApplication"

codesign --force --sign "${POLAR_CODE_SIGN_AS:--}" "$bundle"
codesign --verify --strict "$bundle"
echo "$bundle"
