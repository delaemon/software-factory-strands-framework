# Ledger

Every failure the factory has had, and the check that catches it now. A row
without a check is not done.

| # | Failure | Cause | Check that catches it now |
| --- | --- | --- | --- |
| 1 | Run cost under-reported for cached prompts | The cost formula subtracted cache tokens from `input_tokens`, but Strands (like the Anthropic API) reports `input_tokens` *excluding* cache reads and writes: the counters are disjoint | `pricing::tests` in `factory/core/src/pricing.rs` prices disjoint counters |
| 2 | The secrets gate flagged its own source | The credential patterns were written as literals in the gate file | Patterns are assembled at run time; the `secrets` gate runs on its own source in every `fast` tier |
| 3 | A fake decision could teach the router | Fake runs reached the route node like real ones | `fake-decisions-logged` mutant + `green_fake_run_is_labelled_and_leaves_no_decision` |
| 4 | A fake run wrote a decision to the log | The mutation gate built mutants into the shared `target/`, so after it ran `target/debug/factory` was the binary of the last mutant (`fake-decisions-logged`), and the next `factory run` used it | Mutants build in `target/mutants` (`mutant_target_dir`, test `mutants_never_build_into_the_shared_target`) |
| 5 | `factory-test` failed after a run's worktree was removed | Worktree runs share `target/`; cargo did not rebuild the test when only the checkout path changed, so its compile-time `env!("CARGO_MANIFEST_DIR")` still named the deleted worktree | `fake_run.rs` reads `CARGO_MANIFEST_DIR` at run time; reproduced by a fake run, removing its worktree, then `gates --tier full` (manual for now; automating it is issue #10) |
| 6 | Real models could not have run: every configured id was sent to Bedrock as is | `ModelSource::Id` is a *Bedrock* model id in the Strands SDK; the engine passed `bedrock/...` (and would have passed `openai/...`) straight through. Only the fake engine had ever run | Ids are parsed by `factory_core::models::parse_model_ref` (config rejects an id without a provider), the engine builds the provider's model; `tests/openai_compatible.rs` runs the whole flow over HTTP against a stand-in server; mutant `openai-provider-prefix-sent` |
