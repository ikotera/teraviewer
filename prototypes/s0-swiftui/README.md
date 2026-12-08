# S0 試作: SwiftUI / AppKit ＋ Rust コア

teraviewer の S0（フロントエンドの比較）のための使い捨ての試作。結果と考察は [docs/s0/swiftui.md](../../docs/s0/swiftui.md)。

## 構成

| パス | 内容 |
|---|---|
| `rust/` | Rust の静的ライブラリ（素の C ABI。版の文字列とファイルの読み出し）。`include/tvbridge.h` は手書きのヘッダ |
| `rust-uniffi/` | 比較用: 同じ関数を UniFFI でつないだもの（`build.sh` でクリーンビルドの時間を測る） |
| `Sources/` | SwiftUI のアプリ（`--mode` で empty・epub・image・pdf を選ぶ） |
| `Resources/reader.js` | EPUB の縦書きのページ割り（WKWebView の defaultClient の世界で動く） |
| `assets/book/` | 見本の章（青空文庫「羅生門」を XHTML にしたもの）と CSS |
| `assets/generated/` | 4K の JPEG・HEIC と PDF（`scripts/make_assets.sh` で作る。git に入れない） |
| `scripts/` | ビルド・素材・計測・撮影・集計 |
| `results/` | 計測の生の値（`raw/*.jsonl`）と集計（`summary.json`） |

## 手順

```bash
scripts/make_assets.sh            # 見本の画像と PDF を作る（約 30 秒）
scripts/build.sh [--clean]        # cargo -j 4 → swiftc → build/S0SwiftUI.app（ad-hoc 署名）
scripts/try_mode.sh epub 10       # 1 つの画面を計測つきで 10 秒動かす
python3 -I scripts/shot.py epub 3 out.png   # 試作の窓だけを撮る（4 ページ目）
python3 -I scripts/measure.py --runs 5      # 5 画面 × 5 回の計測（約 13 分）
python3 -I scripts/measure_preview.py       # プレビューの比較（プレビューが起動中なら何もしない）
python3 -I scripts/summarize.py             # 集計
```

環境変数: `TERAVIEWER_MEASURE`（起動側の UNIX 時刻。あれば計測値を標準エラーに `TVM ...` で出す）、`TV_FLIP_AFTER`（最初の描画から自動めくりを始めるまでの秒）、`TV_FLIPS`、`TV_FLIP_INTERVAL_MS`、`TV_IMAGE_DECODE`（`fit`／`full`）、`TV_IMAGE_CACHE`、`TV_START_PAGE`。
