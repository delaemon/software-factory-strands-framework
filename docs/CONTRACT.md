# Contract

Build-time agreements between the parts of the factory. Change one side only
together with the other.

## Role verdicts

Every agent node ends with the Strands structured-output tool. The schema per
role is `factory_core::verdict::schema_for_role`; the mapping to an outcome is
`check_verdict`:

| role | pass when | otherwise |
| --- | --- | --- |
| triage | `actionable: true` | `fail` (`not_actionable`) |
| planner | non-empty `steps` | error |
| implementer | `status: done` | `fail` (`implementer_blocked`) |
| qa | `verified: true` **and** non-empty `evidence` | `fail` (`qa_not_verified`, `qa_no_evidence`) |
| reviewer | `verdict: approve` | `fail` (`changes_requested`) |

No structured output, or one that does not match the schema, is `error`.

## Outcomes and edges

Outcomes: `pass`, `fail`, `ask`, `budget`, `error`. An edge without `when`
matches `pass` only; `"*"` matches any. A node with no matching edge goes to
the route node with reason `unhandled_outcome:<node>:<outcome>`, which is a hard
ask. An edge whose target already ran `maxAttempts` times goes to the route node
with `attempts_exhausted:<node>`.

## Gates node

`ok` ⇒ `pass`; `FAIL` (exit 1 or 2) ⇒ `fail`; `did not run` (exit 3) ⇒ `error`.

## Telemetry

`telemetry/runs/<run_id>.jsonl`, one `RunEvent` per line (`run_start`,
`node_start`, `node_end`, `run_end`), see `factory_core::events`. `cost_usd`
is `null` for a model without a known price.

## Decisions

`decisions/decisions.jsonl`, one `DecisionRecord` per line, written only by real
(non-fake) runs, resolved in place by `factory decisions resolve`.
