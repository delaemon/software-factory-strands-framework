# software-factory-strands-framework

[Strands Agents Rust SDK](https://strandsagents.com/blog/strands-agents-rust-harness-sdk/)（`strands` / `strands-harness`）を中核に据えた **ソフトウェアファクトリー** です。
エージェントのグラフがソフトウェアを変更し、その過程を自分で計測します。

- **プロダクトループ**: タスク → triage → plan → implement → gates(quick) → qa → review → gates(full) → route → publish
- **ファクトリーループ**: テレメトリを分析し、ファクトリー自身（プロンプト・フロー・閾値・ロール）への改善を提案する（現状はスケルトン）

すべて Rust の 1 つの Cargo workspace で、依存は `cargo` と POSIX shell だけです。

## 構成

| パス | 内容 |
| --- | --- |
| `factory/core` | 純粋なコア。フローエンジン、verdict スキーマ、ルーター＋学習、ゲート語彙、価格、分析。時計・乱数・I/O なし（`boundary` ゲートで強制） |
| `factory/cli` | 唯一のシェル（`factory` バイナリ）。各エージェントノードを Strands harness agent として実行し、ゲート・テレメトリ・決定ログを扱う |
| `factory/agents` | ロール定義（`tools` は Strands harness の組み込みツール名） |
| `factory/flows` | `change`（プロダクトループ）、`improve`（スケルトン） |
| `apps/orders` | 対象サンプル。API + キュー + ワーカーのマイクロサービス（Rust に移植） |
| `decisions/` | ask/automate の全決定と学習済みポリシー |
| `docs/` | 設計（`DESIGN.md`）、契約（`CONTRACT.md`）、失敗台帳（`LEDGER.md`） |

## 使い方

```sh
# ゲート（fast: 秒 / quick: clippy+テスト / full: e2e+ミュータント+CI 整合）
cargo run -p factory -- gates --tier fast
cargo run -p factory -- gates --tier full

# fake エンジンで change フローを最後まで流す（モデル呼び出しなし、結果は FAKE と明示）
cargo run -p factory -- run --engine fake --task-title "README に例を追加"

# シナリオで fake の verdict を差し替えて、ルーターの各経路を試す
echo '{"qa": {"verified": false, "summary": "検証できず", "evidence": []}}' > /tmp/s.json
cargo run -p factory -- run --engine fake --task-title t --fake-scenario /tmp/s.json

# 人間による決定の解決 → 閾値学習 → 分析
cargo run -p factory -- decisions resolve --id dec-... --verdict unneeded
cargo run -p factory -- policy learn
cargo run -p factory -- analyze
```

実モデル（`--engine strands`、既定）は `factory.config.json` の `engines.models` に従います。既定は同じマシンの
**Ollama 上の OSS モデル**（OpenAI 互換 API）で、16GB の Apple Silicon Mac 向けの設定です。手順は
[`docs/LOCAL_LLM.md`](docs/LOCAL_LLM.md)。`bedrock/…`・`anthropic/…` にも切り替えられます。

## 原則

- **動かなかったガードを、通ったガードに見せない。** exit 0=ok / 1=FAIL / 2=見られなかった(FAIL) / 3=実行されず（決して pass ではない）
- エージェントの「完了」は証拠ではない。verdict が無い・不正なら error。QA の「検証できず」は green ではない
- 目的関数は **生き残った検証済み変更 / ドル**。出力量（PR 数・行数）ではない
- fake の結果は実結果として扱わない（publish しない・決定ログに入れない・分析から除外）
