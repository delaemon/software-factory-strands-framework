# ローカルの OSS LLM で動かす（Apple Silicon Mac）

`factory.config.json` の既定は、同じマシンの Ollama（OpenAI 互換 API）です。
Strands の OpenAI プロバイダを Chat Completions モードで使うので、llama.cpp server・LM Studio・vLLM でも
`engines.openaiBaseUrl` を変えるだけで動きます。

## 想定マシン: iMac 24" (2021), M1 8コア / 16GB / 1TB

| 項目 | 目安 |
| --- | --- |
| 載るモデル | 7〜8B（Q4, 約5GB）は余裕、14B（Q4, 約9GB）はぎりぎり実用。30B 超は不可 |
| 速度 | 8B で生成 15〜25 tok/s 程度。プロンプト処理（数千トークン）に 1 ノードあたり数十秒 |
| 1 ラン | implementer の往復次第で数十分〜1時間。ゲート（cargo build/test、ミュータント）も同じ Mac で走る |
| ディスク | `target/` が 20GB 前後（ミュータント用に別途） |

16GB は「モデル + KV キャッシュ + cargo ビルド」で共有されます。ラン中は重い作業を避けてください。

## セットアップ

```sh
# 1. Rust（1.96 以上）
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
# 2. Ollama（https://ollama.com からアプリ、または brew install ollama）
# 3. モデル（config の engines.models と同じ名前。ライブラリにあるタグか確認すること）
ollama pull qwen3:8b
ollama pull qwen2.5-coder:14b
# 4. コンテキスト長を広げて起動（既定は短く、エージェントのプロンプトが黙って切り詰められる）
OLLAMA_CONTEXT_LENGTH=16384 ollama serve
```

```sh
# 5. 確認：fake → ゲート → 実モデル
cargo run -p factory -- run --engine fake --task-title smoke
cargo run -p factory -- gates --tier fast
cargo run -p factory -- run --task-title "README の使い方に analyze の例を追加"
```

## 期待値と見方

- 小さいモデルは構造化出力（verdict）を崩しがちです。崩れたノードは **error** になり、ルーターが人間に回します。誤って green にはなりません。
- `factory analyze` でロール × モデルごとの pass/fail/error が見られます。error が多いロールだけ大きいモデルにする、が基本の調整です。
- 時間の上限はまだありません（`maxSteps` とリトライ上限のみ）。

## モデルを替える

`engines.models` の値を `openai/<ollama のモデル名>` にし、`engines.prices` に同じ名前で単価 0 を登録します
（未登録だとコストは「不明」と表示されます。0 とはみなしません）。
