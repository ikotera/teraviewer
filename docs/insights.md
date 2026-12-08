# teraviewer 気づきの台帳（distill 済み・対象外の行）

PLAN §12 から、distill 済み・対象外になった行を移す（PLAN の肥大対策）。新しい行は PLAN §12 に「候補」で書き、distill したらここへ移す。

| 日付 | 気づき | 出自（Step・R） | 状態 |
|---|---|---|---|
| 2026-12-09 | Tauri（WKWebView）のメモリは `open`（LaunchServices）で起動しないと WebKit の子プロセスがアプリの子として数えられない。端末から直接起動すると過小に測る | S0 | distill 済み → [[WKWebViewの子プロセスのメモリの数え方]] |
| 2026-12-09 | `pdfium-render` の `set_maximum_*` は縮小しかせず、指定しないと 72 dpi の大きさで描く。目標の幅・高さを明示する | S0 | distill 済み → [[pdfium-renderの描画サイズの指定]] |
| 2026-12-09 | WebView で 4K の画像を `<img>` の原寸で出すとめくりが 38〜107 ms、`createImageBitmap` でもメインスレッドが 100〜160 ms 止まる。Web Worker の復号で 1 ms になるがメモリのピークが増える | S0、R-034 | distill 済み → [[WebViewでの大きな画像の表示と復号の場所]] |
| 2026-12-09 | この Mac の cargo の設定（build-dir の集約）では `rm -rf target` ではクリーンビルドにならず `cargo clean` が要る | S0 | distill 済み → [[Cargoのbuild-dir集約]] |
| 2026-12-09 | Rust と Swift のつなぎは素の C ABI が最も軽い（依存 0、ビルド 2.4 秒）。UniFFI は依存 58 クレート・ビルド約 4 分（生成の CLI 機能を常に有効にすると 12 分超） | S0 | distill 済み → [[RustとSwiftのつなぎ方の比較]] |
| 2026-12-09 | `image` 0.25 の JPEG（zune-jpeg）は縮小しながらの復号を持たない。DCT の縮小（1/2・1/4・1/8）が要るなら `jpeg-decoder` の `Decoder::scale` を使う。ただし雑音の多い 4K の画像では時間は約 3 割しか減らない（ハフマンの復号が残る） | S1、R-034 | distill 済み → [[JPEGの縮小復号]] |
| 2026-12-09 | `unrar` クレートはファイルのパスでしか書庫を開けない（`Read + Seek` を渡せない）。ネットワークの保管場所を抽象化するなら、rar だけは一時ファイル等の別の道が要る | S1、R-011 | distill 済み → [[unrarクレートのパス制約]] |
| 2026-12-09 | 先読みのキャッシュのメモリのピークは「キャッシュの上限＋復号の作業（約 70 MB、2 本）」になった。上限はメモリの予算から逆算して決める（S1 では 160 MiB → 96 MiB で 259 → 167 MB） | S1、R-034 | distill 済み → [[先読みキャッシュのメモリの予算]] |
| 2026-12-09 | macOS の `/usr/bin/time -l` は peak memory footprint（phys_footprint の最大）も出す。CLI の計測なら `footprint` を別に呼ばなくてよい | S1 | distill 済み → [[physical footprintとRSS]] |
| 2026-12-09 | `quick-xml` 0.42 は DTD の実体も外部実体も展開せず、テキスト中の実体参照を `Event::GeneralRef` として分けて返す。知らない実体の扱い（文字のまま残す等）は自分で書く。`roxmltree` は DTD を既定で拒む（`<!DOCTYPE html>` の付いた XHTML が読めない）ので、EPUB の XHTML には向かない | S2、R-014 | distill 済み → [[RustのXMLパーサーの選び方]] |
| 2026-12-09 | NFKC を 1 文字ずつかけると、半角カナの濁点（ﾞ U+FF9E）が結合文字 U+3099 になるだけで前の文字と合成されず「ｶﾞ」が「ガ」に当たらない。基底の文字と後ろの結合文字・半角の濁点をまとめて正規化し、元の位置への対応表を持つ | S2、R-026 | distill 済み → [[NFKC正規化と元の位置への対応表]] |
| 2026-12-09 | Rust の生文字列 `r#"…"#` は中に `"#`（`href="#id"`・`refines="#t"`）があるとそこで閉じる。XML・HTML の素材は `r##"…"##` で書く | S2 | distill 済み → [[Rustの生文字列の区切り]] |
| 2026-12-09 | `cargo build -p A --example X` は X だけを作り、A のバイナリは作り直さない。計測の前に `cargo build --release -p <bin のクレート>` を別に実行しないと古いバイナリで測ってしまう | S2 | distill 済み → [[cargoのexampleとバイナリの更新]] |
| 2026-12-09 | `pdfium-render` 0.9.7 は `thread_safe` の機能を外すと `Pdfium::new` が `FPDF_InitLibrary` を呼ばず、最初のページの読み込みで SIGSEGV になる。専用のスレッドで直列に呼ぶ場合も `thread_safe` は付けたままにする | S3、R-035 | distill 済み → [[pdfium-renderのthread_safe機能]] |
| 2026-12-09 | PDF の座標（左下が原点、`/Rotate`・MediaBox の原点のずれ）を表示の座標に直すには、PDFium の `FPDF_PageToDevice` で大きめの仮の描画先に 3 点を写してアフィン変換の係数を求めると、回転とずれを自前で扱わずに済む | S3、R-038 | distill 済み → [[PDFの座標の表示座標への変換]] |
| 2026-12-09 | 埋め込みなしの日本語のフォントの PDF は、PDFium のページの読み込みが英語だけの PDF の約 25 倍遅い（1 ページ 3 ms 対 0.12 ms）。ページを読み込む処理（ページラベル・しおりの行き先の位置・文字の索引）を全ページに掛けると秒単位になる | S3、R-039・R-040 | distill 済み → [[埋め込みなし日本語フォントのPDFの遅さ]] |
| 2026-12-09 | `pdfium-render` はページラベルをページを読み込んだときにしか引けない（文書のハンドルが非公開）。全ページのラベルを開くときに作らず、表示するページの分だけ引いて覚える | S3、R-039 | distill 済み → [[埋め込みなし日本語フォントのPDFの遅さ]] |
| 2026-12-09 | 余白を切り抜いて大きく出すとき、ページ全体を大きく描いてから切るとメモリのピークが倍以上になる（255 MB）。`set_origin` で原点をずらし、中身の範囲の大きさの描画先にだけ描く（87 MB） | S3、R-043 | distill 済み → [[余白の切り抜き描画のメモリ]] |
| 2026-12-09 | bash で `"$var（"` のように変数の直後に全角の文字を書くと、全角の文字のバイトが変数名の一部とみなされ `unbound variable` になる。`${var}（` と波括弧で囲む | S3 | distill 済み → [[bash変数直後の全角文字]] |
| 2026-12-09 | macOS の `File::sync_all`（`fsync`）は 1 回あたり数 ms かかり、表紙の原子的な書き込み（一時ファイル→`fsync`→rename）で 1 枚 11.8 ms（`fsync` を省くと 7.0 ms。素材が少し違うので概算）になった。作り直せるキャッシュは rename だけにし、`fsync` は正本のデータ（同期ファイル・端末 ID）に限る | S4、R-008 | distill 済み → [[原子的な書き込みとfsyncのコスト]] |
| 2026-12-09 | `rusqlite` 0.43 の既定の機能は `cache`（hashlink）と `ffi-sqlite-wasm-rs`（wasm 用）。`default-features = false, features = ["bundled"]` で外せる。`bundled` の SQLite・serde_json を足して CLI のバイナリは +2.6 MB、C のビルドでリリースの作り直しは 41 秒 | S4 | distill 済み → [[rusqliteの機能の絞り込み]] |
| 2026-12-09 | 時計のずれた端末の間の「新しい方が勝つ」併合は、手元で書く時刻を「自分の時計」と「前の記録の時刻 + 1 ms」の大きい方にすると、遅れた時計の端末も次の更新で上書きできる。同じ時刻は端末 ID で決め、それでも決まらなければ JSON の文字列で決めると、併合の順に依らない | S4、R-006 | distill 済み → [[時計のずれた端末の間の併合]] |
| 2026-12-09 | クラウドで運ぶ同期ファイルは、記録が変わらないときは書かない（書いた時刻だけの違いで書くと、クラウドが毎回運び、他の端末の同期を起こす） | S4、R-006 | distill 済み → [[クラウドで運ぶ同期ファイルの書き方]] |
| 2026-12-09 | 外から来る JSON は serde の構造体へ一気に読まず、`serde_json::Value` で受けて記録ごとに読むと、知らない種類・壊れた 1 件でファイル全体を捨てずに済む（版を上げずに項目を足せる） | S4、R-006 | distill 済み → [[クラウドで運ぶ同期ファイルの書き方]] |
| 2026-12-09 | zip（EPUB・cbz）の「大きさ＋先頭と末尾の 64 KiB」のハッシュは、末尾の中央ディレクトリに全項目の CRC-32 が入るので、真ん中の 1 バイトの違いも捉える。先頭と末尾だけが同じ別の本が起きうるのは PDF 等（S4 の衝突のテストは zip では作れず、PDF の形のファイルで作った） | S4、§4.2 | distill 済み → [[zipの先頭と末尾のハッシュ]] |
| 2026-12-09 | 計測の素材を模様の種（`% 256`）で作ると、256 冊で一巡して同じ中身の本ができ、書籍 ID が同じ複製として扱われて計測が歪んだ（走査 215 → 260 ms、表紙 1,000 → 851 枚）。素材は冊ごとに必ず違う中身にする | S4 | distill 済み → [[計測素材の重複]] |
| 2026-12-09 | 題名の自然順は、NFKC＋小文字にしてから比べないと、全角の英字（`Ｃｏｍｉｃ`）が漢字の後ろに並ぶ | S4、R-008 | distill 済み → [[題名の自然順とNFKC]] |
| 2026-12-09 | 画面がロックされ・ディスプレイが眠っている Mac では、WKWebView は窓が見えていないとみなして描画を止め（`document.visibilityState=hidden`、`requestAnimationFrame` が来ない）、`screencapture -l <窓>` も「could not create image from window」で失敗する。`CGSessionCopyCurrentDictionary` の `CGSSessionScreenIsLocked` と `CGDisplayIsAsleep` で先に確かめる。rAF を待つ処理（最初の描画の計測等）は hidden のとき setTimeout に切り替えないと止まったままになる | S5 | distill 済み → [[画面ロック中のWKWebViewの描画停止]] |
| 2026-12-09 | 画面がロック中でも、画面に出さない NSWindow に入れた WKWebView の `takeSnapshot` は描ける。Tauri の代わりに `window.__TAURI__`（invoke・listen・convertFileSrc）を差し込む小さな Swift の仕掛け（scripts/ui_snapshot.swift）で、同じ ui/ の HTML・CSS・JS の見た目を確かめられた（窓の枠・メニューは写らない） | S5 | distill 済み → [[WKWebViewのtakeSnapshotによる画面の確認]] |
| 2026-12-09 | macOS の `footprint -p <pid>` が画面のロック中に応答しなかった（自分のシェルにも。90 秒で打ち切り）。phys_footprint は `proc_pid_rusage(pid, RUSAGE_INFO_V4)` の `ri_phys_footprint`（先頭の UUID 16 バイトの後の 8 個目の uint64）で同じユーザーのプロセスなら読める | S5 | distill 済み → [[physical footprintとRSS]] |
| 2026-12-09 | Tauri 2.13（tauri-runtime-wry）の `RunEvent::ExitRequested` は、最後の窓が閉じたときは `code: None`、`AppHandle::exit` では `Some`。`None` だけ `prevent_exit` すると、ブック・メールのように窓を全部閉じてもアプリが残り、自前の「終了」（⌘Q）で終われる。macOS の Dock のアイコンの押下は `RunEvent::Reopen { has_visible_windows }` で受けて窓を作り直す | S5 | distill 済み → [[Tauriの窓を閉じてもアプリを残す終了]] |
| 2026-12-09 | `set -o pipefail` のシェルで `codesign -dvv … \| awk '{…; exit}'` のように読み手が途中で終わると、書き手が SIGPIPE で落ちてスクリプトが終了コード 141 で止まる。出力をいったん変数に取ってから awk に渡す（`exit` せず最初の 1 行だけ出す） | S5 | distill 済み → [[pipefailとSIGPIPE]] |
| 2026-12-09 | 窓が前面でないときの灰色の選択（#dcdce1）の上に、薄い文字の色（#66666b）を置くとコントラスト比が 4.18 になり WCAG の 4.5 を割る。選択した行の文字は本文の色にする。コントラスト比は画面の JS で、透明な祖先を飛ばして背景を重ね、要素ごとに計算すると確かめやすい | S5、R-010 | distill 済み → [[選択行の文字色とコントラスト比]] |
| 2026-12-09 | Tauri の `register_asynchronous_uri_scheme_protocol` の処理は UI のスレッドで呼ばれるので、列に積むだけにして裏のスレッドで答える。列を後入れ先出しにすると、表紙のグリッドを速くスクロールしても今見えている本の表紙が先に返る | S5、R-008 | distill 済み → [[TauriのカスタムURLスキームでの画像の受け渡し]] |
| 2026-12-09 | 一覧の全冊について表紙のキャッシュの有無を調べるときは、最後に使った時刻を更新する `get` ではなく、見るだけの `peek` を使う（1,000 冊の一覧のたびに 1,000 個のファイルの更新時刻を書き換えない） | S5、R-008 | distill 済み → [[LRUキャッシュのgetとpeek]] |
| 2026-12-09 | macOS で 4K の JPEG を表示の大きさに縮小しながら復号するなら、ImageIO の `CGImageSourceCreateThumbnailAtIndex`（`ThumbnailMaxPixelSize`・`FromImageAlways`・`WithTransform`）が jpeg-decoder の DCT の縮小より 2.7 倍速かった（30.9 対 83.7 ms）。HEIC も同じ呼び出しで読める | S6、R-029 | distill 済み → [[ImageIOによる縮小復号]] |
| 2026-12-09 | Rust の復号で 4K の画像を繰り返し扱うと、アプリのプロセスの phys_footprint が約 140 MB に張り付いたが、`malloc_zone_statistics` の使用中は 8 MB で、`malloc_zone_pressure_relief` でも減らなかった。復号を ImageIO に替えると約 60 MB になった（原因の内訳は未特定。`vmmap`・`footprint` は画面のロック中に応答しない） | S6、R-034 | distill 済み → [[復号の違いによるphys_footprintの差]] |
| 2026-12-09 | 画面のロック中でも、アプリの中で WKWebView の `takeSnapshotWithConfiguration:completionHandler:` を呼ぶと、描画を止めた（`visibilityState=hidden`）WebView の中身を撮れた。Tauri では `WebviewWindow::with_webview` の `inner()` を objc2-web-kit の `WKWebView` として借り、NSImage の TIFF を `sips` で PNG にする。模擬のデータでなく本物のデータで画面を確かめられる | S6 | distill 済み → [[WKWebViewのtakeSnapshotによる画面の確認]] |
| 2026-12-09 | WKWebView にカスタム URL スキームで画像を渡すとき、無圧縮の RGBA（見出し＋画素）→ `ImageData` → `createImageBitmap` が、BMP・PNG・JPEG の Blob → `createImageBitmap` より画面の復号が短かった（1 ms 対 4〜6 ms。828×1472）。`image` の PNG の `CompressionType::Fast` は圧縮がほとんど効かず、書き出し側のメモリが大きく増えた | S6、R-034 | distill 済み → [[TauriのカスタムURLスキームでの画像の受け渡し]] |
| 2026-12-09 | 見えていない（`open -g`・画面のロック中の）macOS のアプリは App Nap でタイマーが間延びする（150 ms の sleep が約 270 ms）。アプリ内のタイマーでめくりの速さを測るときは、実際の間隔も記録する | S6 | distill 済み → [[App Napとタイマーの間延び]] |
| 2026-12-09 | キーの連打に追いつかない画像の先読みは、要求に「今のページ」「ほしい範囲」「通し番号」を付け、描く側の列で「今に近い順（先を優先）」に選び、範囲の外になった古い要求は描かずに断ると、ページ番号はすぐ進み、最後のページが先に描かれる（400 回の連打で 300 件中 259 件を断った） | S6、R-034 | distill 済み → [[先読み要求の優先と断り]] |
| 2026-12-09 | Tauri 2 のメニューはアプリで 1 つなので、窓の種類ごとにメニューを変えたいときは両方を作っておき、`WindowEvent::Focused(true)` で `AppHandle::set_menu` し直す（macOS ではウインドウ・ヘルプのメニューも `set_as_windows_menu_for_nsapp` 等で知らせ直す） | S6 | distill 済み → [[Tauriのウィンドウ種類ごとのメニュー]] |
