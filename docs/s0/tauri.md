# S0: Tauri 2 ＋ Rust コアの最小試作と計測

> 画像は公開しない方針（PLAN §9.1 Q19）でリポジトリ直下の `.private/docs/s0/`（assets-tauri/）に置いており、クローンした環境には無い。

- 計測日: 2026-12-09
- 試作: [prototypes/s0-tauri/](../../prototypes/s0-tauri/)（本体の Cargo ワークスペースには入れない独立したプロジェクト）
- 比較の基準: GPUI の値は knowledge-base の [[GPUIアプリの計測値（S0）]]（teraclaw の S0。2026-12-08、同じ M1・8 GB の Mac）
- SwiftUI 版は別の文書（[swiftui.md](swiftui.md)）

## 1. 要約

結論（AI の判断。数値は実測）:

- **メモリ（現在値）・無操作時の CPU・バイナリの大きさ・EPUB と PDF のページめくりは、§11.1 の仮の上限を満たした。** WebView（WKWebView）は本体のほかに WebContent・GPU・Networking の 3 つのプロセスを足すが、読書中の現在値の合計は 93〜149 MB（表示直後の中央値）、めくり 60 回の後で 140〜212 MB だった。
- **初回描画（0.5 秒以下）は満たさなかった。** 中央値は画面により 0.64〜1.78 秒（2 組の計測）、最も速い回で 0.52 秒。Tauri の初期化と WKWebView の作成・WebContent のプロセスの起動だけで約 0.35 秒かかり、空の窓でも 0.5 秒を安定して切れない（計測した Mac は他の作業で負荷平均 3〜62 の高負荷）。
- **4K の画像のめくりは方式で大きく変わった。** `<img>` 要素の素直な実装では 1 フレームに収まらない（JPEG 38 ms、HEIC 107 ms／回）。`createImageBitmap` で表示の大きさに縮小して canvas に描くと、めくったフレームは 1 ms だが、次の画像の先読み（復号）がメインスレッドを 100〜160 ms 止めた。**復号と縮小を Web Worker に移すと、めくり 1 ms・次のフレームまで 15 ms（p95 18 ms 以下）で、止まりも無くなった。** PDFium の方式（Rust 側で RGBA にして渡す）も 1 ms・15 ms だった。
- **画像を扱う画面はメモリのピークが大きい。** 4K の画像を 4 枚先読みする画面のピーク（phys_footprint_peak の合計）は 384〜460 MB で、読書中の上限 300 MB を一時的に超えた（4K の全体の復号が 1 枚 33 MB のため。推測）。

### 1.1 §11.1 の仮の上限との比較

| 項目 | 上限（仮） | Tauri 2（実測、5 回の中央値） | 判定 | GPUI（参考、teraclaw S0） |
|---|---|---|---|---|
| 無操作時の CPU | 10 秒で 0.1 秒未満 | 全画面・全回で 0.00〜0.08 秒（本体＋WebKit の 3 プロセスの合計） | 合格 | 0.00〜0.03 秒 |
| メモリ（空の窓） | ― | 70.9 MB（本体 26.3＋WebContent 27.9＋GPU 11.8＋Networking 6.4） | ― | 39 MB |
| メモリ（読書中） | 300 MB 以下 | 表示直後 92.8〜149.3 MB、めくり 60 回後 140.3〜212.1 MB（EPUB・PDFium・画像の方式 1 と 3）。ピークは画像の画面で 384〜460 MB | 現在値は合格、ピークは画像の画面で超過 | 一覧 59〜74 MB、流し込み 79〜94 MB |
| メモリ（ライブラリ 1,000 冊） | 200 MB 以下 | 未計測（S5 の範囲） | ― | 59〜74 MB（1,000 件の一覧） |
| 初回描画 | 0.5 秒以下 | 1 組目: 空 1.78 秒、EPUB 0.88、JPEG 0.71、HEIC 1.03、PDF 0.78。2 組目: 空 0.64、EPUB 0.64、JPEG 0.75、HEIC 0.89、PDF 0.75（最速の回は 0.52） | 不合格 | 224〜265 ms |
| ページめくり（先読み済み） | 1 フレーム（16 ms）以内 | EPUB 2 ms、PDF（PDFium）1 ms、画像は Worker で復号する方式 1 ms（次のフレームまで 15 ms）。`<img>` 方式は 38〜107 ms で不合格 | EPUB・PDF・画像（Worker 方式）は合格（§4.4） | （該当なし） |
| バイナリ | 30 MB 以下（PDFium を除く） | 7.8 MiB（pdf.js を同梱すると 9.1 MiB）。PDFium の dylib 7.2 MiB、.app 全体 15.0 MiB | 合格 | 23.4 MB |
| クリーンなリリースビルド | ― | 6 分 9 秒（230 クレート、`-j 4`、負荷平均 28〜39） | ― | 7 分 10 秒（409 クレート） |

## 2. 条件

| 項目 | 内容 |
|---|---|
| 機械 | MacBook Air（M1、メモリ 8 GB）、macOS 27.2.1、WebKit 22625.2.8 |
| 負荷 | 計測の直前の `uptime` の 1 分平均は 3〜62（同時に別のサブエージェントの SwiftUI 版のビルド・計測、ほかの Rust のビルドが走っていた）。回ごとの値（負荷を含む）は `prototypes/s0-tauri/measure/raw/*.json`、集計は `measure/summary.md` |
| 版 | Rust 1.96.0、Tauri 2.13.0（tauri-runtime-wry 2.13.0、wry 0.58.2、tao 0.38.0）、tauri-cli 2.13.0（npm）、pdfium-render 0.9.7、PDFium 160.0.8193（bblanchon/pdfium-binaries の mac-arm64）、pdf.js（pdfjs-dist）6.5.438、zip 3.0.0 |
| ビルド | `tauri build --bundles app`（リリース。ルートの Cargo.toml と同じ `lto = "thin"`、`codegen-units = 1`）。`CARGO_BUILD_JOBS=4`。.app は `codesign --force --deep --sign -` でアドホックに署名し直した（[[Tauriのアプリバンドルの署名]]） |
| 窓 | 1200×800 pt（Retina で 2400×1600 px）。前面に出さない（`open -g`、`activate_ignoring_other_apps(false)`、`focused(false)`） |
| 回数 | 画面ごとに 5 回。ビルド直後の最初の起動は外れ値（2.1〜5.7 秒）になるため、各ビルドで動作確認の起動を済ませ、さらに計測の前に空の窓で 1 回起動して捨てた（捨てた回は 1.70 秒と 2.15 秒） |

### 2.1 計測の方法

[[GPUIアプリの計測値（S0）]] の方法に合わせた。

- 起動: `scripts/measure.py` が `uptime` を記録し、起動直前の UNIX 時刻（ms）を `TERAVIEWER_MEASURE` で渡して `open -n -g -F --env ...` で起動する。**LaunchServices 経由にしたのは、端末から直接 exec すると WebKit の子プロセスの「責任プロセス」（`responsibility_get_pid_responsible_for_pid`）が起動した側になり、アプリの子として数えられないため**（直接 exec した試行では本体の 26 MB しか数えられなかった）。
- 初回描画: 画面の中身（EPUB のページ割り・画像の復号・PDF の描画）を終えた後、`requestAnimationFrame` の後に `MessageChannel` で 1 タスク待ち（＝そのフレームのメインスレッドの描画の後）、`performance.timeOrigin + performance.now()` と起動時刻の差を標準エラーに出す。内訳として Rust の `main`・`setup`・窓の作成・ページの読み込み開始・DOM の準備の時刻も出す。
- メモリ: 最初の描画の 3 秒後に `footprint -f bytes --noCategories -p <pid>` の phys_footprint を、本体と WebKit の子プロセス（WebContent・GPU・Networking）ごとに取り、合計した。ページめくりの後にもう一度取った。ピークは同じ出力の phys_footprint_peak。
- 無操作時の CPU: メモリの計測の直後から 10 秒間の `ps -o time=` の増分を、本体と WebKit の子プロセスごとに取って合計した。
- ページめくり: アプリ内のタイマーが、最初の描画の 17 秒後（無操作の計測が終わった後）から 300 ms ごとに 60 回めくる（合成のキー・マウスイベントは送らない）。めくりは `requestAnimationFrame` の中で行い、(1) めくりの JS の時間、(2) そのフレームの描画（style・layout・paint）が終わるまで、(3) 次の `requestAnimationFrame` が呼ばれるまで、を取った。[[描画計測のフレーム間隔とCPUの仕事]] の「仕事」と「間隔」を分ける考え方。タイマーの遅れ（[[高負荷時のタイマーの遅れ]]）は、めくりの回数を固定しているので量には効かない。
- 先読み（画像・PDF）: 前 1 枚・後ろ 2 枚（`TERAVIEWER_PREFETCH_BEHIND=1`、`AHEAD=2`）。EPUB は章全体を 1 つの文書として組むので先読みは無い。めくりの時点で先読みが終わっていなかった回（取りこぼし）も数えた（全画面で 0 回）。
- 終了: 各回の最後に SIGTERM で終了し、WebKit の子プロセスが残っていないことを確かめた（全回で残り 0）。

## 3. 作ったもの

| 画面（`TERAVIEWER_SCREEN`） | 仕組み |
|---|---|
| `empty` | 版の表示だけの空の窓 |
| `epub` | 見本の EPUB（青空文庫「羅生門」、著作権消滅。37 段落・ルビ 129 個）の章を、Rust のカスタム URL スキーム `tvbook://` が zip から読んで返す（展開してディスクに書かない、`..` を含むパスは拒否）。JS が XHTML を取得し、リンクを絶対 URL に直して `blob:` の iframe（`sandbox="allow-same-origin"`、スクリプトは実行しない）に入れる。`writing-mode: vertical-rl` の本文に CSS の段組み（`column-width` = ページの高さ）を当て、縦書きで上から下へ並ぶ段を 1 ページとして `translateY` でめくる。右開き（← で次、→ で前、左半分のクリックで次） |
| `jpeg`・`heic` | 3840×2160 の JPEG（各 2.4〜2.7 MB）・HEIC（各 1.4〜1.6 MB）12 枚を `tvfile://` で返し、`<img>` を重ねて今のページだけ見せる（方式 1）。先読みは `img.decode()` |
| `jpeg-bitmap`・`heic-bitmap` | 方式 2: `createImageBitmap` で表示の大きさ（2400×1350）に縮小して復号し、1 枚の canvas に `drawImage` |
| `jpeg-worker`・`heic-worker` | 方式 3: 方式 2 の復号と縮小を Web Worker で行い、ImageBitmap を転送する |
| `pdf` | PDFium（`pdfium-render`）を専用のスレッドで動かし、`tvpdf://` の要求ごとにページを canvas の画素数（1040×1472）で RGBA に描いて返す。JS は `ImageData` → `createImageBitmap` で先読みし、めくりは `drawImage` |
| `pdfjs` | 比較用: pdf.js 6.5 を WebView の中で動かす（解析は pdf.js の Worker、描画は canvas） |

- 見本の素材は `scripts/make_samples.sh` で作る（EPUB は `make_epub.py`、画像と PDF は `make_media.swift` の CoreGraphics・ImageIO・CoreText、HEIC は `sips`）。大きな素材と PDFium・pdf.js は `.gitignore` で除いた。
- 書くのは標準エラーへの計測の行だけで、本のファイルは読み取り専用で開く。

## 4. 結果の詳細

### 4.1 メモリ（MB、5 回の中央値）

| 画面 | 表示直後の合計 | 内訳（本体 / WebContent / GPU / Networking） | めくり 60 回後の合計 | ピークの合計（中央値 / 最大） | WebContent のピーク（中央値 / 最大） |
|---|---|---|---|---|---|
| empty | 70.9 | 26.3 / 27.9 / 11.8 / 6.4 | ― | 82.4 / 83.6 | 28.8 / 30.1 |
| epub | 130.4 | 26.4 / 85.0 / 13.1 / 6.1 | 141.0 | 199.3 / 237.7 | 135.7 / 171.8 |
| jpeg（方式 1） | 99.3 | 34.1 / 47.0 / 12.1 / 6.4 | 158.4 | 409.4 / 429.0 | 339.8 / 360.6 |
| heic（方式 1） | 92.8 | 31.8 / 43.8 / 10.8 / 5.9 | 140.3 | 423.1 / 427.9 | 361.9 / 365.4 |
| jpeg-bitmap（方式 2） | 202.1 | 31.4 / 55.1 / 108.5 / 6.8 | 280.2 | 455.3 / 460.0 | 226.4 / 228.7 |
| heic-bitmap（方式 2） | 200.9 | 32.2 / 56.4 / 108.6 / 6.8 | 268.9 | 429.0 / 443.0 | 212.0 / 227.0 |
| jpeg-worker（方式 3） | 149.3 | 36.5 / 94.5 / 12.4 / 5.9 | 210.6 | 390.7 / 395.9 | 212.6 / 217.4 |
| heic-worker（方式 3） | 147.0 | 32.8 / 95.7 / 12.4 / 6.0 | 212.1 | 384.3 / 390.7 | 216.5 / 223.7 |
| pdf（PDFium） | 121.9 | 47.7 / 57.6 / 11.2 / 5.9 | 147.7 | 196.4 / 197.9 | 106.3 / 107.0 |
| pdfjs | 147.3 | 28.2 / 96.1 / 14.8 / 6.4 | 184.6 | 244.6 / 247.9 | 175.7 / 179.9 |

- WebView の分（WebContent＋GPU＋Networking）は空の窓で約 46 MB。GPUI の空の窓（39 MB）に比べ、Tauri の空の窓は約 1.8 倍。
- EPUB の WebContent（85 MB）は日本語のフォント（ヒラギノ明朝）と縦書きの組版の分と推測する（未確認）。
- 方式 2（メインスレッドの ImageBitmap）は、縮小済みの画像を GPU プロセスに持つため GPU が 108 MB に増えた（2400×1350×4 バイト ≈ 13 MB／枚 × 先読み 4 枚＋作業用、推測）。方式 3（Worker）では同じ分が WebContent（約 95 MB）に載った。
- 画像の画面のピーク（384〜460 MB）は、4K の画像を全体で復号した瞬間（33 MB／枚）が重なった分と推測する。S6 では、縮小しながら復号する（ImageIO の `kCGImageSourceThumbnailMaxPixelSize` 等を Rust 側で使う）設計が要る。

### 4.2 初回描画（ms、5 回の中央値と範囲）

| 画面 | Rust の main | DOM の準備 | 中身の準備 | 初回描画 |
|---|---|---|---|---|
| empty | 193 | 1,663 | 1,663 | 1,784（517〜4,950） |
| epub | 159 | 841 | 876 | 883（636〜2,314） |
| jpeg | 118 | 591 | 680 | 712（658〜1,882） |
| heic | 115 | 666 | 926 | 1,026（802〜2,085） |
| jpeg-bitmap | 202 | 2,218 | 2,370 | 2,379（696〜2,733） |
| heic-bitmap | 148 | 919 | 1,163 | 1,164（872〜3,084） |
| jpeg-worker | 127 | 580 | 738 | 738（693〜811） |
| heic-worker | 133 | 595 | 821 | 822（725〜950） |
| pdf | 114 | 557 | 772 | 775（646〜2,035） |
| pdfjs | 157 | 1,785 | 2,114 | 2,210（838〜2,530） |

2 組目（めくりを省き、初回描画・メモリ・CPU だけを 5 回。Worker を足した後のビルド、負荷平均 11〜55）: 空 638 ms（575〜730）、EPUB 638（623〜1,212）、JPEG 748（681〜1,564）、HEIC 886（826〜2,013）、PDF 754（730〜913）。メモリは 1 組目とほぼ同じ（空 72.0 MB、EPUB 133.0、JPEG 101.1、HEIC 96.0、PDF 133.5）。

- 速かった回（負荷平均 10 前後）の内訳の例（空の窓、517 ms）: `open` から Rust の main まで 104 ms → Tauri の setup 259 ms → 窓（WKWebView）の作成 378 ms → ページの読み込み開始 448 ms → DOM の準備 454 ms → 初回描画 517 ms。**main から読み込み開始までの約 350 ms は、Tauri の初期化と WKWebView・WebContent のプロセスの起動の分**で、アプリの中身では減らせない。
- 中身の準備の分（DOM の準備から中身の準備まで、中央値と範囲）: EPUB（章の取得・ページ割り・フォント）96 ms（35〜208）、JPEG の最初の 1 枚の復号 160 ms（57〜249）、HEIC 196 ms（144〜380）、PDFium 159 ms（99〜313。うち dylib の読み込みと文書の読み込み 8〜14 ms、最初のページの描画と受け渡し 25〜68 ms）、pdf.js 286 ms（254〜339。モジュールの読み込み 85 ms、文書 152 ms、最初のページ 122 ms）。
- 値のばらつき（517〜4,950 ms）は主に負荷による。1 組目の中央値の差（例: 空 1,784 と JPEG 712）は画面の違いより、その時点の負荷の違いが大きい（2 組目では空 638 と JPEG 748）。
- ビルド直後の最初の起動は 2.1〜5.7 秒かかった（Gatekeeper による新しい実行ファイルの検査と推測。未確認）。

### 4.3 無操作時の CPU（10 秒間、秒）

全画面・全回で合計 0.00〜0.08 秒（中央値 0.00〜0.05）。本体・WebContent・GPU・Networking のいずれも 0.0x 秒で、WebView を持つことによる待機中の CPU の増加は見られなかった。時計の表示（R-025）を入れたときの値は未計測。

### 4.4 ページめくり（60 回 × 5 回 = 300 回）

| 画面 | めくったフレームの描画完了 ms（中央値 / p95 の最大 / 最大） | 16.7 ms 超 | 次の rAF まで ms（中央値 / p95 の最大） | 25 ms 超の間隔 | 先読みの取りこぼし |
|---|---|---|---|---|---|
| epub | 2 / 8 / 80 | 3/300 | 15 / 32 | 13/300 | 0/300 |
| jpeg（方式 1 `<img>`） | 38 / 56 / 73 | 300/300 | 48 / 81 | 300/300 | 0/300 |
| heic（方式 1 `<img>`） | 107 / 132 / 191 | 300/300 | 131 / 150 | 300/300 | 0/300 |
| jpeg-bitmap（方式 2） | 1 / 4 / 39 | 2/300 | 109 / 156 | 300/300 | 0/300 |
| heic-bitmap（方式 2） | 1 / 3 / 5 | 0/300 | 164 / 209 | 300/300 | 0/300 |
| jpeg-worker（方式 3） | 1 / 3 / 5 | 0/300 | 15 / 18 | 2/300 | 0/300 |
| heic-worker（方式 3） | 1 / 2 / 7 | 0/300 | 15 / 17 | 3/300 | 0/300 |
| pdf（PDFium） | 1 / 6 / 38 | 2/300 | 15 / 36 | 10/300 | 0/300 |
| pdfjs | 1 / 5 / 41 | 2/300 | 31 / 51 | 19/300 | 0/300 |

読み方:

- 「描画完了」は、めくった `requestAnimationFrame` の中から、そのフレームのメインスレッドの描画が終わるまで。16.7 ms 以内なら、めくりは次の表示に間に合う。GPU・WindowServer の分は含まない。
- 「次の rAF まで」は、めくりから次のフレームの `requestAnimationFrame` が呼ばれるまで。60 Hz で止まりが無ければ約 16.7 ms になる。これが大きいのは、めくりの後にメインスレッドが止まった（先読みの復号など）ことを示す。
- EPUB と PDFium は両方とも小さく、**先読み済みのめくりは 1 フレームに収まる**。
- 方式 1（`<img>`）は、`img.decode()` で先読みしても、めくったフレームで 4K の画像の描画に 38〜107 ms かかった。WebKit が非表示（`visibility: hidden`）の画像の復号結果を保たないか、表示の大きさへの縮小を描画時に行うためと推測する（未確認）。
- 方式 2（`createImageBitmap`）は、めくったフレームは 1 ms だが、直後に始まる次の画像の先読みの復号で、メインスレッドが 100〜160 ms 止まった（WKWebView の `createImageBitmap(Blob)` はメインスレッドで復号すると推測。未確認）。
- 方式 3（Web Worker で `createImageBitmap`）は、めくったフレームが 1 ms、次のフレームまで 15 ms（p95 18 ms 以下）で、先読みの復号がメインスレッドを止めなかった。WebView の中だけで画像のめくりを 1 フレームに収める方法はある、と言える。ただし方式 3 の計測時の負荷平均は 3〜23 で、方式 2（8〜62）より低かった。
- PDFium の 1 ページの描画（1040×1472 px、Rust 側）は中央値 16.4 ms（7.4〜64.7、320 回）。
- pdf.js は、めくったフレームは 1 ms だが、先読みのページの描画（canvas への描画はメインスレッド。1 ページ中央値 32 ms、20〜172 ms）が走るため、次のフレームが 31 ms（中央値）に延びた。
- rAF の間隔（タイムスタンプの差）は EPUB・PDF で中央値 15 ms と、60 Hz の 16.7 ms より短く出た。WebKit の rAF のタイムスタンプの定義によるものと推測し、判定には使っていない。

### 4.5 大きさとビルドの時間

| 項目 | 値 |
|---|---|
| 実行ファイル（.app の中、pdf.js なし） | 8,126,512 バイト（7.8 MiB）。`strip -x` で 6.7 MiB |
| 実行ファイル（pdf.js 6.5 と cMap を同梱） | 9,571,104 バイト（9.1 MiB）。フロントエンドの資源は実行ファイルに埋め込まれる |
| PDFium の dylib（`Contents/Frameworks/libpdfium.dylib`） | 7,537,344 バイト（7.2 MiB） |
| .app 全体（pdf.js なし／あり） | 15.0 MiB／16.4 MiB（`du -sk`）。zip にすると 6.0 MiB（pdf.js なし） |
| クリーンなリリースビルド | 6 分 9 秒（`cargo clean` の後の `tauri build --bundles app`、230 クレート、`-j 4`、開始時の負荷平均 39、終了時 29） |
| アプリだけの作り直し | 2 分 6 秒〜6 分 56 秒（thin LTO と `codegen-units = 1` のため、main.rs やフロントエンドの 1 行の変更でもリンクに数分かかる。負荷による差が大きい） |

## 5. 縦書き・ルビ・ページ割りの確認

自分の窓だけを `screencapture -l <窓の番号>` で撮った（窓の番号は `scripts/winid.swift` で PID から引いた）。

| 画像 | 確かめたこと |
|---|---|
| [epub-p1.png](../../.private/docs/s0/assets-tauri/epub-p1.png) | 1/5 ページ。縦書きで右から左へ行が進み、見出し「羅生門」と著者名、ルビ（げにん・らしょうもん・きりぎりす等）が親文字の右に出る。行の途中で切れた字・はみ出しは無い |
| [epub-p2.png](../../.private/docs/s0/assets-tauri/epub-p2.png) | 2/5 ページ。1 ページ目の最後の行「…選んでいれば、」に続き「築土（ついじ）の下か、」から始まる。ページの境目で行が欠けたり重なったりしていない |
| [epub-p5.png](../../.private/docs/s0/assets-tauri/epub-p5.png) | 5/5 ページ（最後）。本文の末尾「（大正四年九月）」と、見本に付けた底本の注記で終わる |
| [heic-p1.jpg](../../.private/docs/s0/assets-tauri/heic-p1.jpg) | 4K の HEIC が WKWebView の `<img>` で表示される（縮小して JPEG で保存） |
| [pdf-p1.png](../../.private/docs/s0/assets-tauri/pdf-p1.png) | PDFium で Rust 側で描いた PDF の 1 ページ目（日本語の本文とベクターの曲線）。pdf.js でも同じ見た目になった |

- `writing-mode: vertical-rl` と CSS の段組みによるページ割りは、WKWebView で崩れなかった（§6 の未検証事項の 1 行目は、この見本の範囲では「問題なし」）。ただし、確かめたのは 1 章・画像なし・1 種類の窓の大きさだけ。縦中横・圏点・画像・注釈・窓の大きさの変更・フォントの大きさの変更は未確認。
- ページ割りの計算は `body.scrollHeight` から段の数を出すだけの簡易なもの（EPUB の CFI での位置の保持はしていない）。

## 6. 試作で分かったこと（S1 以降への申し送り）

- **画像は `<img>` で表示しない。** 先読み済みのめくりを 1 フレームに収め、メインスレッドも止めなかったのは、(a) Web Worker で復号・縮小して ImageBitmap を渡す方式と、(b) Rust 側で画素にして渡す方式（PDFium で実測）の 2 つ。どちらも 4K の全体を復号する間のピーク（384〜460 MB）が残る。S6 では、Rust（macOS は ImageIO のサムネイル生成、他 OS は `image` クレート＋libheif）で表示の大きさに縮小しながら復号し、RGBA で渡す方式を第一候補にする（AI の推奨。ピークを下げられ、Chromium 系の WebView が HEIC を表示できない問題（§7）も同時に消える）。(b) の画像版は未計測。
- PDF は PDFium の方式でめくり 1 ms・メモリ 122〜148 MB。pdf.js も動くが、メインスレッドでの描画のため先読み中にフレームが延び（31 ms）、WebContent が 96 MB と重く、最初のページまでも約 130 ms 遅い。PDFium を第一候補にする（AI の推奨）。PDFium の dylib（7.2 MiB）は .app の大きさをほぼ倍にする。
- `pdfium-render` の `set_maximum_width/height` は縮小しかしない。既定の大きさは 72 dpi（A4 で 595×842 px）なので、`set_target_width` で倍率を自分で決める（試作で一度ぼやけた PDF を出した）。
- tao（Tauri の窓の層）は既定で起動時に前面へ割り込む（`activateIgnoringOtherApps(true)`）。利用者の操作を奪わないよう、計測・自動テストでは `Builder::activate_ignoring_other_apps(false)` と `open -g` を使った。
- WebKit の子プロセスのメモリを数えるには、LaunchServices（`open`）で起動し、`responsibility_get_pid_responsible_for_pid` で本体に属するプロセスを選ぶ（直接 exec すると数えられない）。
- カスタム URL スキーム（`tvbook://`・`tvfile://`・`tvpdf://`）は、ページ・iframe（`blob:`）・Web Worker の `fetch` のいずれからも使えた。CSP（`connect-src` 等）で本の中のスクリプトと外部の資源を止める形（PLAN §5）にそのままつながる。

## 7. iOS・Android・Windows・Linux へ同じ仕組みで出せるか

確度の区分: **実測**＝この試作で確かめた、**資料**＝公式の文書・配布元の記載、**推測**＝資料からの AI の推測。

| OS | WebView | Tauri 2 の対応 | 縦書き・ルビ・段組み | HEIC | PDFium | カスタム URL スキーム |
|---|---|---|---|---|---|---|
| macOS | WKWebView（WebKit） | 対応（**実測**） | 動作（**実測**） | `<img>` で表示（**実測**） | mac-arm64 の dylib を .app の Frameworks に同梱（**実測**） | `tvbook://localhost/...`（**実測**） |
| iOS | WKWebView（WebKit） | `tauri ios dev/build` で対応。Xcode が要る（**資料**: Tauri の Prerequisites・Develop） | macOS と同じ WebKit なので動く見込み（**推測**） | Safari は HEIC に対応（**資料**: caniuse の概要）。WKWebView でも動く見込み（**推測**） | ios-device-arm64 のビルド済みが配布されている（**資料**: pdfium-binaries の README）。dylib を Framework として埋め込む手順が要る（**推測**） | macOS と同じ `<scheme>://localhost`（**資料**: Tauri の API 文書） |
| Android | Android System WebView（Chromium。端末の更新で版が変わる） | `tauri android dev/build` で対応。Android Studio・NDK が要る（**資料**） | Chromium は `writing-mode`・ルビ・段組みに対応（**推測**）。段組みでのページ割りの細部は WebKit と違いうるため要確認 | Chromium は `<img>` で HEIC を表示しない（**資料**: caniuse。Chrome 系は非対応）→ Rust 側で復号が要る | android-arm64 等の .so が配布されている（**資料**） | `http://<scheme>.localhost/...` に変わる（**資料**: Tauri の API 文書）。JS の URL を OS で切り替える必要 |
| Windows | WebView2（Edge＝Chromium。Windows 11 は標準搭載） | 対応（**資料**: Tauri の Webview Versions） | Android と同じく Chromium（**推測**） | 同上。非対応（**資料**）→ Rust 側（libheif、または WIC＋HEIF 拡張）で復号 | win-x64・win-arm64 の dll（**資料**） | `http://<scheme>.localhost/...`（**資料**） |
| Linux | WebKitGTK（webkit2gtk-4.1。ディストリの版に依存） | 対応（**資料**: Prerequisites） | WebKit なので動く見込み。ただし版が古いと差が出うる（**推測**） | WebKitGTK の `<img>` が HEIC を表示するかは不明（**推測**: 表示しない前提で Rust 側の復号を用意する） | linux-x64・arm64 の .so（**資料**） | `<scheme>://localhost`（**資料**） |

見込み（AI の判断）: 画面の作り（HTML・CSS・JS）、ページ割りの JS、Rust のコア（EPUB・PDF・画像の読み出し、PDFium）は 5 つの OS で共通に使える。OS ごとに分かれるのは (1) カスタム URL スキームの URL の形（Windows・Android）、(2) HEIC の復号（WebView に任せられるのは Apple の OS だけ）、(3) PDFium のライブラリの同梱の仕方、(4) Chromium と WebKit の縦書きのページ割りの差の確認、の 4 点。画像の復号を S6 で Rust 側に寄せれば (2) は消える。iOS・Android での実機の動作・メモリ・初回描画は**未確認**。

参照した資料: Tauri の「Webview Versions」（v2.tauri.app/reference/webview-versions/）、「Prerequisites」（v2.tauri.app/start/prerequisites/）、「Develop」（v2.tauri.app/develop/）、`tauri::Builder::register_uri_scheme_protocol` の API 文書（tauri 2.13.0 のソースのコメント）、bblanchon/pdfium-binaries の README、pdfium-render 0.9.7 の README、caniuse「HEIF/HEIC image format」。

## 8. 確かめられなかったこと・推測の箇所

- 低負荷の Mac での値。計測中の負荷平均は 3〜62 で、初回描画は特に負荷で大きく変わった。空いた Mac で再計測すれば、初回描画の中央値は 0.5〜0.6 秒台になる見込み（最速の回からの推測）で、0.5 秒の上限を安定して切れるかは不明。
- 前面の窓でのフレームの間隔（窓は前面に出さずに計測した）。
- 参照アプリ（ブック・プレビュー）の同じ条件の値（この作業ではブックを起動しない指示のため測っていない）。
- ライブラリ（表紙 1,000 冊）のメモリ、本を開く時間（1 GB の画像の zip）、長時間のメモリの増え方、時計の表示中の CPU。
- 方式 1 の画像の描画が遅い理由、方式 2 の復号がメインスレッドで走る理由（どちらも WebKit の内部の推測）。
- 縦書きの見本は 1 章・画像なし。縦中横・圏点・割注・画像・脚注・フォントの埋め込み・窓の大きさの変更でのページ割りの崩れは未確認。
- iOS・Android・Windows・Linux での動作はすべて資料と推測（§7）。
- 計測に使ったアプリの版: 1 組目（方式 1・PDFium・EPUB・空の窓）は pdf.js を入れる前のビルド、方式 2・pdf.js は入れた後のビルド、方式 3 と 2 組目はさらに Worker を足した後のビルド（Rust のコードは tvfile で PDF を返す 1 行を除き同じ。差はフロントエンドの資源）。
- 画像の方式 (b)（Rust 側で JPEG・HEIC を復号して RGBA で渡す）は作っていない。PDFium の結果からの類推。

## 9. 再現の手順

```bash
cd prototypes/s0-tauri
npm install                       # tauri-cli 2.13.0 と pdfjs-dist 6.5.438
scripts/make_samples.sh           # 見本（EPUB・画像・PDF）、PDFium、pdf.js
CARGO_BUILD_JOBS=4 npx tauri build --bundles app
APP=src-tauri/target/release/bundle/macos/teraviewer-s0-tauri.app
codesign --force --deep --sign - "$APP"
B="$PWD/$APP/Contents/MacOS/tv-s0-tauri"
python3 -I scripts/measure.py --bin "$B" --runs 1 --screens empty --out measure/raw/warmup.json   # 捨てる 1 回
python3 -I scripts/measure.py --bin "$B" --runs 5 --out measure/raw/result.json
python3 -I scripts/measure.py --bin "$B" --runs 5 --screens jpeg-bitmap,heic-bitmap,jpeg-worker,heic-worker,pdfjs --out measure/raw/result2.json
python3 -I scripts/summarize.py measure/raw/result.json measure/raw/result2.json
# 画面の確認（自分の窓だけを撮る）
swiftc -O scripts/winid.swift -o /tmp/winid
python3 -I scripts/shot.py --bin "$B" --winid /tmp/winid --screen epub --page 1 --out epub-p2.png
```
