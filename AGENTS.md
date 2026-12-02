# AGENTS.md

The contract for every coding agent working in this repository: the factory's
own role agents (Strands harness agents) and any outside engine (Claude Code,
Codex, Gemini CLI). Engine-specific files (`CLAUDE.md`, …) add to this; they
never restate it.

## What this repository is

A **software factory** built on the Strands Agents Rust SDK: a graph of agents
that changes software and measures itself doing it. Two loops share the same
machinery:

1. **Product loop**: a task becomes a verified change to the application
   (`apps/orders`, the sample it is pointed at).
2. **Factory loop**: run telemetry is analysed, and the factory proposes changes
   to *itself* (prompts, flows, routing thresholds, roles). Those go through the
   product loop like any other change. *(Skeleton: see the open issues.)*

Everything project-specific lives in `factory.config.json`.

| Path | Holds |
| --- | --- |
| `factory.config.json` | What the factory is pointed at, which model plays which role, how autonomous it is, the gate commands and the mutants. |
| `apps/orders/` | The sample: API + queue + worker services in Rust (`core` is pure). |
| `factory/core/` | The pure core: flow engine, verdicts, router + learning, gate vocabulary, pricing, analysis. No clock, randomness or I/O. |
| `factory/cli/` | The one shell (`factory` binary): runs flows on Strands harness agents, runs gates, writes telemetry and decisions. |
| `factory/agents/` | Role definitions: front matter (`name`, `purpose`, `tools`, `max_turns`) + instructions. |
| `factory/flows/` | `change` (product loop), `improve` (skeleton). |
| `decisions/` | Every ask-vs-automate decision and how it resolved (append-only), and the learned policy. |
| `docs/LEDGER.md` | Every failure the factory has had, and the check that catches it now. |

## The one rule

**A guard that cannot run must not look like a guard that passed.**

| exit | means | shown as |
| --- | --- | --- |
| 0 | ran, passed | `ok` |
| 1 | ran, failed | `FAIL` |
| 2 | could not look | `FAIL` |
| 3 | not configured / did not run | `note did not run`, never a pass |

The same holds for agents: an agent saying "done" is not evidence. A change is
green only when the deterministic gates pass **and** the reviewer and QA
verdicts (structured output, validated against a schema) say so. No verdict or
an invalid verdict is an error, never a pass. QA that "could not verify" is not
green. A run on the `fake` engine is labelled as such everywhere, is never
published, never enters the decisions log and is excluded from analysis.

## How autonomy works

- Configured in `factory.config.json` → `autonomy`: green gates + approving
  review ⇒ auto, changes to the factory included, **except a reviewer risk of
  `high`, which always asks a human**.
- The **router** (`factory/core/src/router/`) has hard rules (failed gates,
  gates that did not run, exhausted attempts, guard weakening, high risk, …)
  that always ask, and a soft confidence score compared with a learned
  per-bucket threshold.
- When a human resolves a decision (`needed`, `unneeded`, `wrong_auto`),
  `factory policy learn` moves that bucket's threshold one step, never on fewer
  than the minimum samples, each move explained in `decisions/policy.json`.
- Spend, steps and retries are capped by the orchestrator, not by prompts.

## Measuring, not counting

The objective is **verified, surviving change per dollar**, never output
volume. Telemetry (`telemetry/runs/*.jsonl`) carries cost, tokens, outcome,
attempts and gate verdicts per node, role and model; `factory analyze` reads it.
A model without a known price makes the cost *unknown*, never zero.

## Working rules

- **Default to one agent per task.** Fan out only for independent subtasks; each
  writer gets its own worktree/branch.
- **Pure core, one shell.** Clocks, randomness, processes and I/O live in
  `factory/cli` and the services' `main.rs`/`lib.rs` shells; the `boundary` gate
  enforces it for the units listed in `factory.config.json`.
- **When adding a test, ask whether a plausible bug would fail it. If not, add a
  mutant** to `factory.config.json`. Mutants damage behaviour, never data.
- **Prose is missed.** A rule worth keeping is worth a gate. This file is
  advice; `factory gates` is the verdict.
- **Record failures as checks.** A new failure gets a `docs/LEDGER.md` row and a
  test or gate that fails without the fix.
- Depend on `cargo` and POSIX shell only. A new crate needs a reason in the
  change description.

## Gates

`cargo run -p factory -- gates --tier fast|quick|full`. Only `full` may say
"all gates pass"; the others name what they skipped.

## Branches

`main` is the integration branch. Factory runs work on `factory/<task>-<id>`
worktrees under `.factory/worktrees/` and never rewrite pushed history.
