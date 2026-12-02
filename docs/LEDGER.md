# Ledger

Every failure the factory has had, and the check that catches it now. A row
without a check is not done.

| # | Failure | Cause | Check that catches it now |
| --- | --- | --- | --- |
| 1 | Run cost under-reported for cached prompts | The cost formula subtracted cache tokens from `input_tokens`, but Strands (like the Anthropic API) reports `input_tokens` *excluding* cache reads and writes: the counters are disjoint | `pricing::tests` in `factory/core/src/pricing.rs` prices disjoint counters |
| 2 | The secrets gate flagged its own source | The credential patterns were written as literals in the gate file | Patterns are assembled at run time; the `secrets` gate runs on its own source in every `fast` tier |
| 3 | A fake decision could teach the router | Fake runs reached the route node like real ones | `fake-decisions-logged` mutant + `green_fake_run_is_labelled_and_leaves_no_decision` |
