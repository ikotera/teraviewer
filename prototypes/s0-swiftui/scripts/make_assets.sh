#!/bin/bash
# S0 の見本の素材を assets/generated/ に作る（git には入れない。.gitignore 参照）。
# 4K の JPEG・HEIC は sips で変換する。PDF は CoreGraphics（gen_assets.swift）で作る。
set -euo pipefail
cd "$(dirname "$0")/.."
OUT=assets/generated
mkdir -p "$OUT" build
# 本文（PDF 用）: 見本の章の XHTML からタグを除いた文字列
python3 -I -c '
import re,sys
s=open(sys.argv[1],encoding="utf-8").read()
s=re.sub(r"<rp>.*?</rp>|<rt>.*?</rt>","",s)
s=re.sub(r"</p>","\n",s); s=re.sub(r"<[^>]+>","",s)
open(sys.argv[2],"w",encoding="utf-8").write(s.strip())
' assets/book/text/rashomon.xhtml build/rashomon.txt
swiftc -O -swift-version 5 scripts/gen_assets.swift -o build/gen_assets
./build/gen_assets "$OUT" build/rashomon.txt
for i in 01 02 03 04 05 06; do
  n=$((10#$i))
  if (( n % 2 == 1 )); then
    sips -s format jpeg -s formatOptions 90 "$OUT/src_$i.png" --out "$OUT/page_$i.jpg" >/dev/null
  else
    sips -s format heic -s formatOptions 80 "$OUT/src_$i.png" --out "$OUT/page_$i.heic" >/dev/null
  fi
  rm "$OUT/src_$i.png"
done
ls -l "$OUT"
