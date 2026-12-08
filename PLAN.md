# teraviewer 計画書（PLAN）

- 作成日: 2026-12-09
- 状態: S4 完了（コア: ライブラリ（SQLite）・書籍 ID・表紙のサムネイル・読書位置・本ごとの表示設定・ハイライトの保存・同期ファイルの形式と併合。§4.3・§8.10）。次は S5（GUI の骨格）
- 現在の版: v0.6.0（§10）
- 参照アプリ: ブック（Apple Books、macOS 27）＝ライブラリと EPUB の読書画面、プレビュー（Preview、macOS 27）＝PDF・画像の表示（§3）。利用者が「見立てどおり」と回答（§9.1 Q5）
- 参考実装: 未定（§8.6 の候補を S0〜S2 で確かめる）

本書は、teraviewer の目的・仕様・ユーザー要望・実装ステップをまとめた単一の計画書（唯一の正本）である。仕様（§2〜§6）は議論で確定した事項、要望の原文はユーザーが随時追記する `WISHLIST.md`（AI が §7 に転記する）、実装ステップ（§8）は仕様と要望から AI が設計する作業計画である。進め方は dotfiles の `shared-references/dev/workflow.md` に従う。

---

## 1. 目的と基本方針

### 1.1 目的

EPUB（電子書籍）・画像（漫画・写真の束を含む）・PDF を、1つのアプリで軽く速く読むためのビューワー。自分の蔵書（ローカル・クラウドストレージ・NAS の SMB 共有）を表紙の並ぶライブラリで管理し、読書位置を複数の端末で引き継ぐ。まず macOS で日常使いし、将来 iOS・Windows・Android・Linux に広げる。

### 1.2 基本方針

| 方針 | 内容 |
|---|---|
| 個人用・自分の用途に特化 | 自分の蔵書を読むためのもの。DRM（Digital Rights Management、著作権保護の暗号化）付きの書籍（ストアで購入した Kindle・ブック等）は対象外（§2） |
| 本のファイルを書き換えない | 本のファイルは読み取り専用で扱う。読書位置・ハイライト・ライブラリの情報はアプリのデータとして別に持つ。利用者は過去に iCloud の同期による削除で EPUB を失っている（§1.4）ため、本のファイルの移動・削除・上書きをアプリの機能に入れない |
| 省資源 | 常駐する索引・ファイル監視を安易に持たない。画像の先読みは前後の数ページだけに限り、上限の量を決める。性能の上限は §11.1、計測は §11.2 |
| 心地よさ | UI のスレッドで展開・画像の復号・PDF の描画をしない。ページめくりは先読み済みなら1フレームで出す。主な操作をキーボードで完結させる。参照アプリの操作感に合わせる（§3） |
| 堅牢・安全 | コア（`tv-core`）を GUI から分けて先に単体テストで固める。外部から来るファイル（壊れた zip、巨大な画像、悪意のある EPUB の HTML・スクリプト）は信用しない前提で解釈する（§5） |
| 移植性 | 将来の iOS・Windows・Android・Linux を見据え、コアは OS に依存させない。OS ごとの処理は `tv-mac` 等に閉じ込める |
| 技術 | Rust コア＋Tauri 2（WebView の画面）。S0 の計測で決定（§1.3） |

### 1.3 技術選定と理由

S0（2026-12-09）で候補ごとに最小の画面を作って計測し、**Tauri 2 ＋ Rust コア**に決めた（AI の判断。利用者が「見立てどおり進めて」と委ねた範囲。異論があれば戻す）。計測の全体は [docs/s0/tauri.md](docs/s0/tauri.md)・[docs/s0/swiftui.md](docs/s0/swiftui.md)、要約は §8.4・§11.2。

決めた理由: (1) 将来の対応 OS（R-003）5つを1つの画面のコードで覆える。SwiftUI では Windows・Android・Linux で画面の枠・PDF・画像の3つを作り直すことになる。(2) EPUB はどちらでも WebKit の WebView で描くので、読書中のメモリは同程度（Tauri 93〜149 MB、SwiftUI 104〜159 MB）。(3) 差は土台の約 50 MB と起動の約 0.3〜0.4 秒で、§11.1 の上限の中に収まる（初回描画の上限は 1.0 秒に改めた。§11.1）。(4) 「Rust製」（R-002）に近い（画面の枠も Rust）。
受け入れる欠点: 空の窓で SwiftUI の約 3 倍のメモリ（71 MB 対 22.5 MB）、初回描画が遅い（WebView の起動だけで約 0.35 秒）、標準アプリの見た目は CSS で寄せる。

| 候補 | 判定 | 理由 |
|---|---|---|
| Tauri 2 ＋ Rust コア | **採用** | WISHLIST の将来の対応 OS（macOS・iOS・Windows・Android・Linux）を1つの仕組みで全部覆う唯一の候補。EPUB の表示には縦書き・ルビ・CSS・埋め込みフォントを扱える HTML の描画エンジンがどのみち要り、OS の WebView（macOS・iOS は WKWebView）をそのまま使える。弱点は WebView のプロセスの分のメモリと、見た目を標準アプリへ CSS で寄せる手間 |
| SwiftUI / AppKit ＋ Rust コア（UniFFI 等） | 不採用（S0 で計測。軽さでは上回った） | macOS・iOS で参照アプリと同じ見た目・操作感が自動で揃う。PDF は PDFKit、画像は ImageIO（HEIC を含む）、EPUB は WKWebView が使える。弱点は Windows・Android・Linux で画面を別に作り直すこと、Swift と Rust の2言語 |
| GPUI ＋ Rust コア | 不採用（S0 では作らず、teraclaw の実測を比較の基準にした） | teraclaw の S0 で軽さは実測済み（空の窓 39 MB）。ただし HTML の描画エンジンを持たないため、EPUB の縦書き・ルビ・CSS を自前で組むことになり、作業量が桁違いになる。iOS・Android は未確認 |
| egui・iced 等 | 不採用 | GPUI と同じく EPUB の描画が無く、標準の見た目からも遠い |

形式ごとの描画の仕組みも S0 で比べる（§8.6）。

| 形式 | 候補 |
|---|---|
| EPUB | WebView（WKWebView 等）＋ページ割りの JavaScript（自作、または foliate-js 等） |
| PDF | PDFium（`pdfium-render`。全 OS 共通）／PDFKit（macOS・iOS のみ）／pdf.js（WebView 内）／hayro（純 Rust。成熟度は未確認） |
| 画像 | WebView の復号（macOS は HEIC も可）／Rust の `image` クレート＋HEIC は ImageIO（macOS）・libheif（他 OS） |

### 1.4 前提知識（knowledge-base）

着手前に読んだノート。

- [[Rust製macOSアプリ開発]] — 構成（core / mac / cli / app）、アプリ化、計測、自動操作テストの入口
- [[Rustコアと交換可能なフロントエンド]] — 「言語」と「画面の描き方」は別の選択。§1.3 の候補の並べ方の元
- [[GPUIアプリの計測値（S0）]]・[[GPUI Kitの部品と採用判断]] — GPUI の実測値（比較の基準）と、iOS が未確認であること
- [[GPUIの画像キャッシュ解放]] — 画像を大量に出す画面ではキャッシュを明示的に捨てないとメモリが増え続ける。先読みの上限（§11.1）に効く
- [[physical footprintとRSS]] — メモリは `footprint` の phys_footprint で測る
- [[Tauriのアプリバンドルの署名]]・[[Rust製GUIアプリのアプリバンドル化]] — `/Applications` への入れ替えの手順
- [[SMB共有のUnicode正規化]]・[[ネットワークドライブの接続先の記録と再接続]] — NAS 上の本の名前の比較（NFC/NFD）と、外れた共有の再接続
- [[Apple Booksのepub消失と復旧]]（[[iCloud同期削除の伝播]]） — 利用者は iCloud の同期で EPUB を失った経験がある。§1.2「本のファイルを書き換えない」の根拠
- [[Apple辞書フォーマットのリバースエンジニアリング]]・[[どこでもポップアップ辞書のキャプチャ停止と配色設定]] — 「どこでもポップアップ辞書」は利用者自作の `~/Github/mouse-dict-ocr`（画面の OCR＋DictionaryServices）。R-007 の連携先
- [[macOS GUIアプリの自動操作テスト]] — 画面の確認の方法
- 参考: 利用者の `~/Github/ConvertEPUB`（EPUB の縦書き↔横書きの変換。Python）— R-016 の切り替えで参考にする

---

## 2. 対象範囲

| 区分 | 内容 |
|---|---|
| 主な対象 | EPUB 2.0・3.0、画像（JPEG・PNG・GIF・BMP・TIFF・HEIC 等）とその束（フォルダ・zip・rar）、PDF 1.7 |
| 対象外 | DRM 付きの書籍（Kindle・ブックのストア購入分・Adobe DRM 等）。本のファイルの編集・変換・削除。書籍の購入・配信。テキストファイル・Office 文書。（利用者が「見立てどおり」と回答。§9.1 Q7） |
| 動作環境 | まず macOS（macOS 27、Apple Silicon）。将来 iOS・Windows・Android・Linux（R-003） |

---

## 3. 参照アプリと UI 方針

参照アプリ: ブック（Apple Books、macOS 27）とプレビュー（macOS 27）。チェック項目は dotfiles の `shared-references/dev/macos-look-and-feel.md`。ブックに無い機能（漫画の見開き・余白の自動削除・色調補正等）はプレビュー、次にコミック用の一般的なビューワーの作法に合わせる。

| 項目 | 参照アプリ | このアプリ | 状態 |
|---|---|---|---|
| ライブラリの窓 | ブック: 左にサイドバー（コレクション）、右に表紙のグリッド | 同じ配置。表紙のグリッド／リストの切り替え（R-008・R-009） | 未着手 |
| 読書の窓 | ブック: 本ごとに別の窓。ツールバーは上端、目次・検索・表示設定をボタンで出す | 同じ。全画面ではツールバーを隠す（R-013） | 未着手 |
| PDF・画像の表示 | プレビュー: サイドバーにサムネイル・目次、表示メニューに単ページ・連続・見開き | 同じ用語・配置 | 未着手 |
| キー割り当て | ブック: ←→ でページ、⌘F 検索、⌘+/⌘- 文字の大きさ、⌃⌘F 全画面 | 同じ。画像・PDF はプレビューの割り当て | 未着手 |
| 設定画面 | ブック: ⌘, の設定窓 | 同じ | 未着手 |
| 版の表示位置 | ― | ライブラリの窓のサイドバーの下端 | 未着手 |

---

## 4. 仕様

議論で確定した事項。項目ごとに「決定」「決定理由」「受け入れる欠点と対策」を書く。§9.1 の決定のうち仕様に関わるものは、該当するステップで節を足す。

### 4.1 本のファイルは読み取り専用

- 決定: 本のファイル（EPUB・PDF・画像・圧縮ファイル）を開くときは読み取り専用で開く。アプリが書くのは `~/Library/Application Support/teraviewer/`（設定・ライブラリ・読書位置・ハイライト・表紙のキャッシュ）と、同期用の隠しフォルダ `.teraviewer/`（§9.1 Q3）だけ。
- 決定理由: §1.2。読書位置やハイライトを本のファイルに書き込む方式（PDF の注釈として保存する等）は、同期の衝突でファイルそのものを壊しうる。
- 受け入れる欠点と対策: ハイライトがほかのアプリ（ブック・プレビュー）からは見えない。必要になったら書き出し機能（別ファイル）で対応する。

### 4.2 書籍の同一性

- 決定: 同じ本かどうかは、パスではなく内容から作る ID（ファイルの大きさ＋先頭と末尾の一部のハッシュ）で判定する。
- 決定理由: 端末ごとにパス（`~/Library/CloudStorage/...`、`/Volumes/...`）が違い、名前の正規化（NFC/NFD）も違いうるため。全体のハッシュは、数 GB の画像の zip や SMB 越しで遅い。
- 受け入れる欠点と対策: 先頭と末尾だけが同じ別の本を同一とみなしうる。衝突を検出したら全体のハッシュで判定し直す（S4 で単体テスト）。
- 実装（S4。§8.10）: 速い ID `q1-<16 進 32 桁>` は「大きさ＋先頭 64 KiB＋末尾 64 KiB」の SHA-256 の先頭 128 ビット（保管場所の範囲の読み出しで最大 128 KiB だけを読む）。フォルダの本（画像のフォルダ・展開済みの EPUB）は、中のファイルの NFC の相対パスと大きさの一覧、最初のファイルの先頭・最後のファイルの末尾から作る。ライブラリの走査で、速い ID が同じ本が 2 つ以上あると全体のハッシュ（`f1-…`）を比べ、同じなら複製として同じ ID、違えば関係する本を全部 `f1-…` にする（速い ID に付いていた記録は先にあった本へ移す）。名前・パス・更新時刻は ID に入れない（NFC/NFD に左右されない）。

### 4.3 同期ファイル（読書位置・ハイライトの端末間の引き継ぎ。§9.1 Q3）

- 決定: ライブラリに加えた本のフォルダの直下の隠しフォルダ `.teraviewer/sync/` に、端末ごとの記録ファイル `<端末 ID>.json` を置く。各端末は自分のファイルだけを書き、他の端末のファイルは読むだけ（消さない・直さない）。本のフォルダでアプリが書くのは `.teraviewer/` の中だけ（§4.1）。S4 で形式・読み書き・併合の関数と `tv sync` を作り、いつ同期するか（画面・自動化）は S11 で足す。
- 端末 ID: 初めて使うときに乱数の 16 進 16 桁（64 ビット）で作り、データの場所の `device.json`（同期されない場所）に置く。表示用の名前（ホスト名）を添えるが、併合には使わない。
- 形式（版 1。1 行の JSON。下は整形したもの）:

```json
{"format": "teraviewer-sync", "version": 1,
 "device": {"id": "98b73cfac9f4e810", "name": "Mac"},
 "written_at": 1796759768999,
 "books": {
  "q1-59fb702b6c4a2bc7200cceaee14faaee": {
   "title": "吾輩は猫である",
   "position": {"locator": {"kind": "epub", "cfi": "epubcfi(/6/2[c1]!/4/2/1:120)", "chapter": 0, "chapter_progress": 0.4},
                "progress": 0.42, "updated_at": 1796759768976, "device": "98b73cfac9f4e810"},
   "settings": {"direction": "rtl", "writing_mode": "vertical", "updated_at": 1796759768976, "device": "98b73cfac9f4e810"},
   "highlights": [{"id": "431f86389e0840dec5f04f5d7f95b733",
                   "anchor": {"kind": "epub", "cfi": "epubcfi(/6/2!/4/2,/1:10,/1:24)"},
                   "color": "green", "note": "好きな所", "text": "名前はまだ無い",
                   "created_at": 1796759768986, "updated_at": 1796759768986, "device": "98b73cfac9f4e810"}]}}}
```

  - 時刻は UNIX 時間のミリ秒。`locator` は EPUB が `{"kind":"epub","cfi","chapter"(0 始まり),"chapter_progress"(0〜1)}`、PDF・画像が `{"kind":"page","page"(0 始まり),"x"(0〜1、任意),"y"(0〜1)}`。`progress` は本の全体の進み具合（0〜1）。
  - `settings` は本ごとの表示設定（`layout`: `single`/`spread`/`continuous`、`direction`: `rtl`/`ltr`、`writing_mode`: `vertical`/`horizontal`、`crop`: 真偽）。項目が無ければ本の指定・既定に従う。
  - `highlights` の `anchor` は EPUB が CFI の範囲、PDF が `{"kind":"pdf","page","start","end"(文字の番号。end は含まない),"rects"([x,y,幅,高さ] の点。任意)}`。`color` は `yellow`/`green`/`blue`/`pink`/`purple`/`underline` か `#rrggbb`。削除は記録を消さず `"deleted": true`（tombstone。メモと抜き書きは消す）。
  - 版の扱い: 項目を足すだけなら版は上げない（読み手は知らない項目を読み飛ばす）。意味を変えるときだけ上げる。自分より新しい版のファイルは読み飛ばし、自分のファイルが新しい版で書かれていたら上書きしない。
- 自分のファイルの中身: このフォルダの下にある本と、他の端末のファイルに出てくる本について、併合した後の記録（記録ごとに書いた端末と時刻を保つ）。他の端末のファイルが失われても、残った端末から引き継げる。中身（記録・端末の情報）が前と同じなら書かない（`written_at` だけの違いでクラウドに運ばせない）。
- 併合の規則（どの順で併合しても同じ結果になる。単体テストで確かめた）:
  - 読書位置・表示設定: 更新時刻の新しい方。同じ時刻なら端末 ID の大きい方。それでも決まらなければ JSON の文字列の大きい方。
  - ハイライト: ID（乱数の 16 進 32 桁）ごとの和。同じ ID は更新時刻の新しい方。削除の印も 1 つの更新として扱い、削除より後の更新は復活させる。同じ時刻の「削除」と「更新」は消さない方（§5）。
  - 時計のずれ: 手元で書くときの時刻を「自分の時計」と「前の記録の時刻 + 1 ms」の大きい方にする。時計の進んだ端末の記録を取り込んだ後でも、遅れた時計の端末の次の更新が新しい方になる。
- 読み方: `.teraviewer/sync/` の `.json` を全部読む。`.` で始まる名前（書きかけの一時ファイル）は読まない。クラウドの衝突でできた複製（「<名前> (conflicted copy …).json」「<名前> 2.json」等）も、読めれば併合に使い、消さない（書いた端末は中身の `device.id` で決める。自分の古い複製も取り込む）。壊れたファイル・知らない版・64 MiB を超えるファイルは読み飛ばして知らせる。1 冊・1 件の記録が壊れていても、その記録だけを読み飛ばす（外から来た値は CFI・端末 ID・色・長さ・0〜1 の範囲を確かめる）。
- 書き方: 一時ファイル（`.` で始まる名前）に書いて `fsync` し、rename で置き換える（§5）。`.teraviewer` か `sync` がシンボリックリンクなら、本のフォルダの外を指しうるので読み書きしない。
- 決定理由: 本と同じ経路（iCloud Drive・Google Drive・OneDrive・SMB）で運ばれるのでサーバーも認証も要らない（Q3）。1 つのファイルを全端末で書き合うと、クラウドの衝突で片方の更新が消えるので、書き手を端末ごとに分けた。
- 受け入れる欠点と対策: (1) 削除の印は消さないので、ハイライトを消し続けると記録が増える（S11 で、全端末が見た古い印の整理を検討）。(2) 書くたびにファイル全体をクラウドが運ぶ（1,000 冊・位置とハイライト 4 つ／冊で 1.1 MB。§11.2）。(3) 書籍 ID の衝突（§4.2）は、両方の本を持つ端末でだけ `f1-…` になる。片方しか無い端末とは ID がずれ、その本の記録は引き継げない（推測。実物で起きるかは未確認）。(4) `layout`（単ページ・見開き）は端末の画面の大きさで変えたいこともあるが、S4 では他の設定と同じく引き継ぐ（S11 で見直す）。

---

## 5. 安全策

| 対象 | 対策 |
|---|---|
| 本のファイル | 読み取り専用（§4.1）。移動・削除・上書きの機能を持たない |
| 圧縮ファイル（zip・rar） | 展開してディスクに書き出さず、必要な項目だけをメモリに読む。項目の数・展開後の大きさの上限を決め、zip 爆弾で止まらないようにする。`../` を含む名前は無視する |
| EPUB の HTML・CSS・スクリプト | 本の中のスクリプトは既定で実行しない（CSP（Content Security Policy）で止める）。外部の資源（http/https）は読み込まない。本の資源はアプリ独自の URL スキームで、その本の中のパスだけを返す |
| 画像・PDF | 画素数の上限を決め、巨大な画像は縮小して復号する。PDF の描画は別スレッドで、時間の上限を設ける |
| ライブラリ・読書位置のデータ | 書き込みは一時ファイル→rename の原子的な置き換え。同期の併合は消さない方向（両方を残す）に倒す |
| 同期用の隠しフォルダ | 本のフォルダの中でアプリが書くのは `.teraviewer/` の中だけ。自分の端末の記録ファイルだけを書き、他の端末の記録は読むだけ。`.teraviewer`・`sync` がシンボリックリンクなら使わない。読む同期ファイルは 64 MiB まで、外から来た値は形と範囲を確かめる（S4。§4.3） |
| 設定・記録の保存場所 | `~/Library/Application Support/teraviewer/`（macOS）。開発規約の既定 `~/.config/<project>/` ではなく macOS の作法に従う（他 OS は各 OS の作法） |

---

## 6. 未検証事項

| 項目 | 確認方法 |
|---|---|
| ~~WKWebView での縦書きのページ割り・ルビ~~ | S0 で確認済み（崩れ・行の欠けなし。docs/s0/assets-tauri/）。縦中横・圏点・画像・注釈を含む縦書き、窓の大きさの変更でのページ割りのやり直しは未確認（S7） |
| Windows・Android（Chromium 系 WebView）での縦書きのページ割り | 他 OS 版の段階で確かめる |
| 4K の画像の先読み中のメモリのピーク（S0 の WebView での復号では 384〜460 MB） | S1 でコアの分を計測（1920 px 幅に縮小、100 ms ごとのめくりで 164〜169 MB。§11.2）。WebView へ渡した後の合計は S6 で計測 |
| 空いた Mac での初回描画（S0 は負荷平均 3〜62 の中での計測） | S5 で再計測 |
| ~~rar の展開の仕組み（`unrar` クレートは unRAR の独自ライセンス）~~ | S1 で確認済み（§8.6。クレートは MIT/Apache-2.0、同梱の unRAR のソースは独自ライセンスで組み込み・配布は可。macOS でビルドに追加の設定は不要）。RAR 4 形式の書庫・solid 書庫・分割書庫・暗号化された書庫は見本が無く未確認（S6 で実物に近い見本を作って確かめる） |
| 書字方向の推定（簡略化した CSS の解釈。§8.8）が実物の日本語の本で当たるか（電書協の `vrtl`/`hltr` のクラス、子の要素だけに指定した本、`@import`） | S7 で手元の縦書き・横書きの本を開いて確かめる（S2 は作った素材と羅生門だけ） |
| Adobe 方式の難読化フォント・EPUB 2 の固定レイアウト（Apple の display-options）の実物 | S2 は作った素材だけ。S7 で実物があれば確かめる |
| UTF-8・UTF-16 以外（Shift_JIS 等）で書かれた XHTML | S2 は UTF-8 として読む（壊れた所は U+FFFD）。実物が出たら `encoding_rs` を検討 |
| 本の XHTML に付ける CSP（`'self'` で本の資源を許す前提）と iframe・カスタム URL スキームの構成 | S7 で WebView に出して確かめる |
| 冷えた状態（OS のファイルキャッシュに無い）で 1 GB の zip を開いて最初のページを出す時間 | S1 は作った直後のファイル（キャッシュに載った状態）で 68 ms。`purge` に管理者の権限が要るため未計測。S6 か S10（SMB）で測る |
| zip の名前が UTF-8 でない（Windows で作った Shift_JIS の名前）ときの並び | S1 は `zip` クレートの CP437 の解釈のまま（並びが崩れる恐れ）。S6 で文字コードの推定（`encoding_rs` 等）を検討 |
| HEIC の復号（tv-core は判定と寸法まで） | S6 の前に tv-mac（ImageIO の縮小しながらの復号）を作って確かめる。他 OS は libheif を検討 |
| どこでもポップアップ辞書が teraviewer の窓の上の文字を OCR で読めるか（連携なしの現状） | S0 か S7 で試す |
| iCloud Drive の「最適化」でディスクに無いファイルを開いたときの挙動（ダウンロードの待ち） | S10 で確かめる |
| 実物の PDF（スキャンした本・数千ページ・フォントを埋め込んだ日本語・縦書き・フォーム・壊れた xref）での PDFium の描画・文字の抽出・時間 | S3 は作った素材だけ（§8.9）。利用者の PDF には触れていない。S8 で手元の PDF を開いて確かめる |
| 縦書きの日本語の PDF で、文字の抽出の順と行をまたぐ検索（S3 は横書きでだけ確かめた） | S8 で確かめる |
| 始まった PDFium の描画を途中で止める方法（S3 は締め切りで待つのをやめるだけ。§8.9） | 重いページで時間の上限を超えることがあれば、S8 で `FPDF_RenderPageBitmap_Start` の途中で止める描画（pdfium-render は高水準の API を持たない）を検討する |
| PDFium のライブラリの .app への同梱と署名（`Contents/Frameworks`）、iOS の静的リンク | S5（macOS）・iOS 版の段階で確かめる |
| iCloud Drive・Google Drive・OneDrive・Dropbox・Syncthing が実際に作る衝突の複製の名前と、同期ファイル（`.teraviewer/sync/`）の運ばれ方（隠しフォルダを同期するか、書きかけを見せないか） | S4 は作った名前（`(conflicted copy …)`・` 2`）でだけ確かめた。S11 で実物の 2 台で確かめる |
| 時計が大きくずれた 2 台での併合（§4.3 の時刻の決め方）、同期ファイルを数千冊・数年分ためたときの大きさ | S11 で確かめる |
| 実物の本での走査と表紙（大きな zip・rar の初回の走査、表紙の画像が大きい EPUB、HEIC だけの束を tv-mac で表紙にする） | S4 は作った素材だけ（§11.2）。S5 で利用者の本のフォルダで確かめる（読み取り専用） |
| 書籍 ID の衝突（先頭と末尾が同じ別の本）が実物で起きるか | S4 は作った素材だけ。zip・EPUB は末尾の中央ディレクトリに全項目の CRC が入るので、中身が違えば速い ID も違う（§12）。PDF・画像で起きるかは未確認 |

---

## 7. ユーザー要望

追加された要望は §8 のステップに割り当てる。

### 7.1 ユーザーによる要望（WISHLIST.md）

要望の原文は、プロジェクト直下の [WISHLIST.md](WISHLIST.md) にユーザーが書く。書式は1行に1要望を書き、行頭にハイフン（`- `）を付けない。要望と要望の間に空白行を1行挟む。補足がある場合は、空白行を挟まずに改行し、半角スペース2つで字下げしたうえで `- ` を付けた入れ子の箇条書きにする（タブや、ハイフンなしの字下げは Markdown のプレビューで前の行とつながるため使わない）。優先度を付けたいときは末尾に「：必須／高／中／低」と書く。

### 7.2 管理ルール

- WISHLIST.md を元に1行1要望。ID は `R-連番`。ID が重複したら AI が振り直し、備考に元の番号を残す。要望の原文は書き換えない。
- チャットで受けた依頼は WISHLIST.md に1項目足してから 7.3 に転記する（備考に「チャットでの依頼を転記」）。
- 優先度: `必須`（無いと使わない）／`高`／`中`／`低`。WISHLIST に指定が無いものは AI が仮に付けた（利用者が変えてよい）。
- 状態: `未着手`／`検討中`／`計画済`（§8 のステップに割り当て済）／`完了`／`見送り`／`将来`（対応 OS の拡張の段階で扱う）。

### 7.3 AI が管理する要望一覧

2026-12-09 に WISHLIST.md の全 43 件を転記した。EPUB・画像・PDF の補足は1項目ずつ ID を振った。

| ID | 要望 | 優先度 | 状態 | 対応ステップ | 備考 |
|---|---|---|---|---|---|
| R-001 | EPUB、画像、PDFのビューワー | 必須 | 計画済 | S1〜S8 | 全体の目的 |
| R-002 | Rust製で、軽量かつ軽快に動作する | 必須 | 計画済 | S0（以降の全ステップで計測） | §11.1 の上限で判定 |
| R-003 | macOSに対応。将来的にiOS、Windows、Android、Linuxにも対応予定 | 必須（macOS）／将来（他 OS） | 計画済 | S0（技術選定）、S13（macOS 版の完成）、他 OS は将来 | 他 OS は §8.2 の「将来」 |
| R-004 | 連続スクロール、単ページ、見開き、左開きと右開きを切り替えられる | 必須 | 計画済 | S6（画像）、S7（EPUB）、S8（PDF） | 表示の仕組みは形式ごと。設定は本ごとに覚える。S4 で本ごとの表示設定（単ページ・見開き・連続、右開き・左開き、縦書き・横書きの上書き、余白削除）の保存を作った（§8.10） |
| R-005 | iCloud Drive、Google Drive、OneDriveなどのクラウドストレージとsmbに対応 | 高 | 計画済 | S1（保管場所の抽象）、S10 | 方式は §9.1 Q4（SMB は内蔵、クラウドは OS のフォルダ）。S1 で保管場所の trait（一覧・メタデータ・全体と範囲の読み出し）とローカルの実装を作った（§8.7）。rar は実体のパスが要る（SMB では要対策） |
| R-006 | 読書箇所を記録し、複数デバイス間で同期可能 | 高 | 計画済 | S4（記録）、S11（同期） | 方式は §9.1 Q3（ドットファイル）。S4 で記録（EPUB は CFI＋章＋進み具合、PDF・画像はページ＋ページの中の位置。ライブラリの SQLite に書籍 ID ごと）と、同期ファイル（`.teraviewer/sync/<端末 ID>.json`）の形式・読み書き・併合、`tv pos`・`tv sync` を作った（§4.3・§8.10）。画面と自動の同期は S11 |
| R-007 | どこでもポップアップ辞書と連携し、マウスオーバーやタップで単語の意味をすぐに調べられる | 中 | 計画済 | S12 | 連携先は利用者自作の mouse-dict-ocr。OCR を省く（§9.1 Q2） |
| R-008 | 表紙をアイコンとして表示し、ライブラリ形式で管理可能 | 必須 | 計画済 | S4（表紙の取り出し）、S5（画面） | S4 でライブラリ（SQLite。フォルダ・差分の走査・並べ替えと絞り込み）、表紙のサムネイル（長い辺 512 px の JPEG。EPUB の表紙・束の最初のページ・PDF の 1 ページ目）と書籍 ID ごとのキャッシュ（合計の上限・古いものから整理）、`tv lib` を作った（§8.10）。画面は S5 |
| R-009 | リストでファイルを表示するモードに切り替えられる | 高 | 計画済 | S5 | |
| R-010 | ダークモードとライトモードを切り替え可能 | 高 | 計画済 | S5（アプリ）、S7（本文の配色） | 既定は OS に合わせる |
| R-011 | zipとrar形式の圧縮ファイルを解凍せずに閲覧可能 | 必須 | 計画済 | S1、S6（画面） | S1 でコアは済んだ（zip・rar をディスクに展開せずページごとにメモリへ読む。zip 爆弾・`../` の対策、`tv info`・`tv page`。§8.7）。画面で読めるのは S6 |
| R-012 | モバイルデバイスで、縦と横の両方の向きに対応 | 将来 | 将来 | 将来（iOS・Android 版） | 縦横で単ページ／見開きを自動で切り替える設計を S6 で入れておく |
| R-013 | 全画面モードを搭載し、メニューバーやツールバーを非表示にできる | 高 | 計画済 | S6 | |
| R-014 | EPUB: EPUB 2.0、EPUB 3.0に対応 | 必須 | 計画済 | S2（解析）、S7（表示） | S2 で解析を作った（OCF・OPF の metadata・manifest・spine・rendition、固定レイアウト、表紙、資源を返す仕組み、`tv info`・`tv cover`。§8.8）。表示は S7 |
| R-015 | EPUB: EPUBの目次を表示可能 | 必須 | 計画済 | S2（nav・NCX の解析）、S7 | S2 で nav（toc・page-list・landmarks）と NCX（navMap・pageList）・guide を同じ木の型にし、href を spine の位置と断片に解決した（`tv toc`。§8.8）。画面は S7 |
| R-016 | EPUB: 日本語の縦書きと横書きを切り替え可能 | 必須 | 計画済 | S2（既定値の推定）、S7 | 本の指定を既定にし、利用者が上書きできる。S2 で既定値の推定（CSS の writing-mode と page-progression-direction）と、上書きに使う CSS（`direction::override_css`）を作った（§8.8）。切り替えの画面は S7 |
| R-017 | EPUB: ルビを表示可能 | 必須 | 計画済 | S7 | |
| R-018 | EPUB: 埋め込みフォントと外部フォントの両方に対応 | 高 | 計画済 | S2（難読化の復号）、S7 | 難読化されたフォント（IDPF・Adobe 方式）の復号を S2 で作った（それ以外の暗号化は DRM として開かない。§8.8）。表示は S7 |
| R-019 | EPUB: EPUBの画像を表示可能 | 必須 | 計画済 | S7 | |
| R-020 | EPUB: EPUBの注釈を表示可能 | 中 | 計画済 | S7 | 脚注（`epub:type="noteref"`）をポップアップで出す |
| R-021 | EPUB: EPUBのリンクをクリック可能 | 高 | 計画済 | S7 | 本の中のリンクは移動、外部リンクは既定のブラウザー |
| R-022 | EPUB: EPUBのCSSを適用可能 | 必須 | 計画済 | S7 | |
| R-023 | EPUB: 余白や行間を調整可能 | 高 | 計画済 | S7 | |
| R-024 | EPUB: EPUBのページ番号を表示可能 | 中 | 計画済 | S7 | `page-list` があればそれ、無ければ表示上のページ数。S2 で page-list（nav）・pageList（NCX）の解析は済んだ |
| R-025 | EPUB: 時計を表示可能 | 低 | 計画済 | S7 | |
| R-026 | EPUB: EPUBの文章を検索可能 | 高 | 計画済 | S2（本文の抽出）、S7（画面） | S2 で本文の抽出（ルビの rt・rp を除く。壊れた HTML は寛容に読む）、位置の手掛かり、NFKC で大文字小文字・全角半角を同一視する検索、`tv text`・`tv search` を作った（§8.8）。画面は S7 |
| R-027 | EPUB: EPUBの文章をコピー可能 | 高 | 計画済 | S7 | |
| R-028 | EPUB: EPUBの文章をハイライト可能 | 中 | 計画済 | S4（保存）、S9（画面） | 位置は EPUB CFI（Canonical Fragment Identifier）で持つ。S4 で保存（CFI の範囲・色・メモ・抜き書き・削除の印）、CFI の解析と比較、`tv hl` を作った（§8.10）。画面は S9 |
| R-029 | 画像: JPEG、PNG、GIF、BMP、TIFF、HEICなどの画像形式に対応 | 必須 | 計画済 | S1（判定・寸法）、S6（表示） | S1 で先頭のバイトでの判定（JPEG・PNG・GIF・BMP・TIFF・WebP・HEIC・AVIF）、復号せずに寸法、縮小しながらの復号（HEIC・AVIF 以外）を作った。HEIC の復号は tv-mac（ImageIO）に回す（§6） |
| R-030 | 画像: 画像の拡大縮小が可能 | 必須 | 計画済 | S6 | |
| R-031 | 画像: 自動で画像の余白を削除して画面いっぱいに表示可能 | 高 | 計画済 | S1（余白の検出）、S6 | 検出の仕組みは PDF（R-043）と共通。S1 で検出（白・黒の帯、ノイズ・ページ番号を無視）と `tv page --crop` を作った（§8.7）。実物の漫画での確かめは S6 |
| R-032 | 画像: 画像の色調補正が可能 | 中 | 計画済 | S9 | |
| R-033 | 画像: 画像のフィルタリングが可能 | 中 | 計画済 | S9 | 内容（シャープ・ノイズ除去等）は S9 の前に確認 |
| R-034 | 画像: 画像の先読みが可能 | 必須 | 計画済 | S1（先読みのキャッシュ）、S6 | 量の上限は §11.1。S1 でバイト数の上限つき LRU と裏のスレッドの先読み（前 1・先 3 枚、飛んだら古い依頼を取り消す）を作った（§8.7・§11.2） |
| R-035 | PDF: PDF 1.7に対応 | 必須 | 計画済 | S3（描画）、S8（表示） | S3 で PDFium（`pdfium-render`、ライブラリは実行時に読む）の層 `tv-pdf` を作った。保管場所から範囲の読み出しで開く、パスワード付きは `Error::Password`、指定の幅・高さで描く（72 dpi に落とさない）、注釈を描くかを選べる、時間・画素数の上限、`tv info`・`tv page`（§8.9）。画面は S8 |
| R-036 | PDF: PDFの目次を表示可能 | 高 | 計画済 | S3（しおりの取得）、S8 | S3 でしおりの木（名前・行き先のページと位置・子）を取り出した。EPUB の目次と同じ形の別の型（`OutlineEntry`）。`tv toc`（§8.9） |
| R-037 | PDF: PDFの注釈を表示可能 | 中 | 計画済 | S8 | PDF の中の注釈を表示する（編集はしない。§4.1）。S3 で下準備（注釈の一覧: 種類・矩形・内容・作者・四辺形・色、描画で注釈を出すかの指定、`tv annots`。§8.9） |
| R-038 | PDF: PDFのリンクをクリック可能 | 高 | 計画済 | S3、S8 | S3 でページの中のリンク（矩形と、本の中の行き先・外部の URL・対応しない動作）を取り出した。`tv links`（§8.9）。押す画面は S8 |
| R-039 | PDF: PDFのページ番号を表示可能 | 中 | 計画済 | S3（ページラベル）、S8 | S3 でページラベル（`/PageLabels`。ローマ数字・接頭辞を含む）を取り出した（§8.9） |
| R-040 | PDF: PDFの文章を検索可能 | 高 | 計画済 | S3（文字の抽出）、S8 | S3 で文字の抽出と、EPUB と同じ NFKC の同一視の検索（行の折り返しをまたいで当たる）、当たった所の矩形、`tv text`・`tv search`（§8.9）。画面は S8 |
| R-041 | PDF: PDFの文章をコピー可能 | 高 | 計画済 | S8 | S3 で文字ごとの矩形（選択に使う）を作った（§8.9） |
| R-042 | PDF: PDFの文章をハイライト可能 | 中 | 計画済 | S4（保存）、S9（画面） | ファイルには書かない（§4.1）。S4 で保存（ページ＋文字の番号の範囲＋矩形・色・メモ・削除の印）と `tv hl` を作った（§8.10）。画面は S9 |
| R-043 | PDF: 自動でPDFの余白を削除して画面いっぱいに表示可能 | 高 | 計画済 | S3、S8 | R-031 と共通の検出（`tv_core::crop`。S1 で作った）。S3 で小さく描いて検出し、切り抜いた後が指定の大きさになるように範囲だけを描く仕組みと `tv page --crop` を作った（§8.9） |

---

## 8. 実装ステップ

設計日: 2026-12-09。§2〜§7 を元に設計した。S0 の結果でフロントエンドが決まったら、S5 以降の具体（クレート名・画面の作り方）を書き直す。

### 8.1 構成

```text
teraviewer/                Cargo ワークスペース
├── crates/tv-core/        GUI・OS 非依存のコア（入れ物・EPUB・画像・検索の正規化・ライブラリ・読書位置・同期の併合）
├── crates/tv-pdf/         PDF（PDFium を実行時に読み込み、専用のスレッドで呼ぶ。S3 で作った。§8.9）
├── crates/tv-mac/         macOS 固有の処理（HEIC の復号、ブックマーク付きのファイルアクセス、辞書の連携）。S1 以降で必要になったら作る
├── crates/tv-cli/         コアを操作する CLI（`tv info|page|flip` は S1、`toc|text|search|cover` と EPUB の `info` は S2、PDF の対応と `links|annots` は S3、`lib|pos|hl|sync` は S4 で作った）
├── crates/tv-app/         Tauri 2 のアプリ（S5 で作る。default-members には入れない）
├── ui/                    WebView の画面（素の HTML/JS/CSS。読書画面のページ割りの JS もここ）
└── vendor/pdfium/         PDFium のビルド済みライブラリ（`scripts/fetch_pdfium.sh` が置く。.gitignore で除く）
```

- 依存の向き: フロントエンド → tv-mac・tv-pdf → tv-core、tv-cli → tv-pdf → tv-core。tv-core が PDF を読む所（ライブラリの走査・表紙）は、tv-pdf の `PdfiumHandler` を `tv_core::inspect::PdfHandler` として受け取る（S4）。
- 既定のビルド対象（`default-members`）は GUI を含まないクレート（tv-core・tv-pdf・tv-cli）にする。tv-pdf のテストには PDFium のライブラリが要る（§8.9）。

### 8.2 ステップ一覧

| Step | 内容 | 主な要望 | 完了条件 | 版 |
|---|---|---|---|---|
| S0 | 【完了 v0.2.0】土台の計測と技術の確定。候補（Tauri 2／SwiftUI＋Rust）ごとに最小の画面（空の窓・縦書きとルビの EPUB の1章・4K の画像・PDF の1ページ）を作り、メモリ・初回描画・無操作時の CPU・バイナリの大きさ・ページめくりの時間を計測。参照アプリ（ブック・プレビュー）の同じ条件の値も比較の基準として測る | R-002、R-003 | §11 に記録。§1.3 を確定 | 0.2.0 |
| S1 | 【完了 v0.3.0】コア: 保管場所の抽象（一覧・読み出し・範囲の読み出し。§9.1 Q4）、本の入れ物（単体ファイル・フォルダ・zip・rar）、項目の自然順の並べ替え、画像の形式の判定と寸法、余白の検出、先読みのキャッシュ（上限つき）。CLI の `tv info`・`tv page` | R-011、R-029、R-031、R-034 | 単体テスト（壊れた zip・zip 爆弾・`../` を含む名前を含む）が通る | 0.3.0 |
| S2 | 【完了 v0.4.0】コア: EPUB の解析（OCF・OPF・spine・nav・NCX・page-list・`page-progression-direction`・書字方向・難読化フォント）、本文の文字の抽出（検索用）、資源を返す仕組み。CLI の `tv toc`・`tv text` | R-014、R-015、R-018、R-026 | EPUB 2・3 の見本で単体テストが通る | 0.4.0 |
| S3 | 【完了 v0.5.0】コア: PDF（S0 で選んだ仕組み）。ページの描画、しおり（目次）、リンク、ページラベル、文字の抽出、余白の検出 | R-035、R-036、R-038、R-039、R-040、R-043 | 単体テストと CLI での描画の確認 | 0.5.0 |
| S4 | 【完了 v0.6.0】コア: ライブラリと読書の記録。書籍の ID（§4.2）、表紙の取り出しとキャッシュ、読書位置（EPUB は CFI、PDF・画像はページ）、ハイライトの保存、同期用の記録の形式と併合 | R-006、R-008、R-028、R-042 | 併合（同時の更新・削除）の単体テストが通る | 0.6.0 |
| S5 | GUI の骨格: ライブラリの窓（表紙のグリッド／リスト、フォルダの追加）、ライト／ダーク、版の表示、読書の窓を開く。`.app` にして `/Applications` に入れる | R-008、R-009、R-010 | 画面の確認。ここから毎回入れ替える | 0.7.0 |
| S6 | 画像（漫画）の表示: 単ページ・見開き・連続スクロール、左開き／右開き、拡大縮小、余白の自動削除、先読み、全画面 | R-004、R-013、R-029〜R-031、R-034 | 400 回連続のページめくりの取りこぼし 0、§11.1 の上限 | 0.8.0 |
| S7 | EPUB の表示: ページ割り、縦書き／横書き、ルビ、フォント、CSS、画像、脚注、リンク、余白・行間、ページ番号、時計、目次、検索、コピー、本文の配色 | R-004、R-010、R-014〜R-027 | 縦書きの日本語の本・横書きの英語の本で画面の確認 | 0.9.0 |
| S8 | PDF の表示: 単ページ・見開き・連続、目次、注釈、リンク、ページ番号、検索、コピー、余白の自動削除 | R-004、R-035〜R-041、R-043 | 画面の確認と §11.1 | 0.10.0 |
| S9 | ハイライト（EPUB・PDF）の画面と、画像の色調補正・フィルター | R-028、R-032、R-033、R-042 | 画面の確認 | 0.11.0 |
| S10 | クラウドストレージと SMB（§9.1 Q4）。クラウドのフォルダのダウンロード待ちの表示、SMB の接続の内蔵（パスワードはキーチェーン）、名前の正規化 | R-005 | iCloud Drive・Google Drive・OneDrive・NAS の実物で開く | 0.12.0 |
| S11 | 読書位置・ハイライトの端末間の同期（§9.1 Q3。本のフォルダの `.teraviewer/` に端末ごとの記録を置いて併合） | R-006 | 2つの環境（2台目が無ければ別ユーザーの環境）で引き継げる | 0.13.0 |
| S12 | どこでもポップアップ辞書との連携（§9.1 Q2。カーソルの下の単語を mouse-dict-ocr に直接渡し、OCR を省く） | R-007 | EPUB・PDF の文字のホバーで、OCR を通らずに意味が出る | 0.14.0 |
| S13 | 日常使いの開始（仕上げ・不具合の修正・長時間のメモリの確認） | R-003 | 1 週間の日常使いで大きな不具合が無い | 1.0.0 |
| 将来 | iOS・Android（縦横の向き R-012、タップ）、Windows・Linux | R-003、R-012 | ― | ― |

### 8.3 順序の根拠

- S0 を最初に置く: 「軽量かつ軽快」（R-002）が中心の要望で、しかも将来の対応 OS（R-003）がフロントエンドの選択を大きく左右する。土台のコストと各候補の長所・短所を実測してから決める。
- S1〜S4（コア）を GUI より先に置く: 壊れたファイル・悪意のあるファイルを扱う解析は、単体テストで固めてから画面につなぐ。コアは全 OS で共通に使うので、ここを厚くするほど将来の移植が軽くなる。
- 画像（S6）を EPUB（S7）より先にする: 仕組みが単純で、表示モード（単ページ・見開き・連続・左右の開き）の土台を先に作れる。EPUB・PDF は同じ表示モードの考え方を使う。
- 最小実用版: S6 の時点で「ライブラリから漫画（画像の zip・rar）を読む」、S7 で EPUB、S8 で PDF が日常に使える。
- クラウド・同期・辞書（S10〜S12）は、ローカルで読めるようになってから足す。macOS ではクラウドのフォルダも SMB も（Q4 で推奨の方式なら）普通のフォルダとして S5 から開ける見込み（推測。S10 で確かめる）。

### 8.4 S0 の詳細

- 試作: `prototypes/s0-tauri/`（Tauri 2、素の HTML/JS）と `prototypes/s0-swiftui/`（SwiftUI＋WKWebView＋PDFKit＋ImageIO、Rust は素の C ABI と UniFFI を比較）。どちらも同じ素材（青空文庫「羅生門」の縦書き・ルビの XHTML、4K の JPEG・HEIC、PDF）で、空の窓・EPUB・画像・PDF の4画面を作った。2つのサブエージェントが並行して作ったため、計測は互いのビルドと重なった高負荷の中（負荷平均 3〜62）の値。
- 決定: Tauri 2（§1.3）。PDF は PDFium（`pdfium-render`。めくり 1 ms、pdf.js は先読みでフレームが 31 ms に延びた）。画像は WebView に原寸で渡さない（`<img>` の原寸の表示は JPEG 38 ms・HEIC 107 ms／めくり、メインスレッドの復号は 100〜160 ms 止まる）。S0 では Web Worker での復号で 1 ms／めくりにできたが、メモリのピークが 300 MB を超えたので、S1・S6 では Rust 側で画面の大きさに縮小しながら復号して渡す（推測。未計測）。
- 他 OS（資料と推測）: 画面・ページ割りの JS・Rust のコア・PDFium は共通。OS ごとに分かれるのは、カスタム URL スキームの形（Windows・Android は `http://<scheme>.localhost`）、HEIC の復号（WebView に任せられるのは Apple の OS だけ）、PDFium の同梱の仕方、Chromium と WebKit の縦書きのページ割りの差。
- 制限: ブックの値は測っていない（実データのある利用者のブックを起動しないため）。前面の窓でのフレームの間隔、表紙 1,000 冊のライブラリは未計測（S5 で測る）。1 GB の zip は S1 で計測した（§11.2）。

### 8.5 計測の仕組み

- 環境変数 `TERAVIEWER_MEASURE=1` で、起動から最初の描画までの時間・ページめくりの時間を標準エラーに出す仕組みを S0 から入れる。
- メモリは `footprint -p <pid>` の phys_footprint。WebView を使う場合は WebContent のプロセスも足して数える。

### 8.6 流用元と実装メモ

| 対象 | 流用元・方針 |
|---|---|
| zip | **採用（S1）** `zip` 9.9.0（MIT）。`default-features = false` に `deflate-flate2-zlib-rs`（Deflate の読み書き。flate2＋zlib-rs、純 Rust）だけを足した。理由: 漫画の zip は無圧縮か Deflate がほとんどで、AES・bzip2・LZMA・zstd 等の既定の機能は要らない。中央ディレクトリと必要な項目だけを `Read + Seek` で読むので、1 GB の zip も 2 ms で開ける（§11.2） |
| rar | **採用（S1）** `unrar` 0.5.8。クレート（`unrar`・`unrar_sys`）は MIT OR Apache-2.0。同梱の unRAR の C++ のソースは unRAR の独自ライセンス（`unrar_sys/vendor/unrar/license.txt`）: RAR 互換の圧縮ソフトの開発・RAR の圧縮方式の再現に使わない限り、どのソフトにも無償で組み込め、配布もできる。改変したソースを配布するときはその段落を含める。個人用の閲覧ソフトの用途は問題ない（AI の解釈）。ビルドは `cc` で C++ を Xcode の clang でコンパイルし、追加の設定は不要だった（初回のリリースビルドで約 30 秒）。制約: unRAR はファイルのパスでしか開けない（`Read + Seek` を渡せない）ので、rar は実体のパスがある保管場所でだけ開ける。また先頭から順にたどる仕組みなので、ページを読むたびに開き直して目的の項目まで進む（solid 書庫では前の項目の展開も要る。未計測） |
| EPUB の解析 | **採用（S2）** 自作＋`quick-xml` 0.42.0（MIT、`default-features = false`。依存は memchr だけで、memchr は S1 で既に入っていた）。理由: ストリーム型で DTD の実体・外部実体を展開せず（XXE・billion laughs の対策が要らない）、木を作る・作らないを自分で選べる（本文の抽出は木を作らずに流す）。`roxmltree` は DTD を既定で拒み（`<!DOCTYPE html>` の付いた XHTML が読めない）、許すと DTD の実体を展開するので採らなかった。`epub` クレート等は、nav・page-list・rendition・難読化フォント・寛容な HTML の読み取りを揃えたものが無く、使わなかった。壊れた HTML は自前の寛容な字句解析（`epub::markup`）で読む（HTML5 の解析器 `html5ever` は依存が大きく見送った） |
| SHA-1 | **採用（S2）** `sha1` 0.11.0（RustCrypto、MIT/Apache-2.0、`default-features = false`）。IDPF 方式の難読化フォントの鍵を作るためだけ。新たに入ったのは digest・block-buffer・crypto-common・hybrid-array・typenum・cpufeatures 等（いずれも RustCrypto の小さなクレート） |
| EPUB のページ割り | foliate-js（MIT、縦書き・CFI・検索を持つ）を候補として S0 で試す。自作なら CSS の段組み |
| PDF | **採用（S3）** `pdfium-render` 0.9.7（MIT/Apache-2.0。`=0.9.7` に固定、`default-features = false` に `pdfium_latest`・`thread_safe`）＋ PDFium のビルド済みライブラリ（bblanchon/pdfium-binaries の chromium/8179、BSD-3-Clause/Apache-2.0。`pdfium_latest` の関数の定義と同じ版）。ライブラリは実行時に読み込む（`libloading`）。`image` の機能は使わない（描画の結果は RGBA のバイト列で受ける）。`thread_safe` は関数ごとにロックを取るが、外すと 0.9.7 は `FPDF_InitLibrary` を呼ばずに落ちる（§12）。MuPDF は AGPL のため使わない。PDFKit は Apple の OS だけなので採らない（§1.3） |
| 画像 | **採用（S1）** `image` 0.25.10（MIT/Apache-2.0）。`default-features = false` に `png`・`gif`・`bmp`・`tiff`・`webp`（いずれも純 Rust）。rayon と、使わない形式（AVIF・EXR・QOI 等）を外した。JPEG は `jpeg-decoder` 0.3.2（MIT/Apache-2.0、`default-features = false` で rayon なし）: DCT の縮小（1/2・1/4・1/8）で復号できるため（`image` 0.25 の JPEG は zune-jpeg で、縮小しながらの復号を持たない）。jpeg-decoder は保守のみの状態（新機能は入らない）だが、JPEG の仕様は変わらないので受け入れる。HEIC・AVIF は判定と寸法（ISOBMFF の `ispe`・`irot` を自前で読む）だけで、復号は tv-mac の ImageIO に回す |
| Unicode の正規化 | **採用（S1）** `unicode-normalization` 0.1.26（MIT/Apache-2.0）。名前を NFC にしてから比べる |
| 自然順の並べ替え | 自作（`tv_core::natord`。数字を数として比べ、全角の数字も数とみなし、NFC に正規化してから比べる） |
| テストの素材 | `jpeg-encoder` 0.7.1（MIT/Apache-2.0）。dev-dependencies だけ（製品のバイナリには入らない）。JPEG の素材をテストの中で作る。S4 で通常の依存に移した（下の「表紙」） |
| ライブラリ・読書の記録 | **採用（S4）** `rusqlite` 0.43.0（MIT。`default-features = false` に `bundled`）。理由: §9.1 Q6 の SQLite。`bundled` で SQLite 本体（`libsqlite3-sys` 0.40.0 が同梱する C のソース。パブリック ドメイン）を一緒にビルドし、OS の SQLite の版に左右されないようにした（iOS・Windows・Android でも同じ版）。既定の機能の `cache`（hashlink。文の使い回し）と `ffi-sqlite-wasm-rs`（wasm 用）は外した。新たに入ったのは rusqlite・libsqlite3-sys・fallible-iterator・fallible-streaming-iterator・smallvec |
| JSON | **採用（S4）** `serde` 1.0.229（`derive`）・`serde_json` 1.0.157（MIT/Apache-2.0）。理由: 同期ファイル（§4.3）と、ライブラリに入れる記録の値（位置・設定・ハイライトは JSON の文字列で列に入れ、項目を足してもスキーマを変えずに済むようにした）。同期ファイルは `serde_json::Value` で受けてから記録ごとに読む（1 件の壊れで全体を捨てない）。新たに入ったのは serde・serde_core・serde_derive（とその syn 3）・serde_json・itoa・zmij（浮動小数点数の書き出し） |
| 書籍 ID のハッシュ | **採用（S4）** `sha2` 0.11.3（RustCrypto、MIT/Apache-2.0、`default-features = false`）。S2 の `sha1` と同じ digest 0.11 を共有するので、増えたのは sha2 だけ。暗号の強さは要らないが、衝突しにくく、全 OS で同じ値になり、速い（1 冊 128 KiB で 0.1 ms 未満の見込み。推測） |
| 表紙 | **採用（S4）** サムネイルの書き出しに `jpeg-encoder` 0.7.1（依存なし、純 Rust）を通常の依存に移した。PNG（`image` の png）より 1 枚が小さい（長い辺 512 px で平均 33 KB。§11.2）。`image` の jpeg の機能（zune-jpeg）は足していない。縮小は `image::imageops::resize`（三角フィルター） |

依存を足した影響（S1）: tv-core の通常の依存は 56 クレート（tv-core を含む）。`tv`（tv-cli のリリースビルド）は 427,376 バイト（v0.2.0）→ 2,404,640 バイト（v0.3.0、2.3 MiB）。§11.1 のバイナリの上限（30 MB）の中。

依存を足した影響（S2）: `quick-xml`・`sha1` で tv-core の通常の依存は 56 → 64 クレート（`cargo tree -e normal` の重複を除いた数。tv-core を含む）。`tv` は 2,404,640 バイト（v0.3.0）→ 2,715,840 バイト（v0.4.0、2.6 MiB。EPUB の解析・CLI の追加を含めて +311 KB）。

依存を足した影響（S4）: tv-core の通常の依存は 64 → 78 クレート（`cargo tree -e normal -p tv-core` の重複を除いた数。足したのは fallible-iterator・fallible-streaming-iterator・itoa・jpeg-encoder・libsqlite3-sys・rusqlite・serde・serde_core・serde_derive・serde_json・sha2・smallvec・syn 3・zmij）。tv-pdf は 77 → 91。`tv`（リリース）は 4,222,704 バイト（v0.5.0）→ 6,823,776 バイト（v0.6.0、6.5 MiB。+2.6 MB）。内訳は測っていないが、大半は同梱の SQLite と推測（serde_json・ライブラリ・CLI を含む）。§11.1 の上限（30 MB）の中。`libsqlite3-sys` の C のビルドで、リリースの作り直し（`tv` まで、`-j 4`）は 41 秒だった。

依存を足した影響（S3）: tv-core は 64 クレートのまま（PDFium は tv-pdf に閉じた）。tv-pdf の通常の依存は 77 クレート（tv-core の 64 に pdfium-render・libloading・bytes・itertools・either・utf16string・byteorder・vecmath・piston-float・maybe-owned・once_cell・log と tv-pdf 自身の 13 を足した数）。`tv` は 2,715,840 バイト（v0.4.0）→ 4,222,704 バイト（v0.5.0、4.0 MiB。+1.44 MiB。PDF の層と CLI を含む）。PDFium のライブラリ（`libpdfium.dylib` 7,579,216 バイト、7.2 MiB）は別のファイルで、§11.1 のバイナリの上限の外（Q9 で同梱を決めた分）。pdfium-render と tv-pdf の作り直しは、デバッグで 4.9 秒、リリース（thin LTO、`tv` まで）で 23.9 秒（`-j 4`）。

### 8.7 S1 の詳細

作ったもの（`crates/tv-core/src/`。tv-core は GUI・OS 非依存、`unsafe` なし、失敗は独自のエラー型 `tv_core::Error`）:

| モジュール | API | 内容 |
|---|---|---|
| `storage` | `trait Storage`（`list`・`metadata`・`open`（`Read + Seek`）・`read_all`・`read_range`・`local_path`）、`LocalStorage` | 保管場所の抽象（§9.1 Q4）。パスは保管場所の中の相対パス（`/` 区切り）で、`..`・絶対パス・ドライブ名は `InvalidPath`。書き込み・移動・削除の操作は持たない（§4.1）。S10 で SMB の実装を足す |
| `book` | `book::open(storage, path, Limits)`・`open_local(path, Limits)`、`trait Container`（`kind`・`pages`・`read_page`・`read_page_prefix`）、`ImageBook`・`FolderBook`・`ZipBook`・`RarBook` | 本の入れ物。種類は拡張子ではなく先頭のバイトで決める（`PK\x03\x04`→zip、`Rar!\x1a\x07`→rar、画像の印→単体の画像、フォルダ→フォルダ）。展開してディスクに書かず、ページごとにメモリへ読む |
| `natord` | `natural_cmp`・`natural_cmp_path`・`nfc` | 自然順。パスは部分ごとに比べ、同じ階層ではファイルをフォルダより先に並べる |
| `img` | `detect`（形式）、`probe`（寸法）、`decode(bytes, DecodeOptions)`→`DecodedImage`（RGBA 8 ビット）、`probe_page` | 形式は JPEG・PNG・GIF・BMP・TIFF・WebP・HEIC・AVIF を判定。寸法は JPEG（SOF と EXIF の向き）と HEIC（`pitm`・`ipma`・`ispe`・`irot`）を自前で、ほかは `image` の各形式のヘッダーで読む（先頭 256 KiB、足りなければ全体）。復号は画面の大きさ（幅・高さの上限）に縮小して返し、EXIF の向きを当てる |
| `crop` | `detect_content(rgba, w, h, CropOptions)`→`Option<Rect>` | 余白の検出（R-031・R-043 共通）。方法はモジュールの冒頭に書いた |
| `cache` | `PageCache::new(book, CacheOptions)`・`request(i)`・`get(i)`・`get_blocking(i, timeout)`・`set_decode_options` | 先読み（R-034）。既定は前 1 枚・先 3 枚、復号のスレッド 2 本、上限 96 MiB |

安全策（§5）の実装:

- 上限（`book::Limits` の既定）: 項目の数 10 万、1 ページの展開後の大きさ 256 MiB、フォルダの深さ 16。zip は申告の大きさで先に断り、申告が嘘でも上限＋1 バイトで読むのを止める。画素数の上限は 1 億 2800 万画素（`DecodeOptions::max_pixels`。ヘッダーの寸法で判定し、PNG 等は `image` の `max_alloc` も掛ける）。
- 無視する名前: `..` を含む・絶対パス・`C:` 等、`__MACOSX` の中、`.` で始まる部分（`.DS_Store`・AppleDouble の `._x.jpg`・`.git`）、`Thumbs.db`・`desktop.ini`、画像の拡張子でないもの。入れ子のフォルダの画像は含める。
- 壊れた入力: 途中で切った zip・JPEG・PNG・rar・HEIC、中身を壊した zip、申告の大きさを書き換えた zip 爆弾で、panic せずにエラー（または上限の中の結果）になることを単体テストで確かめた。
- テストは 51 件（`cargo test`）。大きな素材はテストの中で作る。rar だけは作れないので、`rar` コマンドで作った 475 バイトの見本（`crates/tv-core/tests/fixtures/sample.rar`。作り方は同じフォルダの README）を置いた。

CLI（`tv`）:

```text
tv info <パス>                                   種類・ページ数・各ページの番号・寸法・形式・名前
tv page <パス> <番号> -o <出力.png> [--width N] [--height N] [--crop]
tv flip <パス> [--width N] [--height N] [--count N] [--interval-ms N]   先読みしながら順にめくる（計測用）
```

`TERAVIEWER_MEASURE=1` で時間の内訳（開く・読む・復号・切り抜き）を標準エラーに出す。計測用の大きな zip は `cargo run --release -p tv-core --example make_bench_zip -- <出力.zip> [枚数]` で作る（リポジトリには置かない）。

制限・推測:

- HEIC・AVIF は判定と寸法だけで、復号は `Unsupported` を返す。macOS では tv-mac（ImageIO）で復号する（S6 の前に作る）。
- 余白の検出は白・黒（彩度が低く明るい・暗い）の帯だけを削る。色の付いた帯（クリーム色の紙はおおむね対象）、斜めの影、裁ち落としの辺は削らない。ページ番号の読み飛ばしは「縁から 12% 以内・太さ 3.5% 以下・横の広がり 25% 以下・後ろに 1.5% 以上の空き」の目安で、短い見出しを印とみなして削る恐れがある（推測。実物の漫画・PDF での確かめは S6・S8）。`tv page --crop` は縮小した後の画像で検出して切り抜く（切り抜いた後を指定の幅に拡大し直さない）。
- 先読み: 復号中の依頼は途中で止められない（終わった結果が新しい範囲の外なら捨てる）。本の読み出しは `Mutex` で 1 本ずつ。
- rar は実体のパスがある保管場所でだけ開ける。RAR 5 の見本でだけ確かめた（§6）。
- zip の名前が UTF-8 でないときは CP437 として読む（Shift_JIS の名前の並びは崩れうる。§6）。
- `tv flip` で間を空けずにめくり続けると、復号（4K→1920 px で約 60 ms／枚、2 本）が追いつかず待ちが出る。100 ms ごとのめくりなら 99% が 1 ms 未満（§11.2）。

### 8.8 S2 の詳細

作ったもの（`crates/tv-core/src/epub/`。GUI・OS 非依存、`unsafe` なし、失敗は `tv_core::Error`。DRM 用に `Error::Drm` を足した）:

| モジュール | API | 内容 |
|---|---|---|
| `epub` | `Epub::open(storage, path, EpubLimits)`・`open_local`・`from_reader`、`is_epub`・`is_epub_local`、`metadata`・`version`・`spine`・`manifest`・`navigation`・`direction`・`rendition`・`is_fixed_layout`・`cover`・`read_cover`・`resource`・`resource_for_url_path`・`spine_index_of`・`chapter_text`・`text_index`・`encryption`・`warnings` | 入れ物は zip（S1 の `Storage` の範囲の読み出し）と展開済みのフォルダ。`mimetype` → `META-INF/container.xml` → rootfile（OPF）の順にたどり、container.xml が無ければ浅い所の `.opf` を探す。zip の名前は NFC で引き、無ければ小文字で引く（大文字小文字を取り違えた本の対策）。`Epub` は `Send + Sync`（zip の読み出しは `Mutex` で 1 本ずつ） |
| `epub::opf` | `Package`・`Metadata`・`ManifestItem`・`SpineItem`・`Rendition`・`Layout`・`Spread`・`PageSpread`・`PageProgression` | metadata（題名は EPUB 3 の `title-type` が `main` のもの、著者、言語、識別子と一意の識別子、出版者、日付、`dcterms:modified`、`primary-writing-mode`）、manifest（href のパーセントエンコードを戻す。本の外を指すものはパス無し＋警告）、spine（`linear`、`page-progression-direction`、`page-spread-left/right`・`rendition:page-spread-center`、項目ごとの `rendition:layout-*`・`rendition:spread-*`）、rendition（`layout`・`spread`・`orientation`。EPUB 2 の `<meta name="fixed-layout">` と Apple の `com.apple.ibooks.display-options.xml` も固定レイアウトとみなす）、guide。表紙は `properties="cover-image"` → `<meta name="cover">`（id、無ければ href）→ id か href に cover を含む画像（推測による最後の手段） |
| `epub::nav` | `Navigation { toc, page_list, landmarks, source }`・`TocEntry { label, href, target, kind, children }`・`Target { path, fragment, spine_index }` | EPUB 3 の nav（`epub:type` と ARIA の `doc-toc`・`doc-pagelist`）を優先し、目次が無ければ NCX の navMap。page-list は nav、無ければ NCX の pageList。landmarks は nav、無ければ EPUB 2 の guide。名前からルビの rt・rp を除く。href は文書の位置から解決し、spine の位置と断片にする |
| `epub::direction` | `Direction { writing_mode, writing_mode_source, progression, progression_source }`・`WritingMode`・`DirectionSource`・`override_css` | 書字方向の推定（下記） |
| `epub::crypto` | `Encryption`・`Obfuscation`・`idpf_key`・`adobe_key`・`deobfuscate` | `META-INF/encryption.xml`。IDPF 方式（一意の識別子から空白を除いた文字列の SHA-1 で先頭 1040 バイトを XOR）と Adobe 方式（UUID の 16 バイトで先頭 1024 バイト）を `resource` で復号して返す。それ以外の方式が 1 つでもあれば `Error::Drm` で開かない（§2） |
| `epub::path` | `CONTENT_SECURITY_POLICY`・`Href`・`resolve_href`・`request_path`・`percent_decode`・`normalize_path`・`mime_for` | 本の中のパスの解決（相対パス・`#`・`?`・`/` 始まり・パーセントエンコード。戻してから `..` を畳み、根より上へ出るものは `InvalidPath`。`http:` 等は `Href::External`）。MIME は拡張子を優先し、知らない拡張子だけ manifest の申告（知っている型に限る）を使う |
| `epub::text` | `ChapterText { text, char_len, anchors, lenient }`・`TextAnchor { char_offset, steps, id }`・`TextIndex::search`・`SearchHit`・`normalize_for_search` | 本文の抽出と検索（下記） |
| `epub::markup`（crate の中だけ） | `parse_tree`・`parse` | XML・HTML の読み取り。厳密な XML（quick-xml）→ 読めなければ寛容な字句解析。木を作る読み手と、木を作らずに流す読み手（本文の抽出）がある |

書字方向の推定（R-016 の既定値）:

- spine の linear な本文の文書から等間隔に最大 12 個を見本にし、各文書の頭（64 KiB）から `<html>`・`<body>` の class・id・style 属性と、`<link rel="stylesheet">`・`<style>` を読む（文書全体は読まない）。
- CSS は `writing-mode`・`-epub-writing-mode`・`-webkit-writing-mode`・`-ms-writing-mode`（古い `tb-rl` 等も）を持つ規則だけを集め（`@media`・`@supports` の中も）、セレクターの最後の部分が `html`・`body`・`:root`・`*`・クラス・id で `<html>`・`<body>` に当たるものを採る。後の規則が勝つ（詳細度は見ない）。`<body>` の指定を `<html>` より、style 属性を規則より優先する。
- 文書ごとの判定の多数決（同数なら縦書き）。CSS に手掛かりが無ければ OPF の `primary-writing-mode`、それも無ければ「言語が日本語・中国語・韓国語で右開き → 縦書き（推定）」、それ以外は横書き（既定値）。
- ページの進む向きは spine の `page-progression-direction`、無ければ `primary-writing-mode` の `horizontal-rl` → 右開き、無ければ縦書き（vertical-rl）→ 右開き・横書き → 左開き（推定）。手掛かりが何も無ければ左開き（既定値）。
- 利用者の縦書き↔横書きの切り替え（S7）は、`direction::override_css(mode)` の CSS（`!important`）を画面側が本の CSS の後に足して上書きする（本のファイルは書き換えない）。利用者の ConvertEPUB（読むだけで参照）も `!important` の CSS で上書きして変換している。

本文の抽出と検索（R-026）:

- 本文は spine の XHTML（`application/xhtml+xml`・`text/html`）から取る。`rt`・`rp`・`script`・`style`・`head`・`template`・`noscript` の中を外す。ブロック要素の境目と `<br>` で改行し、ASCII の空白の並びは 1 つにまとめる（全角の空白は残す）。
- 位置の手掛かり: ブロック要素ごとに、文字の位置（Unicode のスカラー値の数）、`<html>` からの道筋（EPUB CFI の偶数の番号。`/4/2/6` → `[4, 2, 6]`）、id を持つ。S4（CFI での読書位置）と S7（検索結果へ移動）で使う。
- 検索: NFKC に正規化して小文字にしてから比べる。基底の文字と後ろの結合文字（半角の濁点・半濁点を含む）をまとめて正規化し、当たった所を元の文字の位置に戻す（「ｶﾞ」で「ガ」、「か＋゛」で「が」が当たる）。ひらがなとカタカナは区別する。索引（`TextIndex`）はメモリにだけ置き、ディスクには書かない。
- 厳密な XML で読めなければ寛容な読み方に落とす（閉じ忘れ・裸の `&`・引用符の無い属性・`<br>`。`p`・`li`・`dt`/`dd`・`tr`/`td`・`rt`/`rp` の省略された閉じタグを HTML の規則の一部に従って補う）。

安全策（§5）の実装:

- XML: DTD は読み飛ばし、外部実体・DTD で宣言した実体を展開しない。展開するのは XML の 5 つ、数値の文字参照、よく使う HTML の名前付き実体（約 60）だけで、知らない実体は `&name;` のまま文字として残す。billion laughs と XXE を単体テストで確かめた。
- 上限（`EpubLimits` の既定）: zip の項目・manifest・spine の項目 10 万、資源 1 つの展開後 256 MiB、XML・XHTML 1 つ 32 MiB、要素の入れ子 256 段、文書 1 つの節 200 万、書字方向の判定で読む CSS 1 つ 2 MiB。zip の申告の大きさが嘘でも上限＋1 バイトで止める。
- 壊れた本: OPF が無い・OPF に package が無いものは `Corrupt`。mimetype・container.xml の欠け、manifest に無い idref、本の外を指す href、読めない nav・NCX は `warnings()` に記録して続ける。読めない章（上限超えを含む）は `text_index()` の `errors` に記録して空の章にする。途中で切った・中身を壊した EPUB で panic しないことを確かめた。
- 資源: 本の外を指すパスは `InvalidPath`。MIME は拡張子を優先する（画像を `text/html` と申告されても HTML として返さない）。CSP（`CONTENT_SECURITY_POLICY`）は `default-src 'none'`・`script-src 'none'` で、本の資源（`'self'`）と `data:` の画像・CSS・フォント・音声だけを許す。

テスト: 86 件（S1 の 51 件＋S2 の 35 件、`cargo test`）。素材はテストの中で作る: EPUB 3 の nav 版（縦書き・右開き・表紙・page-list・landmarks・ルビ・パーセントエンコードの名前・難読化フォント 2 種）、EPUB 2 の NCX 版（guide・`<meta name="cover">`・壊れた HTML）、固定レイアウト（`page-spread-*`）、DRM の encryption.xml、XXE・billion laughs の OPF、container.xml の無いもの、深い入れ子、展開済みのフォルダ、途中で切った・壊した zip。羅生門（prototypes の S0 の素材）は読むだけで確かめる（無ければ飛ばす）。

CLI（`tv`）:

```text
tv info <epub>                    EPUB なら題名・著者・言語・識別子・EPUB の版・書字方向・レイアウト・章数・目次の項目数・表紙・注意
tv toc <epub>                     目次・ページ番号の一覧・ランドマーク（行き先の章と断片）
tv text <epub> [--chapter N]      本文の文字（ルビを除く）
tv search <epub> <語> [--max N]   検索（前後 12 字と、含むブロックの id）
tv cover <epub> -o <出力>         表紙の画像をそのまま書き出す
```

`tv info` は中身で EPUB かを判定し（`is_epub`）、EPUB でなければ S1 の表示にする。`TERAVIEWER_MEASURE=1` で開く・抽出・索引・検索の時間を標準エラーに出す。計測用の大きな EPUB は `cargo run --release -p tv-core --example make_bench_epub -- <出力.epub> [章=100] [1 章の字数=10000]` で作る（リポジトリには置かない）。

制限・推測:

- 書字方向の CSS の解釈は簡略化している（詳細度・子孫セレクター・`@import`・`:not()` 等を見ない）。`<html>`・`<body>` ではなく段落等の子の要素だけに縦書きを指定した本は、CSS からは判定できず、日本語で右開きなら推定で縦書き、そうでなければ横書きになる。実物の日本語の本での確かめは S7（§6）。
- XHTML の文字コードは UTF-8 と UTF-16（BOM あり）だけを扱う。Shift_JIS 等の宣言は見ずに UTF-8 として読む（壊れた所は U+FFFD。§6）。
- 位置の手掛かりの道筋は、寛容な読み方をした壊れた文書ではブラウザーが作る DOM とずれうる。文字の位置は Unicode のスカラー値の数で、JavaScript の UTF-16 の位置とは違う（S7 で変換する）。
- 検索の索引は 1 文字あたり約 12 バイトの対応表を持つ（100 万字でメモリのピーク 29 MB。§11.2）。足りなくなったら S7 で章ごとに作って捨てる等に変える。
- 固定レイアウトの各ページの大きさ（XHTML の `viewport`）は読んでいない（S7）。メディアオーバーレイ（SMIL）・EPUB 3 の collection は扱わない。
- Adobe 方式の鍵は一意の識別子、無ければ UUID の形をした識別子から作る。実物の Adobe 方式の本では確かめていない（§6）。
- CSP は S7 で iframe とカスタム URL スキームの構成を決めたら見直す（本の資源を `'self'` で許す前提。推測）。

### 8.9 S3 の詳細

作ったもの（`crates/tv-pdf/`。`unsafe` なし（pdfium-render の安全な API だけ）、失敗は `tv_core::Error`。`Error::Password`・`Error::Timeout`・`Error::Library` を足した）:

PDFium を呼ぶ層を tv-core に入れず、別のクレート tv-pdf にした理由: (1) tv-core は OS に依存させない方針で、外部のライブラリを実行時に読み込む仕組み（置き場所・リンクの仕方が OS ごとに違う。macOS は .app の `Frameworks`、iOS は静的リンク）を入れない、(2) PDFium の関数の束縛はプロセスに 1 つでスレッド安全でないため、専用のスレッドと文書の表を持つ層を独立させる、(3) tv-core のテスト（89 件、0.7 秒）を外部のライブラリなしで回せるように保つ。tv-pdf は GUI を含まず tv-cli が使うので `default-members` に入れた。

| モジュール | API | 内容 |
|---|---|---|
| `engine` | `engine()`・`PdfEngine::library`・`find_library`・`library_candidates`・`LIBRARY_ENV` | PDFium を 1 本の専用スレッド「pdfium」に閉じ込める。最初に呼んだときにライブラリを探して読み込む（`Pdfium::bind_to_library`）。開いた文書はスレッドの中の表に置き、外には番号だけを渡す。依頼には締め切りを付け、呼んだ側は締め切りで待つのをやめて `Error::Timeout`、スレッドは締め切りを過ぎた依頼を始めずに捨てる。pdfium-render の中の panic は `catch_unwind` でその依頼だけの失敗にする |
| `doc` | `PdfDoc::open(storage, path, OpenOptions)`・`open_local`・`from_bytes`、`info`・`page_count`・`page_size`・`render(i, RenderOptions)`・`outline`・`links(i)`・`annotations(i)`・`page_label(i)`・`page_labels`・`page_text(i)`・`page_plain_text(i)`・`text_index`・`search(index, 語, 最大, 前後)`・`content_rect(i, CropOptions)`、`PdfTextIndex`、`is_pdf`・`is_pdf_local` | 開いた PDF。`Send + Sync` で、どのスレッドからでも呼べる（中で PDFium のスレッドに依頼して待つ）。保管場所（S1 の `Storage`）からは範囲の読み出し（`Read + Seek`）で開き、PDFium は要る所だけを読む。捨てると PDFium の中の文書も閉じる |
| `ops`（crate の中だけ） | ― | PDFium を呼ぶ処理（PDFium のスレッドの中で動く） |
| `types` | `RectF`・`PageSize`・`DocInfo`・`Dest`・`OutlineEntry`・`Link`・`LinkTarget`・`Annotation`・`CharBox`・`PageText`（`rects_for`・`char_at`）・`RenderOptions`・`RenderedPage`・`ContentCrop`・`PdfSearchHit` | PDFium の型を外に出さない |

tv-core に足したもの: `textsearch`（検索用の正規化 `normalize_for_search`、`NormalizedText`、`CharOffsets`、`is_cjk`）。S2 の EPUB の検索の正規化と照合をここへ移し、EPUB と PDF で共通にした（EPUB の振る舞いは変えていない）。

座標: すべて「表示の向きのページ」の点（1/72 インチ）で、左上が原点（x は右、y は下）。ページの `/Rotate` と MediaBox・CropBox の原点のずれは当てた後の値。ページごとの変換は、PDFium の `FPDF_PageToDevice`（pdfium-render の `points_to_pixels`）で 64 倍の大きさの仮の描画先に 3 点を写し、1/64 点の精度で係数を求める。画面では「点 × 描画の倍率（`RenderedPage::scale`）」で画素に直す。

機能:

- 開く: `OpenOptions { password, max_pages（既定 10 万）, timeout（既定 30 秒） }`。パスワードが無い・違うときは `Error::Password`（「パスワードが要る」「パスワードが違う」）。対応しないセキュリティ ハンドラーは `Error::Drm`、PDF でないものは `Error::Corrupt`。開くときに読むのはページ数・各ページの大きさ（ページを読み込まない `FPDF_GetPageSizeByIndexF`）・題名・著者・版・しおりの有無だけ。
- 描画: `RenderOptions { width, height, annotations, crop, max_pixels, timeout }`。幅だけ・高さだけ・枠（両方）を指定でき、拡大もする（`set_maximum_*` は縮小しかしないので使わず、`set_fixed_size` で大きさを明示する。§12）。両方無ければ 72 dpi。結果は RGBA（`tv_core::img::DecodedImage`）と倍率。注釈（とフォームの値）を描くかを選べる（既定は描く。プレビューと同じ）。画素数の上限は既定 6400 万画素（RGBA で 256 MiB）、時間の上限は既定 10 秒。
- 余白（R-043）: 長い辺 1024 画素で描いて `tv_core::crop::detect_content`（S1）で検出し、検出の誤差で文字を削らないよう 1 画素ずつ外へ広げて、点の矩形にする。`crop` を指定した描画は、切り抜いた後が指定の大きさになる倍率を求め、その倍率のページのうち中身の範囲だけを小さな描画先に描く（pdfium-render の `set_origin` と `render_into_bitmap_with_config`）。ページ全体を大きく描いてから切ると、メモリのピークが 112〜255 MB になった（範囲だけなら 84〜87 MB。§11.2）。
- しおり（R-036）: `OutlineEntry { label, dest, uri, children }`。EPUB の `TocEntry` と同じ形（名前・行き先・子・`count`）だが、行き先が「章のパスと断片」ではなく「ページと位置」なので型は分けた。行き先は `Dest { page, x, y, zoom }`（`/XYZ` と `/FitH` の位置を表示の座標にする。その他の `/Fit` 等は位置なし）。輪になった・深すぎるしおりに備え、項目 10 万・深さ 64 で打ち切る。
- リンク（R-038）: `Link { rect, target }`。`target` は本の中（`Dest`）・外部の URL（`Uri`）・対応しない動作（`Other`。別のファイル・プログラムの起動等。実行しない）。URL を開くかは画面が決める（http・https・mailto だけの想定）。
- ページラベル（R-039）: `/PageLabels`（ローマ数字・アルファベット・接頭辞）を PDFium の `FPDF_GetPageLabel` で引く。pdfium-render はページを読み込んだときにしか引けないので、`page_label(i)` はそのページだけを読み込んで覚え、`page_labels()`（全ページ）は全ページを読み込む（§11.2）。
- 文字（R-040・R-041・S12 の下準備）: `PageText { text, chars }`。`chars` は文字ごとの矩形（PDFium の `FPDFText_GetLooseCharBox`。行の高さを含む広めの矩形で、選択・ハイライトに向く）と、PDFium が補った文字（語の間の空白・行末の改行）の印。PDFium の `\r\n` は `\n` 1 文字にする（文字と矩形の数は常に同じ）。`rects_for(始め, 終わり)` は行ごとにまとめた矩形（ハイライト・検索結果用）、`char_at(x, y)` は点の下の文字（辞書の連携用）。
- 検索（R-040）: `text_index()` はページごとに PDFium に依頼する（途中に描画の依頼が割り込める）。正規化は呼んだスレッドで行う。EPUB と同じ NFKC・小文字の同一視（`tv_core::textsearch`）に加え、空白と改行の並びを 1 つにまとめ、改行の前後どちらかが漢字・かな等なら詰める（PDF の行の折り返しをまたいで「猫で／ある」が「猫である」に当たる）。`search` は当たりのあるページだけ文字の矩形を読んで、当たった所の矩形を付ける。索引はメモリにだけ置く。
- 注釈（R-037 の下準備）: `Annotation { kind, rect, contents, author, modified, quads, color, hidden }`。`kind` は PDF の `/Subtype`（`Text`・`Highlight`・`Square`・`Link` 等）。本のファイルの注釈は読むだけ（§4.1）。

libpdfium の入手と場所:

- 取得: `scripts/fetch_pdfium.sh`（既定の置き場所 `vendor/pdfium/`。.gitignore で除いた）。bblanchon/pdfium-binaries の `chromium/8179` の `pdfium-mac-arm64.tgz`（Intel の Mac は `pdfium-mac-x64.tgz`）を落とし、SHA-256（arm64 は `44b7c6f5…dfb46`、スクリプトに全桁）を確かめてから空の一時フォルダで展開して置き換える。既にあれば何もしない。版を上げるときは、スクリプトの版・SHA-256 と、pdfium-render の `pdfium_latest` が指す版を同時に合わせる。
- 探す順（`library_candidates`）: (1) 環境変数 `TERAVIEWER_PDFIUM`（ファイル、またはそれを含むフォルダ。指定したらそこだけを見る）、(2) 実行ファイルの `../Frameworks/libpdfium.dylib`（.app の中。S5 で同梱）、(3) 実行ファイルと同じフォルダ、(4) リポジトリの `vendor/pdfium/lib/`（コンパイル時の場所。開発用）。見つからなければ `Error::Library` に探した場所を全部書く。
- テスト: tv-pdf の PDFium を使うテスト（16 件）は、ライブラリが無いと失敗する（何が足りないかと、`scripts/fetch_pdfium.sh` を書いて止まる）。黙って通ると PDF を確かめていないのに気づけないため。ライブラリの無い環境で意図して飛ばすときだけ `TERAVIEWER_SKIP_PDFIUM=1` を付ける（飛ばしたことを標準エラーに書く）。新しい環境では最初に `scripts/fetch_pdfium.sh` を実行する（AGENTS.md の「コマンド」に書けないため、ここに書く）。

```bash
scripts/fetch_pdfium.sh                     # 初回だけ（vendor/pdfium/ に置く）
cargo test -j 4                             # tv-pdf のテストもここで走る
TERAVIEWER_SKIP_PDFIUM=1 cargo test -j 4    # ライブラリの無い環境で PDF のテストを飛ばす
```

安全策（§5）の実装:

- 本のファイルは読み取り専用で開く（`File::open`・`Storage::open`）。PDFium の保存・編集の機能は使わない。
- PDFium の呼び出しは専用のスレッド 1 本で直列にする（UI のスレッドで描画しない）。依頼に締め切りを付け、時間の上限を超えたら `Error::Timeout` で呼んだ側に返す。画素数の上限で 1 回の描画の長さとメモリを抑える。ページ数の上限は 10 万、1 ページのリンク・注釈は 1 万で打ち切る。
- 壊れた PDF: 文字列（PDF でない）・空・途中で切った（4 か所）・中身を壊した PDF で、開く・描画・文字・リンク・注釈・しおり・ラベルが panic しないことを確かめた（PDFium が直せるものは開ける）。

テスト: 109 件（tv-core 89 件＝S2 までの 86 件＋検索の正規化 3 件、tv-pdf 20 件）。素材はテストの中で作る（`crates/tv-pdf/src/testpdf.rs`。PDF の目次を自分で書き、しおり・リンク・ページラベル・日本語（Type0、`UniJIS-UCS2-H`、`ToUnicode`）・注釈（Text・Highlight・Square）・回転したページ・MediaBox の原点のずれ・パスワード（標準のセキュリティ ハンドラーの R2、RC4 40 ビット。MD5 と RC4 はテスト用に自作し、既知の値で確かめた）を持つ）。リポジトリに PDF のファイルは置いていない。利用者の PDF には触れていない。

CLI（`tv`。PDF かは先頭 1 KiB の `%PDF-` で判定する）:

```text
tv info <pdf>                                版・題名・著者・ページ数・しおりの項目数・各ページの大きさとラベル
tv page <pdf> <番号> -o <出力.png> [--width N] [--height N] [--crop] [--no-annots]   既定は幅 1920
tv toc <pdf>                                 しおり（行き先のページ・ラベル・上からの位置）
tv text <pdf> [--page N]                     文字
tv search <pdf> <語> [--max N]               検索（前後 12 字と、当たった所の矩形）
tv links <pdf> [--page N]                    リンク（矩形と行き先）
tv annots <pdf> [--page N]                   注釈（種類・矩形・作者・内容・四辺形・色）
```

どれにも `--password <パスワード>` を付けられる。`TERAVIEWER_MEASURE=1` で開く・描画・しおり・ラベル・抽出・索引・検索の時間を標準エラーに出す。計測用の大きな PDF は `cargo run --release -p tv-pdf --example make_bench_pdf -- <出力.pdf> [ページ数=500] [ja|ascii]` で作る（リポジトリには置かない）。

制限・推測:

- 始まった PDFium の描画は途中で止められない（pdfium-render は途中で止める描画 `FPDF_RenderPageBitmap_Start` の高水準の API を持たない）。時間の上限を超えると呼んだ側には `Error::Timeout` を返すが、PDFium のスレッドはその描画が終わるまで次の依頼を始めない（画素数の上限で長さを抑える。§6）。
- PDFium の関数の束縛はプロセスに 1 つなので、エンジンも 1 つ（最初に見つけたライブラリを使い続ける）。`thread_safe` の関数ごとのロックは、専用のスレッド 1 本では競合しないので遅くならない見込み（推測。未計測）。
- 埋め込みなしの日本語のフォントの PDF は、PDFium がページを読み込むたびに代わりのフォントを探すため、ページの読み込みが英語だけの PDF の約 25 倍遅い（1 ページ約 3 ms 対 0.12 ms。§11.2）。全ページのラベル・しおりの行き先の位置（行き先のページを読み込む）・文字の索引が、500 ページで 0.3〜2.7 秒になる。実物の日本語の PDF は多くがフォントを埋め込んでいるので、この遅さが出るかは S8 で確かめる（§6）。
- しおり・リンクの行き先の位置は、`/XYZ` で x か y の片方だけがあるとき、もう片方を 0 として変換する（回転したページでは片方の値がずれうる。推測）。
- 余白の検出は S1 と同じ方法（§8.7）。本文から大きくはみ出した細い罫線は「ノイズ」として削る（計測の素材のヘッダーの罫線で確認）。中身が一様な黒の塊だけのページは「黒い帯」とみなして検出しない。
- 文字の矩形は PDFium の「広めの矩形」で、行間が狭い本では上下の行と重なりうる。縦書きの PDF の文字の順・行をまたぐ検索は確かめていない（§6）。
- 注釈は一覧だけで、ポップアップの開閉・返信の木・音声等は扱わない（S8 で要るものを足す）。フォーム（AcroForm）の値は描画に含めるが、入力はしない。

### 8.10 S4 の詳細

作ったもの（`crates/tv-core/src/`。GUI・OS 非依存、`unsafe` なし、失敗は `tv_core::Error`。SQLite の失敗用に `Error::Database` を足した。tv-pdf に `PdfiumHandler`、tv-cli に `library_cmd.rs`）:

| モジュール | API | 内容 |
|---|---|---|
| `bookid` | `BookId`（`parse`・`as_str`・`is_full`）、`quick_id(storage, path)`・`full_id`・`quick_id_of_bytes`・`full_id_of_bytes`・`QUICK_WINDOW` | 書籍 ID（§4.2）。速い ID は `Storage::read_range` で先頭と末尾の 64 KiB だけを読む。全体の ID は 1 MiB ずつ流して読む |
| `inspect` | `detect_format`・`inspect`・`cover_image`、`BookFormat`・`BookInfo`、`trait PdfHandler`（`inspect`・`render_cover`）・`PdfMeta` | 種類は中身で判定（`%PDF-`・zip で EPUB か・rar・画像、フォルダは `META-INF/container.xml` で EPUB か画像のフォルダ）。題名・著者・ページ数（EPUB は page-list があればその数、zip・rar・フォルダは画像の数、PDF は `PdfHandler` から）。表紙の画像（下記） |
| `cover` | `CoverCache`（`new(dir, 上限)`・`get`・`get_or_create`・`prune`・`total_bytes`・`forget_missing`）、`encode_thumbnail`・`COVER_SIZE`（512）・`DEFAULT_MAX_BYTES`（256 MiB） | 表紙のサムネイルとキャッシュ（下記） |
| `cfi` | `Cfi`（`parse`・`Display`・`start`・`end`・`is_range`・`spine_index`・`for_chapter`・`cmp_position`）、`CfiPath`・`CfiStep`・`CfiOffset` | EPUB CFI の最小の型（下記） |
| `record` | `Locator`・`ReadingPosition`・`BookSettings`（`PageLayout`・`ReadingDirection`・`WritingModeOverride`）・`Highlight`・`HighlightAnchor`・`lww_cmp`・`next_stamp`・`is_valid_device_id`・`is_valid_color` | 読書の記録の型（§4.3 の形式と同じ）。どれも `validate` で外から来た値を確かめる |
| `library` | `Library`（`open(data_dir)`・`add_folder`・`remove_folder`・`folders`・`scan`・`scan_folder`・`books(BookQuery)`・`find_by_path`・`mark_opened`・`position`・`set_position`・`settings`・`set_settings`・`highlights`・`add_highlight`・`update_highlight`・`delete_highlight`・`records`・`apply_records`・`sync_folder`）、`default_data_dir`・`MIGRATIONS` | ライブラリ（下記） |
| `sync` | `SyncFile`・`BookRecord`・`Records`・`parse_sync_file`・`merge_record`・`merge`・`diff`・`Change`・`read_folder`・`write_own`・`needs_write`・`sync_dir`・`own_file_path` | 同期ファイル（§4.3）。併合と差分は純粋な関数 |
| `device` | `DeviceInfo`・`load_or_create(data_dir, 名前)` | 端末 ID（§4.3） |
| `fsutil` | `write_atomic`・`write_atomic_unsynced`・`now_ms`・`random_hex`・`hex` | 一時ファイル→rename の原子的な置き換え。乱数は依存を増やさず、標準の `RandomState`（OS の乱数で種を決める）と時刻を SHA-256 に通して作る |

データの形式（`<データの場所>/library.sqlite3`。既定のデータの場所は macOS で `~/Library/Application Support/teraviewer/`、テスト・計測では必ず引数で別の場所を渡す）:

- スキーマの版は `PRAGMA user_version`。`MIGRATIONS[i]` が版 i → i+1 の SQL で、開くときに足りない分を 1 つずつトランザクションで当てる（失敗したら版を上げない）。アプリより新しい版のデータベースは開かない（`Error::Unsupported`）。版 1 の表:
  - `folders(id, path UNIQUE, added_at, last_scan)` — 加えたフォルダ（`canonicalize` した実体のパス）。
  - `books(id, folder_id, rel_path, rel_key, book_id, quick_id, full_id, kind, title, authors, pages, size, mtime, added_at, last_opened, missing, error)`、`UNIQUE(folder_id, rel_key)`。`rel_key` は NFC にした相対パス（NFC と NFD で別の行にしない）。`rel_path` は見つけたときの名前のまま（開くのに使う）。
  - `positions(book_id PK, progress, updated_at, device, data)`・`settings(book_id PK, updated_at, device, data)`・`highlights(book_id, id, updated_at, device, deleted, data, PK(book_id, id))` — `data` は §4.3 と同じ JSON。読書の記録は書籍 ID に付くので、本が動いても・消えても・フォルダを外しても残る。
- `journal_mode=WAL`・`synchronous=NORMAL`・`foreign_keys=ON`。書き込みは SQLite のトランザクション（§5 の「原子的」はこれで満たす）。
- `covers/<書籍 ID>.jpg`（表紙）と `covers/<書籍 ID>.none`（表紙なしの印）、`device.json`（端末 ID）。

走査（`Library::scan`。常駐の監視は持たず、呼んだときだけ）:

- 拾う本: 拡張子が `epub`・`pdf`・`zip`・`cbz`・`rar`・`cbr` のファイル（種類は中身で決め直す）、`META-INF/container.xml` を持つフォルダ（展開済みの EPUB）、画像を直に持つフォルダ（画像のフォルダの本。根のフォルダは除く）。本とみなしたフォルダの中へは入らない。`.` で始まる名前（`.teraviewer` を含む）・`__MACOSX`・`@eaDir`・`#recycle`・`$RECYCLE.BIN`・`System Volume Information` は見ない。深さ 16・項目 100 万まで。
- 差分: 前回と大きさ（フォルダは直下のファイルの合計）と更新時刻が同じ本は読み直さない。変わった本だけ種類・題名・著者・ページ数・書籍 ID を読み直す。
- 動いた本: 新しいパスの本の書籍 ID が、今回見つからなかった行と同じなら、その行を新しいパスにつなぐ（加えた日を保つ）。
- 見つからない本: 行は消さず `missing` の印を付ける（読書の記録も残る）。フォルダごと無い（外したディスク等）ときは全部に印を付け、戻れば次の走査で外す。
- 読めない本（壊れた zip 等）は理由（`error`）つきで載せる。題名はファイル名。
- 中止: `AtomicBool` を見て本ごとに止まる。200 冊ごとに確定しているので途中までは残り、中止したときは「見つからない」の印を付けない。進み具合は `ScanProgress`（段階・済んだ数・全体・いまの本）を本ごとに呼ぶ（画面は間引いて使う）。
- PDF は `ScanOptions::pdf` に `PdfHandler` を渡したときだけ題名・著者・ページ数を読む（渡さなければファイル名・ページ数なし）。

一覧（`Library::books`）: 並べ方は題名・著者（著者の無い本は後ろ）・加えた日（新しい順）・最近開いた順（開いていない本は後ろ）・パス。題名・著者は NFKC＋小文字にしてから自然順で比べる（全角の英字も半角と同じ所に並ぶ）。絞り込みはフォルダ・題名か著者に含む語（NFKC・大文字小文字を同一視）・見つからない本を除く・件数。並べ替えと語の絞り込みは Rust で行う（1,000 冊で 2〜7 ms。§11.2）。読書位置の進み具合を一緒に返す。

表紙（R-008）:

- 取り出し: EPUB は OPF の表紙の画像（S2 の `read_cover`）、画像の束（zip・rar・フォルダ）は自然順の最初のページ（復号できない HEIC・AVIF 等は飛ばして先頭から 8 枚まで見る）、PDF は 1 ページ目を `PdfHandler::render_cover` で長い辺 512 に描く。画像は縮小しながら復号（S1 の `img::decode`）。
- サムネイル: 長い辺 512 px（小さければ拡大しない）、透明な所は白で塗り、JPEG（品質 80）。
- キャッシュ: 書籍 ID ごとのファイル。作れない本（表紙の無い EPUB、HEIC だけの束、壊れた本、パスワード付きの PDF、PDF を読む仕組みが無い）は `.none` の印を置き、作り直さない（`forget_missing` で消せる。tv-mac で HEIC が読めるようになったとき等）。入出力・時間切れ・ライブラリの欠けの失敗は印を置かず、次の機会に作り直す。
- 整理: 合計が上限（既定 256 MiB）を超えたら、最後に使った時刻（ファイルの更新時刻。`get` のたびに今にする）の古いものから消して上限の 9 割まで減らす。表紙の書き込みは rename だけで `fsync` しない（作り直せるため。§12）。

読書位置・表示設定・ハイライト（R-006・R-004・R-028・R-042。形式は §4.3）:

- `set_position` は位置を確かめ（CFI が読めるか、割合が 0〜1 か）、時刻を前の記録より必ず新しくして書き、開いた時刻（`last_opened`）も更新する。
- 表示設定は単ページ・見開き・連続、右開き・左開き、縦書き・横書きの上書き、余白削除の有無。どれも「無し」なら本の指定・既定に従う。
- ハイライトの ID は乱数の 16 進 32 桁。色・メモの変更は時刻を進めて書き、削除は印（メモと抜き書きを消す）。消したハイライトは変えられない。

EPUB CFI（`cfi`）:

- 段（`/N[id]`）・`!`（別の文書へ入る）・文字の位置（`:N[確認]`）・時間（`~秒`）・空間（`@x:y`）・範囲（`epubcfi(親,始め,終わり)`）を読み、正規の文字列に書き戻す（`^` の逃がしを含む）。比較は始め、同じなら終わりの位置で、段の番号の順（確認の文字列は見ない。祖先は子孫より前）。
- `Cfi::for_chapter(spine の位置, idref, 段, 文字の位置)` で S2 の `TextAnchor::steps` から位置を作る（package の spine を `/6` とみなす。一般的な OPF の並び（metadata・manifest・spine）の場合。S7 で WebView の CFI と突き合わせる）。
- 長さ 4 KiB・段 256 まで。数が大きすぎる・括弧が閉じない等は `Error::Corrupt`。

同期（§4.3）: `Library::sync_folder(フォルダ, 端末, dry_run)` が 1 回分を行う: 他の端末のファイルを読む → ライブラリの記録（このフォルダの本と、他の端末のファイルに出る本）と併合 → 差分をライブラリに取り込む → 自分のファイルを（変わっていれば）書く。`dry_run` では何も書かず、取り込む変化と、自分のファイルを書き換えることになるかだけを返す。ライブラリに加えていないフォルダでは同期しない。

CLI（`tv`。データの場所は `--data-dir <フォルダ>`、無ければ `$TERAVIEWER_DATA_DIR`、それも無ければ既定。`<本>` はパスか書籍 ID）:

```text
tv lib add <フォルダ>...                       ライブラリにフォルダを加える
tv lib folders                                 フォルダの一覧
tv lib scan [--covers] [--quiet]               走査（差分）。--covers で表紙のサムネイルも作る
tv lib ls [--sort title|author|added|opened|path] [--reverse] [--folder N] [--find 語] [--hide-missing] [--limit N] [--ids]
tv pos get <本>                                読書位置・表示設定・ハイライトの数
tv pos set <本> (--page N [--y 割合] [--x 割合] | --cfi CFI [--chapter N] [--chapter-progress 割合]) [--progress %]
          [--layout single|spread|continuous|auto] [--direction rtl|ltr|auto] [--writing vertical|horizontal|auto] [--crop on|off|auto]
tv hl add <本> (--cfi 範囲 | --page N --start A --end B [--rect x,y,幅,高さ]...) [--color 色] [--note メモ] [--text 抜き書き]
tv hl ls <本> [--all]                          ハイライト（--all で削除の印も）
tv hl rm <本> <ID>                             ハイライトを消す（削除の印を残す）
tv sync <フォルダ> [--dry-run]                 同期ファイルの書き出しと併合を 1 回（--dry-run は変化だけを表示）
```

`TERAVIEWER_MEASURE=1` で走査・表紙（種類ごとの 1 冊の時間）・問い合わせ・同期の時間を標準エラーに出す。PDFium が見つからなければ、走査は PDF の題名・表紙を読まずに続ける（注意を出す）。時刻の表示は UTC。計測用の素材は `cargo run --release -p tv-core --example make_bench_library -- <出力> [冊数=1000]` と `--example make_bench_sync -- <データの場所> <本のフォルダ> [--measure]` で作る（リポジトリには置かない）。

CLI の出力の例（スクラッチの素材で。端末 ID は乱数）:

```text
$ tv lib scan --covers --data-dir <スクラッチ>/mac
見つけた本 3（新しく 3、読み直し 0、変わらず 0、動いた 0、見つからない 0、ID の衝突 0）
表紙: 新しく 3、表紙なし 0、失敗 0。キャッシュ 84890 バイト（<スクラッチ>/mac/covers）
$ tv lib ls --sort opened --data-dir <スクラッチ>/mac
  66%  zip        3  漫画0002  [漫画0002.cbz]
  42%  epub       -  計測の本 第0巻 / 著者00  [小説/吾輩.epub]
    -  pdf        1  PDF Bench 4 / Bench Author  [資料0004.pdf]
3 冊
$ tv sync <本のフォルダ> --data-dir <スクラッチ>/ipad      （2 台目）
読んだ同期ファイル: 1
  98b73cfac9f4e810.json  端末 98b73cfac9f4e810
取り込んだ変化: 5
  位置        漫画0002 — 2 ページ目（上から 30%）・66%（端末 98b73cfac9f4e810、2026-12-08 19:56:08 UTC）
  表示設定    計測の本 第0巻 — 右開き・縦書き（端末 98b73cfac9f4e810）
  ハイライト+ 計測の本 第0巻 — 431f86389e0840dec5f04f5d7f95b733（green、端末 98b73cfac9f4e810）
  …
自分の同期ファイル: <本のフォルダ>/.teraviewer/sync/844035e814d25d91.json（2 冊）— 書いた
```

テスト: 145 件（tv-core 123 件＝S3 までの 89 件＋S4 の 34 件、tv-pdf 21 件＝20 件＋`PdfiumHandler` 1 件、tv-cli 1 件）。S4 の主なもの: 書籍 ID（範囲の読み出しと全体の一致、NFC/NFD の名前、先頭と末尾だけが同じ 2 冊、フォルダ）、CFI（仕様の例の読み書き・壊れた入力・前後の比較・章からの組み立て）、記録の検証と時刻、表紙（大きさ・表紙なしの印・失敗を覚えない・古いものから整理）、走査（種類・題名・差分・書き換え・削除・動いた本・中止・フォルダごと無い）、速い ID の衝突（全体のハッシュで判定し直し、複製は同じ ID、記録の付け替え）、並べ替え・絞り込み、スキーマの移行（版の上げ下げ・失敗で版を上げない・新しすぎる版を拒む）、併合（新しい方・同時刻・ハイライトの和・同時の更新と削除・順に依らない・冪等・差分）、同期ファイル（衝突の複製・壊れた・未知の版・書きかけ・一部だけ壊れた記録・消さない・シンボリックリンクを拒む）、2 台の端末での同期（予行・変わらなければ書かない・同時の色変更と削除・本のフォルダに増えるのは `.teraviewer` だけ）。素材はテストの中で作る。

制限・推測:

- 走査・同期は本のフォルダがローカルのファイルシステム（クラウドのフォルダ・`/Volumes` を含む）にある前提（`LocalStorage`。SMB の内蔵は S10。`Storage` に書き込みの操作は無いので、SMB の同期ファイルの書き込みは S10・S11 で足す）。
- フォルダの本の差分は「直下のファイルの大きさの合計とフォルダの更新時刻」で見る。入れ子のフォルダの中だけが変わったときは読み直さない（推測で十分。画像のフォルダの本はふつう直下に画像を並べる）。
- 画像を直に持つフォルダは、その下の入れ子のフォルダの画像も含めて 1 冊になる（巻ごとのフォルダの親に表紙の画像を 1 枚置いた構成では、親が 1 冊にまとまる）。S5 で実物を見て決め直す。
- 表紙の作成は 1 本のスレッドで 1 冊ずつ（1,000 冊で 7 秒。§11.2）。画面（S5）では裏のスレッドで、見えている本から作る。
- 読書位置の EPUB の `chapter` と CFI の章の番号が食い違っても直さない（CFI を正とする想定。S7 で画面が両方を書く）。
- 同期: §4.3 の「受け入れる欠点」。`layout` も引き継ぐ。時刻の表示は UTC（端末の時間帯を読むには OS の API が要る。S5 で画面側が直す）。

---

## 9. 未決事項

### 9.1 決定済み

| ID | 論点 | 決定 |
|---|---|---|
| D1 | 本のファイルの扱い | 読み取り専用（§4.1） |
| D2 | 設定・記録の保存場所 | `~/Library/Application Support/teraviewer/`（§5） |
| Q1 | GitHub のリポジトリの公開範囲 | 非公開（2026-12-09 利用者の回答） |
| Q2 | どこでもポップアップ辞書との連携の形（R-007） | teraviewer がカーソルの下の単語（本文の文字）を mouse-dict-ocr に直接渡し、OCR を省く（2026-12-09 利用者の回答「OCRは省いてください」）。文字の無い画像（漫画）では mouse-dict-ocr の今の OCR がそのまま働く。受け渡しの仕組み（ローカルのソケット・分散通知等）は S12 の前にスクラッチで試作して決める |
| Q3 | 読書位置の同期の方式（R-006） | ドットファイルで同期する（2026-12-09 利用者の回答「dotファイルで同期してください」）。AI の解釈: 本を置いたフォルダ（iCloud Drive・Google Drive・OneDrive・SMB）の直下に隠しフォルダ `.teraviewer/` を作り、端末ごとの記録ファイル（`.teraviewer/sync/<端末 ID>.json`。読書位置・ハイライト）を書き、各端末が全員分を読んで併合する。本と同じ経路で同期されるのでサーバーも追加の認証も要らない。解釈が違えば戻す。本のファイルは書き換えない（§4.1）が、このフォルダだけは書く |
| Q4 | クラウドストレージ・SMB の扱い（R-005） | §9.3 の調べに基づき、(1) コアに「保管場所」の抽象（一覧・読み出し・範囲の読み出し）を S1 から入れる、(2) macOS は OS が用意するフォルダとして読む（`~/Library/CloudStorage`・`/Volumes`）、(3) SMB の接続は内蔵する（S10。macOS でも Finder の接続に頼らず使えるようにし、Android・iOS でそのまま使う）、(4) Google Drive・OneDrive の API は内蔵しない（iOS・macOS・Windows では各社のアプリが OS のファイルの仕組みに出すため。Android 版の段階で再検討）。利用者の問い「iOS も考えると API と SMB を組み込んだ方がよいか」への AI の判断。異論があれば戻す |
| Q5 | 参照アプリ | ブック＋プレビュー（利用者が「見立てどおり」と回答） |
| Q6 | ライブラリ・読書位置の保存 | SQLite（`rusqlite`）。同期用の記録（Q3）は JSON の別ファイル（同上） |
| Q7 | 対象外（§2）の範囲 | DRM 付きの書籍・本の編集は対象外（同上） |
| Q8 | フロントエンド | Tauri 2 ＋ Rust コア（S0 の計測で AI が決定。§1.3。異論があれば戻す） |
| Q9 | PDF の描画 | PDFium（`pdfium-render`）。PDFium のライブラリ（約 7 MiB）はアプリに同梱する。S3 で採用（§8.6・§8.9） |

### 9.2 未決

| ID | 論点 | 選択肢 | AI の推奨 |
|---|---|---|---|
| | | | |

### 9.3 調べ: iOS を見据えた API・SMB の内蔵（Q4 の根拠）

確度: OS の仕組みとしては一般に知られた事実。各社のアプリの挙動・SMB の安定性は**未確認**で、S10 と iOS 版の段階で確かめる。

| 保管場所 | macOS | iOS | Android | 内蔵の要否 |
|---|---|---|---|---|
| iCloud Drive | フォルダ（`~/Library/Mobile Documents`） | ファイル App の仕組み（File Provider）。フォルダを選んでもらい、ブックマークで覚える | 公式の手段なし | 不要（Android では対象外） |
| Google Drive・OneDrive | 各社のアプリが `~/Library/CloudStorage` に出す | 各社のアプリが File Provider に出す | Storage Access Framework に出す（Google Drive は確実、OneDrive は未確認） | 不要。OAuth・トークンの保管・API の上限を抱えずに済む |
| SMB（NAS） | Finder で接続した `/Volumes` | ファイル App で接続できるが、遅い・切れる・フォルダのブックマークが保てないことがあるとの報告がある（未確認） | OS に SMB の接続が無い | 内蔵する。全 OS で同じ挙動になり、範囲の読み出し（zip の一部だけ）を自分で制御できる |

- SMB の内蔵の候補（S10 で比べる）: 純 Rust の SMB クライアント（成熟度は未確認）、libsmb2（LGPL-2.1。動的リンクなら非公開のアプリでも使える）。接続先のパスワードは OS のキーチェーンに置き、リポジトリ・設定ファイルには置かない。

---

## 10. 版の履歴

版の上げ方は dotfiles の `shared-references/dev/versioning.md`（ステップ単位。機能は MINOR、修正のみは PATCH、互換が無くなる変更は 1.0.0 以降 MAJOR）。

| 版 | 日付 | 内容 |
|---|---|---|
| 0.1.0 | 2026-12-09 | 初版（PLAN.md 作成、要望 43 件の転記、ステップの設計、Cargo ワークスペース作成） |
| 0.2.0 | 2026-12-09 | S0: Tauri 2 と SwiftUI＋Rust の試作と計測。フロントエンドを Tauri 2、PDF を PDFium に決定 |
| 0.3.0 | 2026-12-09 | S1: 保管場所の抽象、本の入れ物（単体の画像・フォルダ・zip・rar）、画像の判定・寸法・縮小しながらの復号・余白の検出・先読みのキャッシュ、CLI の `tv info`・`tv page`・`tv flip`（R-011・R-029・R-031・R-034） |
| 0.4.0 | 2026-12-09 | S2: EPUB の解析（OCF・OPF・spine・rendition・nav・NCX・page-list・書字方向の推定・難読化フォントの復号・DRM の判定・資源を返す仕組みと CSP・本文の抽出と NFKC の検索）、CLI の `tv info`（EPUB）・`tv toc`・`tv text`・`tv search`・`tv cover`（R-014・R-015・R-018・R-026） |
| 0.5.0 | 2026-12-09 | S3: PDF（新しいクレート tv-pdf。PDFium を実行時に読み込み専用のスレッドで呼ぶ。描画・しおり・リンク・ページラベル・文字と文字ごとの矩形・NFKC の検索・注釈の一覧・余白の検出、パスワード・時間・画素数の上限）、`scripts/fetch_pdfium.sh`、tv-core の `textsearch`（EPUB と共通の検索）、CLI の PDF 対応（`info`・`page`・`toc`・`text`・`search`）と `tv links`・`tv annots`（R-035・R-036・R-038・R-039・R-040・R-043） |
| 0.6.0 | 2026-12-09 | S4: ライブラリ（SQLite。フォルダ・差分で中止できる走査・並べ替えと絞り込み・見つからない本の印・スキーマの版と移行）、書籍 ID（大きさ＋先頭と末尾のハッシュ、衝突は全体のハッシュで判定し直す）、表紙のサムネイル（512 px の JPEG）とキャッシュ（上限・古いものから整理）、EPUB CFI の解析と比較、読書位置・本ごとの表示設定・ハイライト（削除の印）、同期ファイル（`.teraviewer/sync/<端末 ID>.json`）の形式・読み書き・併合と端末 ID、tv-pdf の `PdfiumHandler`、CLI の `tv lib`・`tv pos`・`tv hl`・`tv sync`（R-006・R-008・R-028・R-042） |

---

## 11. 性能の上限と計測記録

### 11.1 上限

S0 の計測を見て確定した（2026-12-09）。初回描画だけ仮の値 0.5 秒から 1.0 秒に改めた（WebView の起動だけで約 0.35 秒かかり、Tauri では高負荷の Mac で 0.5 秒を安定して切れないため）。

| 項目 | 上限 | 計測方法 |
|---|---|---|
| 無操作時の CPU | 10秒で 0.1 秒未満（ほぼ0）。時計の表示中も 0.1 秒未満 | `ps -o time=` の増分 |
| メモリ（ライブラリ、表紙 1,000 冊） | 200 MB 以下 | `footprint -p <pid>`（WebView のプロセスを含む） |
| メモリ（読書中） | 300 MB 以下。先読みのキャッシュは上限つき | 同上 |
| 初回描画 | 1.0 秒以下（5 回の中央値。空いた Mac では 0.5 秒を目標） | `TERAVIEWER_MEASURE=1` |
| ページめくり（先読み済み） | 1 フレーム（16 ms）以内に表示 | 同上 |
| 本を開く（1 GB の画像の zip） | 0.5 秒以下で最初のページ | 同上 |
| バイナリの大きさ | 30 MB 以下（PDFium を除く） | `ls -l` |

### 11.2 計測記録

条件（共通）: 2026-12-09、Apple Silicon M1・メモリ 8 GB、リリースビルド、5 回の中央値。2つの試作の作業が重なり負荷平均 3〜62 の高負荷。メモリは phys_footprint で WebKit の子プロセスを合算。

| 日付 | 項目 | 条件 | 結果 |
|---|---|---|---|
| 2026-12-09 | 無操作時の CPU（10 秒） | Tauri / SwiftUI | 0.00〜0.08 秒 / 0.00〜0.02 秒（SwiftUI の PDF の1回だけ 0.29 秒） |
| 2026-12-09 | メモリ（空の窓） | Tauri / SwiftUI / GPUI（teraclaw） | 70.9 MB（本体 26＋WebContent 28＋GPU 12＋Networking 6） / 22.5 MB / 39 MB |
| 2026-12-09 | メモリ（読書中） | Tauri | 表示直後 93〜149 MB、60 回めくった後 140〜212 MB。画像の先読みのピーク 384〜460 MB（上限超過。Web Worker での復号の方式） |
| 2026-12-09 | メモリ（読書中） | SwiftUI | EPUB 104 MB（30 回めくった後 159 MB）、画像 70 MB、PDF 93 MB |
| 2026-12-09 | メモリ（参考） | プレビュー | PDF 163 MB、JPEG 130 MB、HEIC 142 MB |
| 2026-12-09 | 初回描画 | Tauri / SwiftUI | 0.64〜1.78 秒 / 空の窓 0.41・画像 0.35・PDF 0.36・EPUB 0.78 秒 |
| 2026-12-09 | ページめくり（先読み済み） | Tauri | EPUB 2 ms、PDF（PDFium）1 ms、画像（Web Worker）1 ms |
| 2026-12-09 | ページめくり（先読み済み） | SwiftUI | EPUB 8.9 ms、PDF（PDFKit）18.9 ms、縮小画像 7.8 ms、原寸画像 91 ms |
| 2026-12-09 | バイナリ | Tauri / SwiftUI | 7.8 MiB（PDFium 7.2 MiB は別、.app 全体 15.0 MiB） / 0.66 MB |
| 2026-12-09 | クリーンビルド | Tauri / SwiftUI | 6 分 9 秒（230 クレート、`-j 4`） / 8.1〜26 秒 |

S1（2026-12-09）の条件: 同じ Mac、`tv` のリリースビルド、負荷平均 3〜4（S0 より低い）。素材は `make_bench_zip` で作った 1,052 MiB の zip（3840×2160 の JPEG 280 枚、平均 3.8 MB、無圧縮で格納）。作った直後のファイルなので OS のファイルキャッシュに載った状態（冷えた状態は未計測。§6）。時間は 5〜6 回の中央値。メモリは `/usr/bin/time -l` の peak memory footprint。計測の後に素材は消した。

| 日付 | 項目 | 条件 | 結果 |
|---|---|---|---|
| 2026-12-09 | 本を開く（1 GB の画像の zip） | `tv page bench.zip 1 --width 1920`（開く→読む→復号） | 最初のページまで 67.5 ms（開く 2.1 ms・項目の読み出し 0.9 ms・復号 64.5 ms。初回だけ 95.9 ms）。上限 0.5 秒の中。280 ページ目も 64.2 ms |
| 2026-12-09 | 一覧と寸法 | `tv info bench.zip`（280 枚の寸法を先頭の一部から読む） | 10.5 ms |
| 2026-12-09 | 4K の JPEG の縮小しながらの復号 | 3840×2160 → 1920×1080（DCT の 1/2） / 原寸 | 64.5 ms（61〜65） / 91.5 ms。縮小で約 3 割短い（雑音の多い素材で、ハフマンの復号の分は減らないためと推測） |
| 2026-12-09 | 先読みしながらのめくり | `tv flip --width 1920 --interval-ms 100 --count 100`（前 1・先 3 枚、2 本、上限 96 MiB） | 待ちの中央値 0.02 ms、1 ms 未満 99/100 回（残る 1 回は最初のページ）。キャッシュの最大 94.9 MiB、**メモリのピーク 164〜169 MB**（6 回） |
| 2026-12-09 | 先読みしながらのめくり（間を空けない） | `tv flip --width 1920`（280 枚を続けて） | 復号が追いつかず待ちの中央値 35〜61 ms。メモリのピーク 234〜254 MB（3 回）。上限を 160 MiB にしていたときは 259 MB |
| 2026-12-09 | 先読みしながらのめくり（原寸） | `tv flip`（縮小なし、上限 160 MiB のとき） | メモリのピーク 491 MB。原寸で渡さない方針（§8.4）の裏付け |
| 2026-12-09 | 余白の検出 | 1200×1800 の PNG（白い余白とページ番号） / 1920×1080（余白なし） | 3.9 ms / 0.2 ms |
| 2026-12-09 | バイナリ | `tv`（リリース） | 2,404,640 バイト（2.3 MiB）。v0.2.0 は 427,376 バイト（§8.6） |

S2（2026-12-09）の条件: 同じ Mac、`tv` のリリースビルド、負荷平均 約 3。素材は `make_bench_epub` で作った EPUB 3（100 章、1 章約 1 万字、本文の合計 1,028,012 字、ルビ入りの縦書き、XHTML の合計 4.3 MiB、zip 198 KiB）。作った直後のファイルなので OS のファイルキャッシュに載った状態。時間は 5〜6 回の中央値（初回は別に書く）。メモリは `/usr/bin/time -l` の peak memory footprint。計測の後に素材は消した。

| 日付 | 項目 | 条件 | 結果 |
|---|---|---|---|
| 2026-12-09 | EPUB を開く | `tv info big.epub`（container.xml・OPF・nav の解析、書字方向の判定で 12 文書の頭と CSS を読む） | 1.6 ms（素材を作り直して 7 回とも 1.6 ms。最初の計測では初回 6.9 ms、続けて 3.9→1.7 ms と下がった）。メモリのピーク 2.3 MB |
| 2026-12-09 | 本文の抽出 | `tv text big.epub`（100 章を順に読んで出力。章ごとに捨てる） | 24.4 ms（102 万字）。メモリのピーク 2.4 MB |
| 2026-12-09 | 検索の索引を作る | `tv search` の中（100 章の抽出＋NFKC の正規化と位置の対応表） | 73.8 ms |
| 2026-12-09 | 検索 | 「羅生門」（11,373 件）/ 当たり無し（「ｚｚｚ」） | 4.6 ms / 0.63 ms。メモリのピーク 28.8 MB / 23.4 MB（索引を含む） |
| 2026-12-09 | 小さな本 | 羅生門（1 章・5,818 字） | 開く 0.3 ms、索引 0.5 ms、検索 0.02 ms |
| 2026-12-09 | バイナリ | `tv`（リリース） | 2,715,840 バイト（2.6 MiB）。v0.3.0 は 2,404,640 バイト（§8.6） |

S3（2026-12-09）の条件: 同じ Mac、`tv` のリリースビルド、負荷平均 2〜3。素材は `make_bench_pdf` で作った 2 つの PDF（どちらも A4・500 ページ・1 ページ 41 行、しおり 100 項目、ページラベル、リンク、注釈）: **日本語あり**（英語と日本語の行が半々。日本語は埋め込みなしのフォント（`UniJIS-UCS2-H`）、本文 1,039,507 字、2,983,275 バイト）と **英語だけ**（1,254,507 字、2,125,339 バイト）。作った直後のファイルなので OS のファイルキャッシュに載った状態。時間は 6 回の中央値（`TERAVIEWER_MEASURE=1` の内訳）。メモリは `/usr/bin/time -l` の peak memory footprint。計測の後に素材は消した。値は「日本語あり / 英語だけ」。

| 日付 | 項目 | 条件 | 結果 |
|---|---|---|---|
| 2026-12-09 | PDF を開く | ページ数・500 ページの大きさ・題名等（ページは読み込まない） | 7.1 ms / 6.8 ms（初回の 1 回だけ 30.5 ms） |
| 2026-12-09 | 1 ページの描画 | `tv page big.pdf 250 --width 1920`（1920×2717、注釈あり） | 描画 33.9 ms / 26.7 ms（1 ページ目も同じ）。開く・PNG の書き出しを含めて 58 ms / 47 ms。メモリのピーク 73 MB / 52 MB |
| 2026-12-09 | 余白を切り抜いた描画 | `--width 1920 --crop`（検出用に 1024 画素で描く＋中身の範囲だけを描く） | 52 ms / 49 ms。メモリのピーク 84 MB / 87 MB（ページ全体を大きく描いてから切っていた最初の版は 112 MB / 255 MB） |
| 2026-12-09 | しおり | `tv toc`（100 項目。行き先のページを読み込んで位置を変換） | 268 ms / 25.8 ms |
| 2026-12-09 | ページラベル | 全 500 ページ（全ページを読み込む） / 1 ページ | 1,235 ms / 33.6 ms。1 ページは約 3 ms / 0.1 ms（`page_label(i)`） |
| 2026-12-09 | 文字の抽出 | `tv text`（全ページ） | 3,899 ms / 306 ms（1 ページ 7.8 ms / 0.6 ms）。メモリのピーク 29.6 MB / 8.8 MB |
| 2026-12-09 | 検索の索引を作る | `tv search` の中（全ページの文字＋NFKC の正規化と位置の対応表） | 2,694 ms / 292 ms |
| 2026-12-09 | 検索 | 100 件で打ち切り（当たったページの文字の矩形を読む） / 全件（2,500 件 / 10,000 件、500 ページの矩形） / 当たり無し | 51 ms / 2.9 ms、1,272 ms / 280 ms、0.43 ms / 0.35 ms。メモリのピーク 51 MB / 29 MB（索引を含む） |
| 2026-12-09 | PDFium のページの読み込み（参考） | pdfium-render で 500 ページを読み込むだけ（使い捨ての計測用のプログラムで 1 回） | 1,538 ms / 61 ms。日本語ありの遅さはここ（埋め込みなしのフォントの代わりを探す。推測）。描画・文字の抽出の時間の大半もこれ |
| 2026-12-09 | バイナリ | `tv`（リリース） | 4,222,704 バイト（4.0 MiB。v0.4.0 から +1.44 MiB）。PDFium のライブラリは別に 7,579,216 バイト（§8.6） |
| 2026-12-09 | テスト | `cargo test -j 4`（作り直し済み） | tv-core 89 件 0.7 秒、tv-pdf 20 件 0.4 秒 |

S4（2026-12-09）の条件: 同じ Mac、`tv` のリリースビルド、負荷平均 約 2。素材は `make_bench_library` で作った 1,000 冊（EPUB 400 冊＝表紙の JPEG 600×900 つき、画像の zip 400 冊＝JPEG 600×900 を 3 枚、PDF 200 冊＝1 ページ）、著者ごとのフォルダ 20 個、合計 143,679,820 バイト。スクラッチ（`~/.hermes/cache/scratch`）に作った直後なので OS のファイルキャッシュに載った状態。PDF の題名・ページ数・表紙は PDFium（`PdfiumHandler`）で読んだ。時間は `TERAVIEWER_MEASURE=1` の値（5 回の中央値。表紙は 3 回）、メモリは `/usr/bin/time -l` の peak memory footprint。計測の後に素材とデータの場所は消した。

| 日付 | 項目 | 条件 | 結果 |
|---|---|---|---|
| 2026-12-09 | 初回の走査 | `tv lib scan`（1,000 冊の種類・題名・著者・ページ数・速い ID、データベースへの書き込み） | 215 ms（214〜227 ms）。メモリのピーク 4.4 MB。最初に作った素材は模様が 256 冊で一巡し、149 冊が同じ中身の複製だった（複製は全体のハッシュを読む）ので 260 ms |
| 2026-12-09 | 2 回目の走査（差分） | 変わっていない 1,000 冊 | 16.7 ms。メモリのピーク 3.8 MB |
| 2026-12-09 | 一覧の問い合わせ | `tv lib ls` の中（1,000 冊、出力を除く） | 題名の順 6.6 ms・著者の順 6.5 ms・最近開いた順 6.6 ms・加えた日の順 2.2 ms・パスの順 2.3 ms・語の絞り込み 1.2 ms（題名・著者の NFKC の正規化が差）。メモリのピーク 3.1 MB |
| 2026-12-09 | 表紙の作成 | `tv lib scan --covers`（1,000 枚、1 本のスレッド） | 7.03 秒（EPUB 8.4 ms／冊・zip 8.3 ms／冊・PDF 1.7 ms／冊。600×900 の JPEG の復号と縮小と JPEG の書き出し）。メモリのピーク 16.5 MB。書き込みごとに `fsync` していた最初の版は 851 枚で 10.1 秒（1 枚 11.8 ms） |
| 2026-12-09 | 表紙のキャッシュの大きさ | 長い辺 512 px の JPEG（品質 80）1,000 枚 | 合計 33,205,225 バイト（平均 33.2 KB、最小 5.0 KB、最大 41.3 KB。雑音の多い素材なので実物の表紙より大きめと推測）。作成済みのときの確かめ（1,000 冊）は 66〜69 ms |
| 2026-12-09 | 同期ファイルの大きさ | 1,000 冊、自分のファイル（位置・ハイライト 4 つ・題名／冊。併合した後） / 他の端末のファイル（位置・ハイライト 1 つ・題名／冊） | 1,158,362 バイト（1 冊 約 1.2 KB） / 428,464 バイト |
| 2026-12-09 | 同期（併合を含む 1 回） | `tv sync`（他の端末 2 台のファイル、2,500 件の変化を取り込み、自分のファイルを書く） / `--dry-run` / 変化なし（3 ファイル） | 80 ms（79〜81 ms）、メモリのピーク 18.7 MB / 36 ms / 70 ms、メモリのピーク 24.7 MB（変化が無いので書かない） |
| 2026-12-09 | 同期の内訳 | `make_bench_sync --measure`（2 ファイル / 3 ファイル） | 読み込みと解析 6.4 ms / 15.6 ms、ライブラリの記録の取り出し（1 冊 4 回の問い合わせ）18 ms / 20 ms、併合 1.1 ms / 1.6 ms、差分 0.4 ms / 0.2 ms。残り（約 30 ms）はライブラリへの取り込みとファイルの書き出し（`fsync` を含む） |
| 2026-12-09 | バイナリ | `tv`（リリース） | 6,823,776 バイト（6.5 MiB。v0.5.0 から +2.6 MB。§8.6） |
| 2026-12-09 | テスト | `cargo test -j 4`（作り直し済み） | tv-core 123 件 1.75 秒、tv-pdf 21 件 0.66 秒、tv-cli 1 件 |

---

## 12. 気づきの台帳（distill 待ち）

他のプロジェクトにも役立つ気づきを、その場で1行書く。まとまったら knowledge-base へ atomic note として distill し、状態を更新する（dotfiles の `shared-references/dev/workflow.md` の「D. 知識の循環」）。

| 日付 | 気づき | 出自（Step・R） | 状態 |
|---|---|---|---|
| 2026-12-09 | Tauri（WKWebView）のメモリは `open`（LaunchServices）で起動しないと WebKit の子プロセスがアプリの子として数えられない。端末から直接起動すると過小に測る | S0 | distill 済み → [[WKWebViewの子プロセスのメモリの数え方]] |
| 2026-12-09 | `pdfium-render` の `set_maximum_*` は縮小しかせず、指定しないと 72 dpi の大きさで描く。目標の幅・高さを明示する | S0 | distill 済み → [[pdfium-renderの描画サイズの指定]] |
| 2026-12-09 | WebView で 4K の画像を `<img>` の原寸で出すとめくりが 38〜107 ms、`createImageBitmap` でもメインスレッドが 100〜160 ms 止まる。Web Worker の復号で 1 ms になるがメモリのピークが増える | S0、R-034 | distill 済み → [[WebViewでの大きな画像の表示と復号の場所]] |
| 2026-12-09 | この Mac の cargo の設定（build-dir の集約）では `rm -rf target` ではクリーンビルドにならず `cargo clean` が要る | S0 | distill 済み → [[Cargoのbuild-dir集約]] |
| 2026-12-09 | Rust と Swift のつなぎは素の C ABI が最も軽い（依存 0、ビルド 2.4 秒）。UniFFI は依存 58 クレート・ビルド約 4 分（生成の CLI 機能を常に有効にすると 12 分超） | S0 | distill 済み → [[RustとSwiftのつなぎ方の比較]] |
| 2026-12-09 | `image` 0.25 の JPEG（zune-jpeg）は縮小しながらの復号を持たない。DCT の縮小（1/2・1/4・1/8）が要るなら `jpeg-decoder` の `Decoder::scale` を使う。ただし雑音の多い 4K の画像では時間は約 3 割しか減らない（ハフマンの復号が残る） | S1、R-034 | 候補 |
| 2026-12-09 | `unrar` クレートはファイルのパスでしか書庫を開けない（`Read + Seek` を渡せない）。ネットワークの保管場所を抽象化するなら、rar だけは一時ファイル等の別の道が要る | S1、R-011 | 候補 |
| 2026-12-09 | 先読みのキャッシュのメモリのピークは「キャッシュの上限＋復号の作業（約 70 MB、2 本）」になった。上限はメモリの予算から逆算して決める（S1 では 160 MiB → 96 MiB で 259 → 167 MB） | S1、R-034 | 候補 |
| 2026-12-09 | macOS の `/usr/bin/time -l` は peak memory footprint（phys_footprint の最大）も出す。CLI の計測なら `footprint` を別に呼ばなくてよい | S1 | 候補 |
| 2026-12-09 | `quick-xml` 0.42 は DTD の実体も外部実体も展開せず、テキスト中の実体参照を `Event::GeneralRef` として分けて返す。知らない実体の扱い（文字のまま残す等）は自分で書く。`roxmltree` は DTD を既定で拒む（`<!DOCTYPE html>` の付いた XHTML が読めない）ので、EPUB の XHTML には向かない | S2、R-014 | 候補 |
| 2026-12-09 | NFKC を 1 文字ずつかけると、半角カナの濁点（ﾞ U+FF9E）が結合文字 U+3099 になるだけで前の文字と合成されず「ｶﾞ」が「ガ」に当たらない。基底の文字と後ろの結合文字・半角の濁点をまとめて正規化し、元の位置への対応表を持つ | S2、R-026 | 候補 |
| 2026-12-09 | Rust の生文字列 `r#"…"#` は中に `"#`（`href="#id"`・`refines="#t"`）があるとそこで閉じる。XML・HTML の素材は `r##"…"##` で書く | S2 | 候補 |
| 2026-12-09 | `cargo build -p A --example X` は X だけを作り、A のバイナリは作り直さない。計測の前に `cargo build --release -p <bin のクレート>` を別に実行しないと古いバイナリで測ってしまう | S2 | 候補 |
| 2026-12-09 | `pdfium-render` 0.9.7 は `thread_safe` の機能を外すと `Pdfium::new` が `FPDF_InitLibrary` を呼ばず、最初のページの読み込みで SIGSEGV になる。専用のスレッドで直列に呼ぶ場合も `thread_safe` は付けたままにする | S3、R-035 | 候補 |
| 2026-12-09 | PDF の座標（左下が原点、`/Rotate`・MediaBox の原点のずれ）を表示の座標に直すには、PDFium の `FPDF_PageToDevice` で大きめの仮の描画先に 3 点を写してアフィン変換の係数を求めると、回転とずれを自前で扱わずに済む | S3、R-038 | 候補 |
| 2026-12-09 | 埋め込みなしの日本語のフォントの PDF は、PDFium のページの読み込みが英語だけの PDF の約 25 倍遅い（1 ページ 3 ms 対 0.12 ms）。ページを読み込む処理（ページラベル・しおりの行き先の位置・文字の索引）を全ページに掛けると秒単位になる | S3、R-039・R-040 | 候補 |
| 2026-12-09 | `pdfium-render` はページラベルをページを読み込んだときにしか引けない（文書のハンドルが非公開）。全ページのラベルを開くときに作らず、表示するページの分だけ引いて覚える | S3、R-039 | 候補 |
| 2026-12-09 | 余白を切り抜いて大きく出すとき、ページ全体を大きく描いてから切るとメモリのピークが倍以上になる（255 MB）。`set_origin` で原点をずらし、中身の範囲の大きさの描画先にだけ描く（87 MB） | S3、R-043 | 候補 |
| 2026-12-09 | bash で `"$var（"` のように変数の直後に全角の文字を書くと、全角の文字のバイトが変数名の一部とみなされ `unbound variable` になる。`${var}（` と波括弧で囲む | S3 | 候補 |
| 2026-12-09 | macOS の `File::sync_all`（`fsync`）は 1 回あたり数 ms かかり、表紙の原子的な書き込み（一時ファイル→`fsync`→rename）で 1 枚 11.8 ms（`fsync` を省くと 7.0 ms。素材が少し違うので概算）になった。作り直せるキャッシュは rename だけにし、`fsync` は正本のデータ（同期ファイル・端末 ID）に限る | S4、R-008 | 候補 |
| 2026-12-09 | `rusqlite` 0.43 の既定の機能は `cache`（hashlink）と `ffi-sqlite-wasm-rs`（wasm 用）。`default-features = false, features = ["bundled"]` で外せる。`bundled` の SQLite・serde_json を足して CLI のバイナリは +2.6 MB、C のビルドでリリースの作り直しは 41 秒 | S4 | 候補 |
| 2026-12-09 | 時計のずれた端末の間の「新しい方が勝つ」併合は、手元で書く時刻を「自分の時計」と「前の記録の時刻 + 1 ms」の大きい方にすると、遅れた時計の端末も次の更新で上書きできる。同じ時刻は端末 ID で決め、それでも決まらなければ JSON の文字列で決めると、併合の順に依らない | S4、R-006 | 候補 |
| 2026-12-09 | クラウドで運ぶ同期ファイルは、記録が変わらないときは書かない（書いた時刻だけの違いで書くと、クラウドが毎回運び、他の端末の同期を起こす） | S4、R-006 | 候補 |
| 2026-12-09 | 外から来る JSON は serde の構造体へ一気に読まず、`serde_json::Value` で受けて記録ごとに読むと、知らない種類・壊れた 1 件でファイル全体を捨てずに済む（版を上げずに項目を足せる） | S4、R-006 | 候補 |
| 2026-12-09 | zip（EPUB・cbz）の「大きさ＋先頭と末尾の 64 KiB」のハッシュは、末尾の中央ディレクトリに全項目の CRC-32 が入るので、真ん中の 1 バイトの違いも捉える。先頭と末尾だけが同じ別の本が起きうるのは PDF 等（S4 の衝突のテストは zip では作れず、PDF の形のファイルで作った） | S4、§4.2 | 候補 |
| 2026-12-09 | 計測の素材を模様の種（`% 256`）で作ると、256 冊で一巡して同じ中身の本ができ、書籍 ID が同じ複製として扱われて計測が歪んだ（走査 215 → 260 ms、表紙 1,000 → 851 枚）。素材は冊ごとに必ず違う中身にする | S4 | 候補 |
| 2026-12-09 | 題名の自然順は、NFKC＋小文字にしてから比べないと、全角の英字（`Ｃｏｍｉｃ`）が漢字の後ろに並ぶ | S4、R-008 | 候補 |

---

## 13. 変更履歴

PLAN.md 自体の変更（版を伴わないもの）を書く。

| 日付 | 内容 |
|---|---|
| 2026-12-09 | 初版作成。WISHLIST.md の補足の字下げを規約の形（半角スペース2つ＋`- `）に整えた（文言は変えていない） |
| 2026-12-09 | 利用者の回答で Q1〜Q8 を決定済みに移し、§9.3（iOS を見据えた API・SMB の内蔵の調べ）を足した。AGENTS.md・CLAUDE.md を作成 |
