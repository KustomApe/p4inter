#!/bin/bash
# master の最新を v<Cargo.toml の version> としてリリースし、Homebrew tap の formula を更新する
#   ./scripts/release.sh            … タグを打って push し、tap を更新する
#   ./scripts/release.sh --dry-run  … 確認だけして、生成する formula を表示する（何も変更しない）
#
# 手順: version を上げる PR をマージ → master で このスクリプトを実行 → brew upgrade p4inter
set -euo pipefail
cd "$(dirname "$0")/.."

TAP_REPO="git@github.com:KustomApe/homebrew-tap.git"
TEMPLATE="packaging/homebrew/p4inter.rb"
DRY_RUN=false
[ "${1:-}" = "--dry-run" ] && DRY_RUN=true

fail() { echo "エラー: $*" >&2; exit 1; }

VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
TAG="v${VERSION}"
[ -n "$VERSION" ] || fail "Cargo.toml から version を読めませんでした"

[ "$(git rev-parse --abbrev-ref HEAD)" = master ] || fail "master ブランチで実行してください"
[ -z "$(git status --porcelain)" ] || fail "未コミットの変更があります"
git fetch -q origin master --tags
[ "$(git rev-parse HEAD)" = "$(git rev-parse origin/master)" ] || fail "master が origin/master と一致しません（git pull してください）"

if git rev-parse -q --verify "refs/tags/${TAG}" >/dev/null; then
  # 既にタグがある場合は、そのコミットで tap を合わせ直すだけにする
  REVISION="$(git rev-parse "${TAG}^{commit}")"
  NEW_TAG=false
  echo "==> ${TAG} は既にあります（${REVISION:0:7}）。tap だけ合わせます"
else
  REVISION="$(git rev-parse HEAD)"
  NEW_TAG=true
  echo "==> ${TAG} を ${REVISION:0:7} に作ります"
fi

FORMULA="$(sed -e "s/__VERSION__/${VERSION}/" -e "s/__REVISION__/${REVISION}/" "$TEMPLATE")"

if $DRY_RUN; then
  echo "==> （dry-run）生成する formula:"
  echo "$FORMULA"
  exit 0
fi

if $NEW_TAG; then
  echo "==> ビルド確認"
  OUT_DIR="$(mktemp -d)" ./scripts/build-app.sh >/dev/null
  git tag -a "$TAG" -m "P4inter ${VERSION}"
  git push -q origin "$TAG"
fi

echo "==> Homebrew tap を更新"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
git clone -q "$TAP_REPO" "$WORK/tap"
printf '%s\n' "$FORMULA" > "$WORK/tap/Formula/p4inter.rb"
if git -C "$WORK/tap" diff --quiet; then
  echo "tap は既に最新です"
else
  git -C "$WORK/tap" commit -q -am "p4inter ${VERSION} に更新"
  git -C "$WORK/tap" push -q
fi

echo "完了: brew update && brew upgrade p4inter で更新できます"
