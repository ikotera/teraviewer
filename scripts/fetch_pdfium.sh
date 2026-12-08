#!/bin/bash
# PDFium のビルド済みライブラリ（bblanchon/pdfium-binaries、BSD-3-Clause/Apache-2.0）を取ってくる（PLAN §8.9）。
#
#   scripts/fetch_pdfium.sh            # vendor/pdfium/ に置く（.gitignore で除いてある）
#   scripts/fetch_pdfium.sh <置き場所>  # 別の場所に置く（TERAVIEWER_PDFIUM でその lib/libpdfium.dylib を指す）
#
# 版は pdfium-render の `pdfium_latest`（0.9.7 では chromium/8179 の関数の定義）に合わせて固定し、
# 落とした tgz の SHA-256 を確かめてから展開する。版を上げるときは下の 3 つの値を同時に変える。
set -euo pipefail

cd "$(dirname "$0")/.."

PDFIUM_TAG="chromium/8179"
case "$(uname -s)-$(uname -m)" in
  Darwin-arm64)
    ASSET="pdfium-mac-arm64.tgz"
    SHA256="44b7c6f55dd33454d0909728bd0adf6c86a8e141b36f07a6b6f50e228e1dfb46"
    ;;
  Darwin-x86_64)
    ASSET="pdfium-mac-x64.tgz"
    SHA256="b29bbfe37efcad5b443fa3556c0485ec96fc1992d5b19d84df49d48fbed1d0d2"
    ;;
  *)
    echo "この OS・CPU の固定の値はまだ無い: $(uname -s)-$(uname -m) （scripts/fetch_pdfium.sh に足す）" >&2
    exit 1
    ;;
esac

dest=${1:-vendor/pdfium}
lib="$dest/lib/libpdfium.dylib"
stamp="$dest/.fetched"

if [[ -f "$lib" && -f "$stamp" && "$(cat "$stamp")" == "$PDFIUM_TAG $ASSET $SHA256" ]]; then
  echo "既にある: ${lib}（${PDFIUM_TAG}）"
  exit 0
fi

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
url="https://github.com/bblanchon/pdfium-binaries/releases/download/${PDFIUM_TAG}/${ASSET}"
echo "取得: $url"
curl -fsSL --retry 3 -o "$tmp/pdfium.tgz" "$url"

actual=$(shasum -a 256 "$tmp/pdfium.tgz" | awk '{print $1}')
if [[ "$actual" != "$SHA256" ]]; then
  echo "SHA-256 が合わない: 期待 ${SHA256}、実際 ${actual}" >&2
  exit 1
fi

# 展開は空の一時フォルダで行い、確かめてから置き換える
mkdir -p "$tmp/x"
tar -xzf "$tmp/pdfium.tgz" -C "$tmp/x"
if [[ ! -f "$tmp/x/lib/libpdfium.dylib" ]]; then
  echo "展開した中に lib/libpdfium.dylib が無い" >&2
  exit 1
fi
rm -rf "$dest"
mkdir -p "$(dirname "$dest")"
mv "$tmp/x" "$dest"
echo "$PDFIUM_TAG $ASSET $SHA256" >"$stamp"
echo "置いた: ${lib}（$(cat "$dest/VERSION" 2>/dev/null | tr '\n' ' ')）"
