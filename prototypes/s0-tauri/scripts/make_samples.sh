#!/bin/bash
# S0 の見本の素材を作る（EPUB・4K の JPEG と HEIC・PDF）。PDFium のライブラリも取ってくる。
# 使い方: scripts/make_samples.sh   （prototypes/s0-tauri で実行）
# 大きな素材（画像・PDFium）は .gitignore で除く。EPUB と元の本文は小さいので git に入れる。
set -euo pipefail
cd "$(dirname "$0")/.."
S=samples
mkdir -p "$S/source" "$S/images" vendor

# 1. 青空文庫「羅生門」（芥川龍之介、著作権消滅）。Shift_JIS → UTF-8
if [ ! -f "$S/source/rashomon.txt" ]; then
  tmp=$(mktemp -d)
  curl -sL -o "$tmp/r.zip" https://www.aozora.gr.jp/cards/000879/files/127_ruby_150.zip
  unzip -q -o "$tmp/r.zip" -d "$tmp/x"
  iconv -f SHIFT_JIS -t UTF-8 "$tmp/x/rashomon.txt" > "$S/source/rashomon.txt"
  rm -rf "$tmp"
fi

# 2. EPUB（縦書き・ルビ・右開き）
python3 -I scripts/make_epub.py "$S/source/rashomon.txt" "$S"

# 3. 画像（3840x2160 の JPEG を 12 枚）と PDF
swift scripts/make_media.swift "$S" 12 "$S/source/rashomon.txt"
# 4. HEIC（JPEG から sips で変換）
for f in "$S"/images/page*.jpg; do
  sips -s format heic "$f" --out "${f%.jpg}.heic" >/dev/null
done

# 5. PDFium のビルド済みライブラリ（bblanchon/pdfium-binaries、BSD/Apache）
if [ ! -f vendor/pdfium/lib/libpdfium.dylib ]; then
  tmp=$(mktemp -d)
  curl -sL -o "$tmp/p.tgz" https://github.com/bblanchon/pdfium-binaries/releases/latest/download/pdfium-mac-arm64.tgz
  mkdir -p vendor/pdfium && tar -xzf "$tmp/p.tgz" -C vendor/pdfium
  rm -rf "$tmp"
fi
# 6. pdf.js（比較用。npm install 済みの pdfjs-dist からフロントエンドへ写す）
if [ -d node_modules/pdfjs-dist ]; then
  mkdir -p src/vendor/pdfjs
  cp node_modules/pdfjs-dist/build/pdf.min.mjs node_modules/pdfjs-dist/build/pdf.worker.min.mjs src/vendor/pdfjs/
  rm -rf src/vendor/pdfjs/cmaps && cp -R node_modules/pdfjs-dist/cmaps src/vendor/pdfjs/cmaps
fi
ls -la "$S" "$S/images" | head -40
