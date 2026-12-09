# teraviewer

EPUB・画像・PDF のビューワー（Rust コア）。AI エージェント（Claude Code・Codex・Gemini・Hermes）向けの入口。詳細はすべて PLAN.md にある。

## 最初に読む

1. `PLAN.md`（唯一の正本。目的・仕様・要望一覧・ステップ・版・計測・気づきの台帳）
   - 利用者の要望の原文は `WISHLIST.md`（1行1要望で行頭にハイフンを付けない。要望の間に空白行。補足は空白行なしの改行＋半角スペース2つ＋`- `）
2. dotfiles の開発規約（ローカル `~/Github/dotfiles/shared-references/dev/`、クラウド `~/dotfiles/shared-references/dev/`）: `workflow.md`・`principles.md`・`versioning.md`。読めない環境では下の「規則の要約」に従う。

## 規則の要約

- 要望は WISHLIST.md から PLAN §7 に転記し、§8 のステップに割り当ててから実装する。チャットでの依頼は WISHLIST.md に1項目足してから転記する。
- コア（`tv-core`。GUI・OS 非依存）を先に作り、単体テストで固める。外部から来るファイル（壊れた・悪意のある zip・EPUB・PDF・画像）は信用しない前提で解釈する。
- 本のファイルは読み取り専用。移動・削除・上書きをしない（PLAN §4.1）。
- 省資源: UI のスレッドで重い処理をしない。性能に関わる変更は計測して PLAN §11 に記録する。
- 見た目と操作感は参照アプリ（ブック・プレビュー。PLAN §3）に合わせる。
- ステップを完了するたびに版を上げ（`scripts/bump_version.sh minor|patch|major`）、報告の先頭に `版: vX → vY` と書く。メインの画面に版を常に表示する。
- PLAN.md を更新してから commit し、`git push origin main --follow-tags` する。push 先のリポジトリとブランチを報告する。
- 実装の依頼では、push の後に、利用者が使う場所（`/Applications`）の古い版を置き換えるまで行う（利用者が不要と言ったときを除く。手順は S5 で整える）。
- 他のプロジェクトにも役立つ気づきは PLAN §12 に1行書き、たまったら knowledge-base へ distill する。

## コマンド

```bash
cargo test                      # コア・CLI の単体テスト（GUI を含まない既定のビルド対象）
cargo clippy --all-targets
cargo run -p tv-cli -- --version
scripts/bump_version.sh minor "S<n>: <要約>"   # 版を上げて commit・タグ
```

フロントエンド・GUI のビルドと `/Applications` への入れ替えの手順は PLAN §1.3・§8（各ステップの詳細は `docs/steps/`）を見る。画面の表記は英語（PLAN §9.1 Q10）。
