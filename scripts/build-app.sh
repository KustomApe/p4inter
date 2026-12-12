#!/bin/bash
# P4inter.app をビルドして build/ に出力する
#   ./scripts/build-app.sh            … ビルドのみ
#   ./scripts/build-app.sh --install  … /Applications にコピー
# 環境変数:
#   SIGN_IDENTITY  署名に使う証明書（なければ Apple Development 証明書、それも無ければアドホック署名）
#   OUT_DIR        出力先（既定: build）
set -euo pipefail
cd "$(dirname "$0")/.."

APP_NAME=P4inter
OUT_DIR="${OUT_DIR:-build}"
APP="${OUT_DIR}/${APP_NAME}.app"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"

echo "==> cargo build --release (v${VERSION})"
cargo build --release --locked
BIN="$(cargo metadata --format-version 1 --no-deps | sed -E 's/.*"target_directory":"([^"]*)".*/\1/')/release/p4inter"

echo "==> .app バンドル作成"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/${APP_NAME}"
cp packaging/Info.plist "$APP/Contents/Info.plist"
plutil -replace CFBundleShortVersionString -string "$VERSION" "$APP/Contents/Info.plist"
plutil -replace CFBundleVersion -string "$VERSION" "$APP/Contents/Info.plist"
cp packaging/AppIcon.icns "$APP/Contents/Resources/AppIcon.icns"

IDENTITY="${SIGN_IDENTITY:-}"
if [ -z "$IDENTITY" ]; then
  IDENTITY="$(security find-identity -v -p codesigning 2>/dev/null | grep -m1 'Apple Development' | sed -E 's/.*"(.*)"/\1/' || true)"
fi
echo "==> 署名: ${IDENTITY:-アドホック}"
codesign --force --sign "${IDENTITY:--}" --identifier local.p4inter.P4inter "$APP"

if [ "${1:-}" = "--install" ]; then
  echo "==> /Applications にインストール"
  rm -rf "/Applications/${APP_NAME}.app"
  cp -R "$APP" "/Applications/${APP_NAME}.app"
  echo "完了: /Applications/${APP_NAME}.app"
else
  echo "完了: $APP"
fi
