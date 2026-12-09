# teraviewer 流用元と実装メモ（PLAN §8.6）

PLAN.md から移した（2026-12-09、PLAN.md が 60 KB を超えたため。workflow.md の E）。今後の追記もこのファイルに行う。

| 対象 | 流用元・方針 |
|---|---|
| zip | **採用（S1）** `zip` 9.9.0（MIT）。`default-features = false` に `deflate-flate2-zlib-rs`（Deflate の読み書き。flate2＋zlib-rs、純 Rust）だけを足した。理由: 漫画の zip は無圧縮か Deflate がほとんどで、AES・bzip2・LZMA・zstd 等の既定の機能は要らない。中央ディレクトリと必要な項目だけを `Read + Seek` で読むので、1 GB の zip も 2 ms で開ける（§11.2） |
| rar | **採用（S1）** `unrar` 0.5.8。クレート（`unrar`・`unrar_sys`）は MIT OR Apache-2.0。同梱の unRAR の C++ のソースは unRAR の独自ライセンス（`unrar_sys/vendor/unrar/license.txt`）: RAR 互換の圧縮ソフトの開発・RAR の圧縮方式の再現に使わない限り、どのソフトにも無償で組み込め、配布もできる。改変したソースを配布するときはその段落を含める。個人用の閲覧ソフトの用途は問題ない（AI の解釈）。ビルドは `cc` で C++ を Xcode の clang でコンパイルし、追加の設定は不要だった（初回のリリースビルドで約 30 秒）。制約: unRAR はファイルのパスでしか開けない（`Read + Seek` を渡せない）ので、rar は実体のパスがある保管場所でだけ開ける。また先頭から順にたどる仕組みなので、ページを読むたびに開き直して目的の項目まで進む（solid 書庫では前の項目の展開も要る。未計測） |
| EPUB の解析 | **採用（S2）** 自作＋`quick-xml` 0.42.0（MIT、`default-features = false`。依存は memchr だけで、memchr は S1 で既に入っていた）。理由: ストリーム型で DTD の実体・外部実体を展開せず（XXE・billion laughs の対策が要らない）、木を作る・作らないを自分で選べる（本文の抽出は木を作らずに流す）。`roxmltree` は DTD を既定で拒み（`<!DOCTYPE html>` の付いた XHTML が読めない）、許すと DTD の実体を展開するので採らなかった。`epub` クレート等は、nav・page-list・rendition・難読化フォント・寛容な HTML の読み取りを揃えたものが無く、使わなかった。壊れた HTML は自前の寛容な字句解析（`epub::markup`）で読む（HTML5 の解析器 `html5ever` は依存が大きく見送った） |
| SHA-1 | **採用（S2）** `sha1` 0.11.0（RustCrypto、MIT/Apache-2.0、`default-features = false`）。IDPF 方式の難読化フォントの鍵を作るためだけ。新たに入ったのは digest・block-buffer・crypto-common・hybrid-array・typenum・cpufeatures 等（いずれも RustCrypto の小さなクレート） |
| EPUB のページ割り | **自作（S7）** CSS の段組み（ui/epub.js・ui/epub-core.js、約 95 KB）。foliate-js（MIT、2026-05-01 の版）をスクラッチで試したが採らなかった。理由: めくりが 1 回約 102 ms（paginator.js がアニメーションなしでも `wait(100)` で待つ）で目標の 16 ms に届かない（自作は DOM の差し替えまで中央値 1 ms）。見開き（縦書きは 1 つの iframe で 2 ページを左右に並べられない）・EPUB CFI・S2 の検索の位置から DOM への変換はどのみち自前で要る。スクリプトのある本は扱わない前提（README）で、CSP と無害化は自前で要る。paginator.js は読んで参考にしただけで、コードは取り込んでいない（docs/steps/S7.md） |
| PDF | **採用（S3）** `pdfium-render` 0.9.7（MIT/Apache-2.0。`=0.9.7` に固定、`default-features = false` に `pdfium_latest`・`thread_safe`）＋ PDFium のビルド済みライブラリ（bblanchon/pdfium-binaries の chromium/8179、BSD-3-Clause/Apache-2.0。`pdfium_latest` の関数の定義と同じ版）。ライブラリは実行時に読み込む（`libloading`）。`image` の機能は使わない（描画の結果は RGBA のバイト列で受ける）。`thread_safe` は関数ごとにロックを取るが、外すと 0.9.7 は `FPDF_InitLibrary` を呼ばずに落ちる（§12）。MuPDF は AGPL のため使わない。PDFKit は Apple の OS だけなので採らない（§1.3） |
| 画像 | **採用（S1）** `image` 0.25.10（MIT/Apache-2.0）。`default-features = false` に `png`・`gif`・`bmp`・`tiff`・`webp`（いずれも純 Rust）。rayon と、使わない形式（AVIF・EXR・QOI 等）を外した。JPEG は `jpeg-decoder` 0.3.2（MIT/Apache-2.0、`default-features = false` で rayon なし）: DCT の縮小（1/2・1/4・1/8）で復号できるため（`image` 0.25 の JPEG は zune-jpeg で、縮小しながらの復号を持たない）。jpeg-decoder は保守のみの状態（新機能は入らない）だが、JPEG の仕様は変わらないので受け入れる。HEIC・AVIF は判定と寸法（ISOBMFF の `ispe`・`irot` を自前で読む）だけで、復号は tv-mac の ImageIO に回す |
| Unicode の正規化 | **採用（S1）** `unicode-normalization` 0.1.26（MIT/Apache-2.0）。名前を NFC にしてから比べる |
| 自然順の並べ替え | 自作（`tv_core::natord`。数字を数として比べ、全角の数字も数とみなし、NFC に正規化してから比べる） |
| テストの素材 | `jpeg-encoder` 0.7.1（MIT/Apache-2.0）。dev-dependencies だけ（製品のバイナリには入らない）。JPEG の素材をテストの中で作る。S4 で通常の依存に移した（下の「表紙」） |
| ライブラリ・読書の記録 | **採用（S4）** `rusqlite` 0.43.0（MIT。`default-features = false` に `bundled`）。理由: §9.1 Q6 の SQLite。`bundled` で SQLite 本体（`libsqlite3-sys` 0.40.0 が同梱する C のソース。パブリック ドメイン）を一緒にビルドし、OS の SQLite の版に左右されないようにした（iOS・Windows・Android でも同じ版）。既定の機能の `cache`（hashlink。文の使い回し）と `ffi-sqlite-wasm-rs`（wasm 用）は外した。新たに入ったのは rusqlite・libsqlite3-sys・fallible-iterator・fallible-streaming-iterator・smallvec |
| JSON | **採用（S4）** `serde` 1.0.229（`derive`）・`serde_json` 1.0.157（MIT/Apache-2.0）。理由: 同期ファイル（§4.3）と、ライブラリに入れる記録の値（位置・設定・ハイライトは JSON の文字列で列に入れ、項目を足してもスキーマを変えずに済むようにした）。同期ファイルは `serde_json::Value` で受けてから記録ごとに読む（1 件の壊れで全体を捨てない）。新たに入ったのは serde・serde_core・serde_derive（とその syn 3）・serde_json・itoa・zmij（浮動小数点数の書き出し） |
| 書籍 ID のハッシュ | **採用（S4）** `sha2` 0.11.3（RustCrypto、MIT/Apache-2.0、`default-features = false`）。S2 の `sha1` と同じ digest 0.11 を共有するので、増えたのは sha2 だけ。暗号の強さは要らないが、衝突しにくく、全 OS で同じ値になり、速い（1 冊 128 KiB で 0.1 ms 未満の見込み。推測） |
| GUI | **採用（S5）** `tauri` 2.13.0（MIT/Apache-2.0。`custom-protocol` で ui/ を実行ファイルに埋め込み、開発用のサーバーを使わない）＋ `tauri-build` 2.8.0。tauri-cli・npm は使わず、`.app` は `scripts/bundle.sh` で組み立てる（Info.plist の版は Cargo.toml から）。S0 の試作と同じ 2.13 系 |
| フォルダの選択画面 | **採用（S5）** `tauri-plugin-dialog` 2.9.0（MIT/Apache-2.0。中で `rfd` 0.18 が NSOpenPanel を開く）。Rust 側からだけ呼び、画面の JS には API の権限を与えない。tauri-plugin-fs 2.8.0 も一緒に入る（使っていない） |
| 画像の復号（macOS） | **採用（S6）** ImageIO（`objc2-image-io` 0.3.2 と、Tauri が既に使う `objc2-core-graphics`・`objc2-core-foundation` 0.3.2。MIT/Apache-2.0/Zlib）を新しいクレート tv-mac で使う。`CGImageSourceCreateThumbnailAtIndex` で縮小しながら復号（向きを当て、sRGB に変換）。HEIC・AVIF のほか、macOS では JPEG 等も先に使う（4K の JPEG → 828×1472 が 30.9 ms、jpeg-decoder は 83.7 ms。読書中のアプリの本体のメモリも約 140 → 60 MB）。失敗したら tv-core で読む |
| OS のフォントの一覧（macOS） | **採用（S8a）** Core Text（`objc2-core-text` 0.3.2。MIT/Apache-2.0/Zlib。wry が既に引いている版で、Cargo.lock には tv-mac の依存の 1 行が増えただけ）。`CTFontManagerCopyAvailableFontFamilyNames` と、日本語の字形の有無（`CTFontGetGlyphsForCharacters`）。他 OS は空の一覧 |
| 画面へのページの画像の渡し方 | **採用（S6）** カスタム URL スキーム `tvpage` で無圧縮の RGBA（16 バイトの見出し）を返し、画面は `ImageData` → `createImageBitmap` → canvas。BMP・PNG・JPEG と比べて画面の復号が最も短い（1 ms 対 4〜6 ms）。PNG（`image` の速い圧縮）は圧縮がほとんど効かず、アプリのメモリが 438 MB に増えた（docs/steps/S6.md） |
| 表紙 | **採用（S4）** サムネイルの書き出しに `jpeg-encoder` 0.7.1（依存なし、純 Rust）を通常の依存に移した。PNG（`image` の png）より 1 枚が小さい（長い辺 512 px で平均 33 KB。§11.2）。`image` の jpeg の機能（zune-jpeg）は足していない。縮小は `image::imageops::resize`（三角フィルター） |

依存を足した影響（S1）: tv-core の通常の依存は 56 クレート（tv-core を含む）。`tv`（tv-cli のリリースビルド）は 427,376 バイト（v0.2.0）→ 2,404,640 バイト（v0.3.0、2.3 MiB）。§11.1 のバイナリの上限（30 MB）の中。

依存を足した影響（S2）: `quick-xml`・`sha1` で tv-core の通常の依存は 56 → 64 クレート（`cargo tree -e normal` の重複を除いた数。tv-core を含む）。`tv` は 2,404,640 バイト（v0.3.0）→ 2,715,840 バイト（v0.4.0、2.6 MiB。EPUB の解析・CLI の追加を含めて +311 KB）。

依存を足した影響（S4）: tv-core の通常の依存は 64 → 78 クレート（`cargo tree -e normal -p tv-core` の重複を除いた数。足したのは fallible-iterator・fallible-streaming-iterator・itoa・jpeg-encoder・libsqlite3-sys・rusqlite・serde・serde_core・serde_derive・serde_json・sha2・smallvec・syn 3・zmij）。tv-pdf は 77 → 91。`tv`（リリース）は 4,222,704 バイト（v0.5.0）→ 6,823,776 バイト（v0.6.0、6.5 MiB。+2.6 MB）。内訳は測っていないが、大半は同梱の SQLite と推測（serde_json・ライブラリ・CLI を含む）。§11.1 の上限（30 MB）の中。`libsqlite3-sys` の C のビルドで、リリースの作り直し（`tv` まで、`-j 4`）は 41 秒だった。

依存を足した影響（S5）: tv-app の通常の依存は 258 クレート（`cargo tree -e normal -p tv-app` の重複を除いた数。tv-core・tv-pdf の 91 を含む）。Cargo.lock に 317 項目が増えた（他 OS 用を含む。既存のクレートの版は変わっていない）。アプリの実行ファイル（リリース、thin LTO）は 14,105,632 バイト（13.5 MiB。§11.1 の上限 30 MB の中）、.app 全体は 21.4 MB（PDFium 7.6 MB を含む）。リリースの作り直し（tv-app まで、`-j 4`）は 1 分 56 秒。

依存を足した影響（S6）: 新しく入ったのは `objc2-image-io` 0.3.2 だけ（Cargo.lock の項目は tv-mac を含めて +2）。tv-app の通常の依存は 258 → 261 クレート、tv-mac は 82。アプリの実行ファイル（リリース）は 14,105,632 → 14,714,032 バイト（+0.6 MB）。確認用の撮影（tv-app の `snapshot`）に使った `objc2-web-kit` 等は wry が既に使っている版で、増えていない。

依存を足した影響（S3）: tv-core は 64 クレートのまま（PDFium は tv-pdf に閉じた）。tv-pdf の通常の依存は 77 クレート（tv-core の 64 に pdfium-render・libloading・bytes・itertools・either・utf16string・byteorder・vecmath・piston-float・maybe-owned・once_cell・log と tv-pdf 自身の 13 を足した数）。`tv` は 2,715,840 バイト（v0.4.0）→ 4,222,704 バイト（v0.5.0、4.0 MiB。+1.44 MiB。PDF の層と CLI を含む）。PDFium のライブラリ（`libpdfium.dylib` 7,579,216 バイト、7.2 MiB）は別のファイルで、§11.1 のバイナリの上限の外（Q9 で同梱を決めた分）。pdfium-render と tv-pdf の作り直しは、デバッグで 4.9 秒、リリース（thin LTO、`tv` まで）で 23.9 秒（`-j 4`）。

依存を足した影響（S7）: 新しいクレート・JS のライブラリは無し（Cargo.lock は版の行だけ変わる）。アプリの実行ファイル（リリース）は 14,714,032 → 14,993,104 バイト（+0.28 MB。ui/ の JS・CSS の埋め込みを含む）。外部のリンクは `/usr/bin/open` で開き、tauri-plugin-opener は足していない。
