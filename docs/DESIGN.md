# 設計

`software-factory-framework`（TypeScript 版）のコンセプトを引き継ぎ、Strands Agents
Rust SDK を中核に据えて作り直したもの。

## 最初に決めた 4 つのこと

| 論点 | 決定 | 理由 |
| --- | --- | --- |
| アーキテクチャ | **全部 Rust**。1 つの Cargo workspace、`strands-harness` をライブラリとして直接使う | 「依存は node と POSIX のみ」を「cargo と POSIX のみ」に置き換え、ファクトリーとエージェント実行の間にプロセス境界や JSON 往復を作らない |
| 対象アプリ | `orders` を **Rust に移植** | ファクトリー自身と同じ言語・同じゲートで検証でき、ミュータントも同じ仕組みで回せる |
| モデル | **今は fake で検証、実呼び出しは後** | 実モデル設定は config に書くが、検証は `strands::testing::MockModel` で行う。fake 結果はどこでも fake と表示する |
| スコープ | **中核 MVP を main に push** | プロダクトループ全体＋ゲート＋ルーター学習＋決定ログ＋テレメトリ＋簡易分析。GitHub 連携・improve ループ・eval フローはスケルトンと issue |

## Strands をどう使っているか

- 各エージェントノード = 新しい harness agent 1 つ（`create_harness`）
  - `instructions` = ロールファイルの本文
  - `builtin_tools` = ロールの `tools`（`shell`, `read`, `write`, `edit`, …）。それ以外は渡さない
  - `session` / `memory` / `skills` は Off（ノード間・ラン間で記憶を持たせない）
  - `invoke_with` の `structured_output_schema` = ロールの verdict スキーマ（`schemars` で生成）。SDK が検証し、不正ならモデルに修正させる（最大 3 回）
  - `limits.turns` = ロールの `max_turns`
- `fake` エンジンは同じ harness を `MockModel` で動かす。エージェントループ・ツール配線・構造化出力の経路はオフラインでも本物が通る
- usage は `AgentResult::metrics().accumulated_usage` から取り、`input_tokens` はキャッシュを含まない（disjoint）前提で価格計算する（`docs/LEDGER.md` #1）
- harness の組み込みツールはプロセスの cwd で動くため、ノード実行前にワークツリーへ `set_current_dir` する

## TypeScript 版との差分

| | TS 版 | この版 |
| --- | --- | --- |
| エージェント実行 | `claude -p` を子プロセスで起動 | Strands harness をインプロセスで実行。モデルは provider 非依存（`bedrock/…`, `anthropic/…`, `openai/…`） |
| verdict | 出力テキストから JSON を抽出 | SDK の structured output（スキーマ検証＋自動リトライ） |
| ツール制限 | `allowedTools` パターン | harness 組み込みツールの明示リスト（今後 Cedar ポリシーで shell を絞る：issue） |
| テレメトリ | OTLP レシーバー + DuckDB | JSONL + Rust の集計（OTel エクスポートは strands の `otel` feature で後日：issue） |
| 純粋性 | `*.shell.ts` 規約 + boundary ゲート | 純粋クレート（`factory-core`, `orders-core` 等）の依存許可リスト＋禁止トークン |
| GitHub 連携 | Actions でラベル起動・PR・自動マージ | ローカルコミットまで（push/PR/自動マージは issue） |

## 既知の制約

- 価格表（`factory/core/src/pricing.json`）はプレースホルダで `verified: false`。分析レポートはそう表示する
- `set_current_dir` を使うため、1 プロセスで並列に複数ランは走らせない（ラン単位でプロセスを分ける）
- ミュータントのうち「コンパイルが通らない」ものも killed と数える
