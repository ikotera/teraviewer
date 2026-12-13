# S0: SwiftUI / AppKit ＋ Rust コアの試作と計測

> 画像は公開しない方針（PLAN §9.1 Q19）でリポジトリ直下の `.private/docs/s0/`（assets-swiftui/）に置いており、クローンした環境には無い。

- 日付: 2026-12-09（JST 01:15〜02:15）
- 試作: [prototypes/s0-swiftui/](../../prototypes/s0-swiftui/)（再現の手順は同フォルダの README.md）
- 環境: Apple M1・メモリ 8 GB、macOS 27.2.1、Xcode 27.2（Swift 6.4.2）、Rust 1.96.0。内蔵の Retina（2 倍）の画面に窓 1200×800 pt
- 負荷: 計測中のロードアベレージ（1 分）は **5.2〜32.9**（中央値 約 11）。別のサブエージェントが Tauri の試作を同時にビルドしていた。スワップ 2.7 GB 使用中。値は空いた Mac より悪く出ている可能性が高い
- 確度の表記: 【実測】この試作で測った値・確かめたこと／【資料】出典のある情報／【推測】根拠はあるが確かめていないこと

## 1. 要約

- 【実測】**メモリは小さい**。空の窓 22 MB（本体 20 MB）、4K 画像の表示 70 MB、PDF 93 MB、EPUB 104 MB（WebKit の子プロセス 5 つを含む）。GPUI の空の窓（39 MB）より小さく、プレビューで同じ PDF・画像を開いたとき（130〜163 MB）より小さい。
- 【実測】**無操作時の CPU はほぼ 0**（10 秒で 0.00〜0.02 秒。PDF の 5 回中 1 回だけ 0.29 秒）。
- 【実測】**初回描画**は空の窓・画像・PDF が 0.35〜0.41 秒（中央値）で上限 0.5 秒以内。**EPUB は 0.78 秒で上限を超えた**（WebKit の子プロセスの起動を含む）。
- 【実測】**ページめくり**は、先読みして窓の大きさに縮小した画像なら次の表示の刻みまで中央値 7.8 ms（95 パーセンタイル 16 ms）、EPUB（CSS の段組み）は 8.9 ms（同 18 ms）。**PDFKit は中央値 19 ms・95 パーセンタイル 42 ms で 1 フレームに収まらない**。原寸（3840×2160）のまま CALayer に置くと 1 回 85 ms かかった。
- 【実測】**縦書き（vertical-rl）＋ルビ＋CSS の段組みのページ割りは崩れなかった**（7 ページ、ルビ 129 個、最初・途中・最後のページを目視）。
- 【実測】Rust との接続は**素の C ABI が最も手間が少ない**（依存 0、クリーンビルドで cargo 2.4 秒）。UniFFI は依存 58 クレート・生成の道具のビルドに 3.5 分かかるが、型の変換と Kotlin（Android）向けの生成を得られる。
- 【資料】Windows・Android・Linux では SwiftUI・AppKit・PDFKit・ImageIO が無いため、**画面は全部作り直し**になる。持ち越せるのは Rust コアと、WebView に入れる読書画面の JavaScript・CSS（§6）。

## 2. 作ったもの

| 画面 | 作り | Rust の役割 |
|---|---|---|
| (a) 空の窓 | SwiftUI の `WindowGroup`。左下に版（Rust から受け取った文字列）を常に表示 | `tv_version()` |
| (b) EPUB の 1 章 | `WKWebView`（`NSViewRepresentable`）。本の資源はアプリ独自の URL スキーム `tvbook://` で返す。本の中のスクリプトは止め（`allowsContentJavaScript = false`＋CSP の応答ヘッダ）、ページ割りのスクリプトは別の世界（`WKContentWorld.defaultClient`）で動かす | スキームの応答のファイル読み出し（`tv_read_file`） |
| (c) 4K の画像 | ImageIO で主スレッドの外で復号し、`CALayer.contents` に置く。先読みのキャッシュは 4 枚（表示中・次の 2 枚・前の 1 枚）。既定は窓の画素の大きさ（長辺 2400 px）に縮小して復号（`fit`）、比較に原寸（`full`）も測った | 画像ファイルの読み出し |
| (d) PDF の 1 ページ | PDFKit の `PDFView`（単ページ表示）。`PDFDocument(data:)` に Rust が読んだバイト列を渡す | PDF ファイルの読み出し |

- 見本の素材（自作）: 青空文庫の芥川龍之介「羅生門」（著作権切れ）を XHTML にした縦書きの章（[assets/book/](../../prototypes/s0-swiftui/assets/book/)。外字の画像 2 つは Unicode の文字に置き換えた）、CoreGraphics で描いて `sips` で変換した 3840×2160 の JPEG 3 枚（各 4.3 MB）と HEIC 3 枚（各 3.3 MB）、CoreGraphics・CoreText で作った A4・10 ページの PDF（1.8 MB。本文・ベクター図形・埋め込み画像）。画像と PDF は `scripts/make_assets.sh` で作り直せるので git に入れない。
- 縦書きのページ割り: 縦書きの段組みでは段がインラインの向き（上→下）に並ぶ。そこで 1 段の高さを「画面の高さ − 上下の余白」にし、ページ k を `translateY(-k × 画面の高さ)` で出した（[reader.js](../../prototypes/s0-swiftui/Resources/reader.js)）。右開きは「次のページを ← キー・左側のクリックで出す」という操作の向きで表す想定（S0 ではタイマーで進めただけで、キー割り当てとめくりの動きは作っていない）。
- SwiftUI だけでは足りず AppKit を使った所: `WKWebView`・`PDFView`・`CALayer` の包み（`NSViewRepresentable`）、窓の前面化、表示の刻み（`NSView.displayLink`、macOS 14 以降）。

### 画面の確認（自分の窓だけを `screencapture -l <窓ID>` で撮影）

| EPUB 1 ページ目 | EPUB 4 ページ目 | EPUB 7 ページ目（最後） |
|---|---|---|
| ![EPUB 1](../../.private/docs/s0/assets-swiftui/epub_p0.jpg) | ![EPUB 4](../../.private/docs/s0/assets-swiftui/epub_p3.jpg) | ![EPUB 7](../../.private/docs/s0/assets-swiftui/epub_p6.jpg) |

| 4K の HEIC（縮小して復号） | PDF の 1 ページ |
|---|---|
| ![HEIC](../../.private/docs/s0/assets-swiftui/image_p1_heic.jpg) | ![PDF](../../.private/docs/s0/assets-swiftui/pdf_p0.jpg) |

- 【実測】縦書きで行が右から左へ進み、ルビは親文字の右に小さく出た。ページの上下の端で文字が切れたり、前後のページの行が見切れたりしていない。最後のページの奥付（小さい文字）も切れていない。
- 【実測】画像は縦横比を保って窓に収まり、PDF は文字・画像・図形とも描かれた。

## 3. §11.1 の仮の上限との比較

各 5 回の中央値（括弧内は 5 回の範囲）。メモリは `footprint` の phys_footprint で、本体と、本体が「責任者」になっている XPC のプロセス（WebKit の WebContent・GPU・Networking 等）の合計。

| 項目 | 上限（仮） | SwiftUI＋Rust（実測） | 合否 | GPUI（参考、teraclaw S0） | プレビュー（同じファイル） |
|---|---|---|---|---|---|
| 無操作時の CPU（10 秒、子プロセス込み） | 0.1 秒未満 | 空 0.00、EPUB 0.02（0.00〜0.10）、画像 0.02（0.00〜0.04）、PDF 0.00（0.00〜**0.29**） | 中央値は合格。PDF の 1 回が超過 | 0.00〜0.03 秒 | 未計測 |
| メモリ（空の窓） | ― | **22.5 MB**（本体 20.1） | ― | 39 MB | ― |
| メモリ（読書中） | 300 MB 以下 | EPUB **104 MB** → 30 回めくった後 159 MB／画像 **70 MB**／PDF **93 MB**（67〜154）→ めくった後 123 MB | 合格（部品単位） | ― | PDF **163 MB**、JPEG **130 MB**、HEIC **142 MB** |
| メモリ（ライブラリ、表紙 1,000 冊） | 200 MB 以下 | 未計測（S5） | ― | 1,000 件の一覧 59〜74 MB | ― |
| 初回描画 | 0.5 秒以下 | 空 **0.41 秒**（0.30〜1.08）、画像 **0.35**（0.31〜1.12）、PDF **0.36**（0.29〜1.36）、EPUB **0.78**（0.67〜2.10） | EPUB だけ不合格 | 0.22〜0.27 秒 | 未計測 |
| ページめくり（先読み済み） | 1 フレーム（16 ms）以内 | 画像（縮小）**7.8 ms**、95% 16.1、最大 32／EPUB **8.9 ms**、95% 18.1、最大 49／PDF **18.9 ms**、95% 42、最大 143／画像（原寸）**91 ms** | 画像（縮小）は合格、EPUB はほぼ合格、PDF・原寸の画像は不合格 | フレームの間隔 33 ms（裏の窓、高負荷） | ― |
| 本を開く（1 GB の画像の zip） | 0.5 秒以下 | 未計測（S1） | ― | ― | ― |
| バイナリの大きさ | 30 MB 以下 | 実行ファイル **0.66 MB**、.app 0.68 MB（Rust の静的ライブラリを含む） | 合格 | 23.4 MB | ― |
| クリーンビルド（`-j 4`） | ― | **8.1 秒**（負荷 6〜11）、**26.2 秒**（5 回の中央値、負荷 39〜43） | ― | 7 分 10 秒 | ― |

### メモリの内訳（中央値、MB）

| プロセス | 空の窓 | EPUB（表示直後） | EPUB（30 回めくった後） | 画像（縮小） | 画像（原寸、めくった後） | PDF（表示直後） | PDF（めくった後） |
|---|---|---|---|---|---|---|---|
| 本体（S0SwiftUI） | 20.1 | 27.9 | 42.4 | 63.2 | 96.7 | 91.0 | 120.1 |
| WebKit WebContent | ― | 50.7 | 89.7 | ― | ― | ― | ― |
| WebKit GPU | ― | 11.9 | 12.9 | ― | ― | ― | ― |
| WebKit Networking | ― | 5.8 | 5.6 | ― | ― | ― | ― |
| audio.SandboxHelper（WebKit が起動） | ― | 5.2 | 5.1 | ― | ― | ― | ― |
| VTDecoderXPCService（HEIC の復号） | ― | ― | ― | 5.0 | 5.7 | ― | ― |
| SetStoreUpdateService（どのアプリでも起動） | 2.1 | 2.2 | 2.1 | 2.2 | 2.6 | 2.2 | 2.6 |
| **合計** | **22.5** | **103.8** | **158.8** | **70.5** | **104.1** | **93.1** | **122.7** |

- 本体のピーク（`vmmap --summary` の Physical footprint (peak)）: 空 20.7、EPUB 57.0、画像（縮小）154.2、画像（原寸）186.3、PDF 168.1 MB。画像のピークが高いのは、縮小の前に原寸で一度復号するためと【推測】する。
- EPUB はめくるほど WebContent が増えた（51 → 90 MB）。7 ページ全部を描いたタイルが残るためと【推測】する。長い本で上限があるかは未確認。
- プレビューの内訳（中央値）: 本体 88〜124 MB、`openAndSavePanelService` 23〜31 MB、`QuickLookUIService` 約 5 MB ほか。
- 終了後に残った子プロセスは 0（25 回とも）。

### ページめくりの内訳（アプリ内のタイマーで 300 ms ごとに 30 回、各 5 回）

| 画面 | 主スレッドの仕事の中央値 | 次の表示の刻みまでの中央値／95%／最大 | 備考 |
|---|---|---|---|
| 画像（縮小、先読み 4 枚） | 0.19 ms | 7.8／16.1／32 ms | 先読みの外れ 0 回 |
| 画像（原寸） | 85 ms | 91／125／146 ms | 置くたびに主スレッドで重い処理が走る。原寸の `CGImage` の復号が描画のときまで遅れるためと【推測】 |
| EPUB（`translateY` の変更） | 1 ms 未満（JS の時計は 1 ms 刻み） | 8.9／18.1／49 ms | アプリが JS を呼んでから、WebContent の次のフレームの知らせを受け、さらに次の刻みまで |
| PDF（`PDFView.go(to:)`） | 4.6 ms | 18.9／42／143 ms | 1 周目（未描画のページ）が特に遅い。PDFKit は先読みの仕組みを公開していない |

- 「次の表示の刻み」は、変更を確定した後の最初の `CADisplayLink` の呼び出しまでの時間で、画面に出た時刻の近似（実際の表示は 1 刻み後になりうる）。フレームの間隔と仕事を分けて記録した（knowledge-base の「描画計測のフレーム間隔とCPUの仕事」に合わせた）。
- 計測中の窓は最前面に浮かべた（`level = .floating`＋`orderFrontRegardless`。アプリはアクティブにせず、作業中のアプリからフォーカスを奪わない）。他の窓に隠れると WebKit と表示の刻みが間引かれるため【推測】。

## 4. 測り方

- ビルド: リリース（swiftc `-O`、cargo `--release -j 4`、LTO thin）。`scripts/build.sh`。
- 起動: `open -n -g --env TERAVIEWER_MEASURE=<起動直前の UNIX 時刻> …`（LaunchServices 経由、前面に出さない）。`open` 自体に 0.07〜0.11 秒かかり、初回描画の値に含まれる。GPUI の値は実行ファイルの直接の起動なので、その分だけ不利な比較になっている。
- 初回描画: 空の窓は 1 点の `NSView` の `draw(_:)`、画像は `CALayer.contents` を置いた後、PDF は `PDFPage` の派生の `draw(with:to:)` の後、EPUB はページ割りが終わって `requestAnimationFrame` を 2 回待ったという WebContent からの知らせの後、の最初の表示の刻みの時刻との差。
- メモリ: 最初の描画の 3 秒後と、めくりの終了後に `footprint -f bytes -j`。子プロセスは `responsibility_get_pid_responsible_for_pid`（libSystem の非公開の関数）で「責任者」が本体のものを拾った。同時に動く他のアプリ（Tauri の試作・Raycast 等）の WebKit のプロセスを混ぜないため。
- 無操作時の CPU: 最初の描画の 3 秒後から 10 秒間の `ps -o time=` の増分（本体＋子プロセス）。
- ページめくり: 最初の描画の 16 秒後（無操作の計測の後）から、アプリ内のタイマーで 30 回。合成のキー・マウスのイベントは送っていない。
- 回数: 5 つの画面を交互に 5 周（負荷の揺れを各画面に散らす）。生の値は [results/raw/measure.jsonl](../../prototypes/s0-swiftui/results/raw/measure.jsonl)、集計は [results/summary.json](../../prototypes/s0-swiftui/results/summary.json)。
- プレビュー: 起動していないことを確かめてから、`open -g -a Preview <ファイル> --args -ApplePersistenceIgnoreState YES`（窓の復元を使わない）で開き、6 秒後に footprint を測って SIGTERM で閉じた。PDF・JPEG・HEIC を各 5 回（[results/raw/preview.jsonl](../../prototypes/s0-swiftui/results/raw/preview.jsonl)）。プレビューのめくりと初回描画は測っていない。

## 5. Rust との接続の手間

同じ 2 つの関数（版の文字列、ファイルの読み出し）を 2 通りでつないで比べた。

| 方式 | 依存 | クリーンビルド（cargo `-j 4`） | Swift 側に要るもの | 長所・短所 |
|---|---|---|---|---|
| **素の C ABI**（採用） | 0 クレート | 2.4 秒（負荷 6）／8.5〜10.9 秒（負荷 40） | 手書きのヘッダ 15 行（ブリッジングヘッダとして `swiftc -import-objc-header`）、包み 14 行 | 【実測】最も軽い。関数を足すたびにヘッダと解放の処理を手で書く。文字列・バイト列・エラーの受け渡しを自分で設計する |
| UniFFI 0.32.2 | 58 クレート（生成の道具を含めると 90） | ライブラリ 25.4 秒＋生成の道具 3 分 32 秒（初回だけ）＋swiftc 2.9 秒＝合計 4 分 3 秒（負荷 10〜12） | 生成された Swift 662 行・ヘッダ・modulemap | 【実測】`String`・`Vec<u8>`・`Result`（→ `throws`）を自動で変換。静的ライブラリは 18 MB（C ABI は 5.6 MB。どちらもリンク後の実行ファイルは小さい）。【資料】Kotlin・Python のバインディングも生成でき、Firefox の Android・iOS で使われている（[uniffi-rs README](https://github.com/mozilla/uniffi-rs/blob/main/README.md)） |
| swift-bridge | 未試行 | 未計測 | ― | 【資料】Swift 専用。`&[T]`・`Box<T>`・`Arc<T>` などが未対応と README にある（[swift-bridge](https://github.com/chinedufn/swift-bridge)） |

- 【実測】落とし穴: UniFFI の `cli` 機能（生成の道具）を常に有効にすると、ライブラリのビルドのたびに道具も組み込まれ、最初の試行ではクリーンビルドが **12 分 24 秒**（負荷 35）になった。生成のときだけ機能を有効にする形（`required-features`）に直して上の値になった。
- 【実測】落とし穴: この Mac の `~/.cargo/config.toml` は中間成果物を共有の `build-dir` に置くため、`rm -rf target` ではクリーンビルドにならない。`cargo clean` を使う。
- 判断（【推測】）: macOS（と iOS）だけの間は素の C ABI で足りる。関数が数十を超えるか Android に進む段階で UniFFI に移すと、Kotlin の側を手で書かずに済む。

## 6. Windows・Android・Linux に出すときに作り直すもの

| 部品 | macOS（この試作） | Windows | Android | Linux | 持ち越し |
|---|---|---|---|---|---|
| 画面の枠（窓・メニュー・ライブラリ） | SwiftUI＋AppKit | 作り直し（WinUI 3、または Rust・Web の GUI） | 作り直し（Jetpack Compose 等） | 作り直し（GTK 4 等） | 不可【資料】 |
| EPUB の描画 | WKWebView | WebView2（Chromium） | Android WebView（Chromium） | WebKitGTK | 読書画面の JS・CSS（reader.js）は持ち越せる見込み【推測】 |
| PDF | PDFKit | PDFium（`pdfium-render`）か Windows の PDF の API | PDFium か `PdfRenderer` | PDFium | 不可。PDFium にすれば全 OS で共通化できる【推測】 |
| 画像（HEIC を含む） | ImageIO | Rust の `image`＋WIC（HEIC は OS の追加の拡張機能が要るとされる。出典未確認） | `ImageDecoder`（Android 9 以降で HEIF とされる。出典未確認） | `image`＋libheif | Rust の `image` に寄せた部分だけ【推測】 |
| コア（入れ物・解析・ライブラリ・同期） | Rust（静的ライブラリ） | 同じ | 同じ（UniFFI の Kotlin か JNI） | 同じ | 可【実測は macOS のみ】 |
| Swift の言語そのもの | ― | 公式に対応（Windows 10 以降） | Swift 6.3 から公式の SDK | 公式に対応 | 言語は動くが SwiftUI・AppKit が無い【資料】 |

- 【資料】Swift は Windows・Linux を公式の対象にし（[Swift.org Platform Support](https://www.swift.org/platform-support/)）、Android 向けの SDK は 2025-10 に試験版、Swift 6.3 で最初の正式版になった（[Swift SDK for Android の告知](https://www.swift.org/blog/nightly-swift-sdk-for-android/)・[Swift 6.3 Released](https://www.swift.org/blog/swift-6.3-released/)・[導入の記事](https://www.swift.org/documentation/articles/swift-sdk-for-android-getting-started.html)）。ただし SwiftUI・AppKit・UIKit は Apple の SDK の一部で、これらの OS には無い。
- 【資料】SwiftUI の API を他の OS で真似る試み（SwiftOpenUI、Runway）はあるが、作者自身が「試験的」「alpha」としている（[Swift Forums](https://forums.swift.org/t/swiftui-for-linux-windows-and-web-still-experimental/85463)、[Runway](https://github.com/vinitjogani/runway)）。WKWebView・PDFKit の代わりまでは期待できない【推測】。
- 【資料】`writing-mode` と `<ruby>` は WKWebView・Android WebView・WebView2 のいずれでも使える（[Can I WebView: writing-mode](https://caniwebview.com/features/web-feature-writing-mode/)、[ruby](https://caniwebview.com/features/web-feature-ruby/)）。ただし縦書きの段組みの細かい挙動（段の並ぶ向き、ルビの位置、禁則）はエンジンごとに違いうるので、Chromium で同じページ割りになるかは未確認。
- iOS: SwiftUI・WKWebView・PDFKit・ImageIO がそろっているので、画面の大半を共有できる見込み【推測】。`NSViewRepresentable` → `UIViewRepresentable`、窓・メニュー・表示の刻み（`NSView.displayLink`）などの AppKit の部分は書き直し。

まとめ（【推測】）: この構成で他の OS に出すと、OS ごとに「画面の枠＋PDF＋画像」の 3 つを作り直すことになる。EPUB は WebView に任せる限り、読書画面の JS・CSS を共通にできる。Tauri と比べると、作り直しの量の差は主に「画面の枠」と「PDF・画像の表示」。

## 7. 確かめられなかったこと・推測の箇所

- 負荷の高い Mac での計測（ロードアベレージ 5〜33）。空いた Mac での値、前面の窓での 60 fps の維持は未確認。
- EPUB: 右開きのめくりの動き・キー割り当て、窓の大きさを変えたときのページ割りのやり直し、埋め込みフォント、横書き、画像を含む章、長い章（数百ページ）のメモリ、foliate-js との比較は未実施。ページの数え方（最後の要素の下端から数える）も見本の章でしか確かめていない。
- 画像: 原寸のめくりが遅い原因（復号の遅れか、GPU への転送か）は切り分けていない。先読みの枚数を変えた比較、zip の中の画像、巨大な画像（1 億画素など）は未計測。
- PDF: PDFKit のめくりが 1 フレームを超える件の改善策（自前で先に描いて画像として出す、PDFium と比べる）は未着手。画像の多い PDF・数百ページの PDF は未計測。
- 初回描画の値は `open` の時間（約 0.1 秒）を含む。GPUI の値（直接の起動）とは厳密には比べられない。
- 子プロセスの特定に使った `responsibility_get_pid_responsible_for_pid` は非公開の関数で、将来の macOS で使えなくなりうる。
- `SetStoreUpdateService` はアプリの起動ごとに現れる（プレビューでも同じ）。何をしているかは調べていない。
- ライブラリの画面（表紙 1,000 冊）、1 GB の zip を開く時間、長時間のメモリの増え方は S0 の範囲外として測っていない。
- §6 の他の OS の部品の対応は資料と推測で、どれも動かしていない。

## 8. 気づき（PLAN §12 の候補）

- 縦書き（vertical-rl）の CSS の段組みでは段が上→下に並ぶ。1 段＝画面の高さにして `translateY` でめくると、WebKit で崩れずにページ割りできた。
- `allowsContentJavaScript = false` でも、`WKContentWorld.defaultClient` の利用者スクリプトと `evaluateJavaScript(in:in:)` は動く。本のスクリプトを止めたままアプリの読書画面のスクリプトを動かせる。
- WKWebView の子プロセスは親子関係（ppid）では見つからない。`open` で起動したアプリなら「責任者」の pid で拾える（端末から直に起動すると、責任者は端末側になる）。
- 先読みした画像は「表示する大きさに縮小した実体のある `CGImage`」（`CGImageSourceCreateThumbnailAtIndex`＋`kCGImageSourceShouldCacheImmediately`）にしないと、置くたびに主スレッドで 85 ms かかった。
- `build-dir` を共有にした cargo の設定では、クリーンビルドの時間は `cargo clean` の後に測る。
