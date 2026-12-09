#!/bin/bash
# P4inter.app をビルドして build/ に出力する
#   ./scripts/build-app.sh            … ビルドのみ
#   ./scripts/build-app.sh --install  … /Applications にコピー
# 署名: 環境変数 SIGN_IDENTITY があればその証明書、なければ Apple Development 証明書、無ければアドホック署名
set -euo pipefail
cd "$(dirname "$0")/.."

APP_NAME=P4inter
APP="build/${APP_NAME}.app"

echo "==> swift build (release)"
swift build -c release
BIN="$(swift build -c release --show-bin-path)/${APP_NAME}"

echo "==> .app バンドル作成"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/${APP_NAME}"
cp Resources/Info.plist "$APP/Contents/Info.plist"

if [ ! -f Resources/AppIcon.icns ]; then
  echo "==> アイコン生成"
  TMP="$(mktemp -d)"
  swift scripts/make-icon.swift "$TMP/icon.png"
  ICONSET="$TMP/AppIcon.iconset"
  mkdir -p "$ICONSET"
  for s in 16 32 128 256 512; do
    sips -z $s $s "$TMP/icon.png" --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
    sips -z $((s*2)) $((s*2)) "$TMP/icon.png" --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
  done
  iconutil -c icns "$ICONSET" -o Resources/AppIcon.icns
  rm -rf "$TMP"
fi
cp Resources/AppIcon.icns "$APP/Contents/Resources/AppIcon.icns"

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
