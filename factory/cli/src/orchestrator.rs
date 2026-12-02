//! Runs one flow for one task: walks the graph, runs each node, records
//! telemetry, and lets the router decide at the end.
//!
//! Spend, steps and retries are capped here, not in prompts. A node that
//! cannot produce a verdict is an `error`, and `error` never falls through to
//! the next step (see `factory_core::flow::pick_next`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use factory_core::Outcome;
use factory_core::config::{EngineKind, FactoryConfig};
use factory_core::events::{RunEvent, Task};
use factory_core::flow::{Flow, FlowNode, NodeKind, parse_flow};
use factory_core::gates::{GateExit, Tier};
use factory_core::pricing::{Usage, cost_usd};
use factory_core::prompt::{PromptInput, build_prompt};
use factory_core::roles::{RoleDef, parse_role};
use factory_core::router::decision::parse_decisions;
use factory_core::router::policy::{default_policy, parse_policy};
use factory_core::router::{Choice, DecisionRecord, route};
use factory_core::run::RunState;
use factory_core::verdict::{check_verdict, schema_for_role};
use serde_json::Value;

use crate::engine::{Backend, run_agent};
use crate::gates::{Ctx, run_gates};
use crate::git;
use crate::util::{append_line, new_id, now_iso, read_optional, slug};

/// Actions a flow may name.
pub const ACTIONS: &[&str] = &["publish"];

pub struct RunArgs {
    pub task: Task,
    pub flow: String,
    pub engine: EngineKind,
    pub in_place: bool,
    pub scenario: BTreeMap<String, Value>,
}

#[derive(Debug)]
pub struct RunSummary {
    pub run_id: String,
    pub engine: EngineKind,
    pub outcome: Outcome,
    pub reason: Option<String>,
    pub decision: Option<Choice>,
    pub decision_id: Option<String>,
    pub cost_usd: f64,
    pub cost_known: bool,
    pub workdir: PathBuf,
    pub telemetry: PathBuf,
    pub commit: Option<String>,
}

struct NodeResult {
    outcome: Outcome,
    reason: Option<String>,
    output: Option<Value>,
    model: Option<String>,
    usage: Usage,
    cost: Option<f64>,
}

impl NodeResult {
    fn plain(outcome: Outcome, reason: Option<String>) -> Self {
        Self { outcome, reason, output: None, model: None, usage: Usage::default(), cost: Some(0.0) }
    }
}

struct Runner<'a> {
    root: &'a Path,
    cfg: &'a FactoryConfig,
    args: &'a RunArgs,
    flow: Flow,
    run_id: String,
    workdir: PathBuf,
    telemetry: PathBuf,
    state: RunState,
    roles: BTreeMap<String, RoleDef>,
    decision: Option<Choice>,
    decision_id: Option<String>,
    commit: Option<String>,
}

pub fn load_flow(root: &Path, cfg: &FactoryConfig, name: &str) -> Result<Flow, String> {
    let path = root.join(&cfg.paths.flows_dir).join(format!("{name}.json"));
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    parse_flow(&text, &path.display().to_string())
}

pub fn load_role(root: &Path, cfg: &FactoryConfig, name: &str) -> Result<RoleDef, String> {
    let path = root.join(&cfg.paths.agents_dir).join(format!("{name}.md"));
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    parse_role(&text, &path.display().to_string())
}

pub async fn run(root: &Path, cfg: &FactoryConfig, args: &RunArgs) -> Result<RunSummary, String> {
    let flow = load_flow(root, cfg, &args.flow)?;
    let run_id = new_id("run");
    let workdir = if args.in_place {
        root.to_path_buf()
    } else {
        let branch = format!("factory/{}-{}", slug(&args.task.id), run_id.rsplit('-').next().unwrap_or(&run_id));
        let dir = root.join(&cfg.paths.worktrees_dir).join(&run_id);
        git::add_worktree(root, &dir, &branch, &cfg.git.base_branch)?
    };
    let telemetry = root.join(&cfg.paths.runs_dir).join(format!("{run_id}.jsonl"));
    let mut r = Runner {
        root,
        cfg,
        args,
        state: RunState::new(&flow.name),
        flow,
        run_id,
        workdir,
        telemetry,
        roles: BTreeMap::new(),
        decision: None,
        decision_id: None,
        commit: None,
    };
    r.go().await
}

impl Runner<'_> {
    fn emit(&self, e: &RunEvent) -> Result<(), String> {
        append_line(&self.telemetry, &serde_json::to_string(e).map_err(|e| e.to_string())?)
    }

    async fn go(&mut self) -> Result<RunSummary, String> {
        self.emit(&RunEvent::RunStart {
            run_id: self.run_id.clone(),
            ts: now_iso(),
            flow: self.flow.name.clone(),
            task: self.args.task.clone(),
            engine: self.args.engine.as_str().into(),
        })?;
        let mut current = Some(self.flow.start.clone());
        let mut last = (Outcome::Error, Some("flow did not start".to_string()));
        let mut steps = 0;
        while let Some(id) = current.take() {
            let node =
                self.flow.nodes.get(&id).cloned().ok_or_else(|| format!("flow {}: no node {id}", self.flow.name))?;
            if node.kind() == NodeKind::End {
                break;
            }
            steps += 1;
            if steps > self.cfg.engines.max_steps {
                last = (Outcome::Budget, Some(format!("max_steps:{}", self.cfg.engines.max_steps)));
                break;
            }
            let attempt = {
                let v = self.state.visits.entry(id.clone()).or_insert(0);
                *v += 1;
                *v
            };
            let role = node.role.clone().unwrap_or_else(|| format!("{:?}", node.kind()).to_lowercase());
            self.emit(&RunEvent::NodeStart {
                run_id: self.run_id.clone(),
                ts: now_iso(),
                node: id.clone(),
                role: role.clone(),
                attempt,
            })?;
            let started = Instant::now();
            let res = self.node(&node, attempt).await;
            self.state.add_cost(res.cost);
            let next = factory_core::flow::pick_next(&self.flow, &id, res.outcome, &self.state.visits);
            if let (Some(to), Some(reason)) = (&next.to, &next.reason)
                && self.flow.nodes.get(to).is_some_and(|n| n.kind() == NodeKind::Route)
            {
                self.state.reason_in = Some(reason.clone());
            }
            eprintln!(
                "{:<8} {:<14} {:<8}{}",
                res.outcome.as_str(),
                id,
                format!("#{attempt}"),
                res.reason.as_deref().map(|r| format!(" {r}")).unwrap_or_default()
            );
            self.emit(&RunEvent::NodeEnd {
                run_id: self.run_id.clone(),
                ts: now_iso(),
                node: id.clone(),
                role,
                attempt,
                outcome: res.outcome,
                reason: res.reason.clone(),
                output: res.output,
                model: res.model,
                usage: res.usage,
                cost_usd: res.cost,
                duration_ms: started.elapsed().as_millis() as u64,
                next: next.to.clone(),
                next_reason: next.reason.clone(),
            })?;
            last = (res.outcome, res.reason);
            if next.to.is_none()
                && let Some(reason) = next.reason
            {
                // Stopped without reaching an end node.
                last = (if last.0 == Outcome::Budget { Outcome::Budget } else { Outcome::Error }, Some(reason));
            }
            current = next.to;
        }
        let (outcome, reason) = match self.decision {
            Some(Choice::Auto) if last.0 == Outcome::Pass => (Outcome::Pass, None),
            Some(Choice::Ask) => (Outcome::Ask, self.state.reason_in.clone().or(last.1)),
            _ => last,
        };
        self.emit(&RunEvent::RunEnd {
            run_id: self.run_id.clone(),
            ts: now_iso(),
            outcome,
            reason: reason.clone(),
            decision: self.decision.map(|c| format!("{c:?}").to_lowercase()),
            cost_usd: self.state.cost_usd,
            cost_known: self.state.cost_known,
        })?;
        Ok(RunSummary {
            run_id: self.run_id.clone(),
            engine: self.args.engine,
            outcome,
            reason,
            decision: self.decision,
            decision_id: self.decision_id.clone(),
            cost_usd: self.state.cost_usd,
            cost_known: self.state.cost_known,
            workdir: self.workdir.clone(),
            telemetry: self.telemetry.clone(),
            commit: self.commit.clone(),
        })
    }

    async fn node(&mut self, node: &FlowNode, attempt: u32) -> NodeResult {
        match node.kind() {
            NodeKind::Agent => self.agent(node, attempt).await,
            NodeKind::Gates => self.gates(node.tier.unwrap_or(Tier::Quick)),
            NodeKind::Route => self.route(),
            NodeKind::Action => self.action(node.action.as_deref().unwrap_or("")),
            NodeKind::End => NodeResult::plain(Outcome::Pass, None),
        }
    }

    fn role(&mut self, name: &str) -> Result<RoleDef, String> {
        if let Some(r) = self.roles.get(name) {
            return Ok(r.clone());
        }
        let r = load_role(self.root, self.cfg, name)?;
        self.roles.insert(name.into(), r.clone());
        Ok(r)
    }

    async fn agent(&mut self, node: &FlowNode, attempt: u32) -> NodeResult {
        let name = node.role.clone().unwrap_or_default();
        if self.state.cost_usd >= self.cfg.engines.budget_usd_per_run {
            return NodeResult::plain(
                Outcome::Budget,
                Some(format!("budget:{:.2}", self.cfg.engines.budget_usd_per_run)),
            );
        }
        let role = match self.role(&name) {
            Ok(r) => r,
            Err(e) => return NodeResult::plain(Outcome::Error, Some(e)),
        };
        let Some(model_id) = self.cfg.model_for(&name).map(str::to_string) else {
            return NodeResult::plain(Outcome::Error, Some(format!("no model for role {name}")));
        };
        let diff = node.diff.then(|| git::diff(&self.workdir, &self.cfg.git.base_branch));
        let mut inputs = BTreeMap::new();
        for input in &node.inputs {
            match read_optional(&self.root.join(input)) {
                Ok(Some(text)) => {
                    inputs.insert(input.clone(), text);
                }
                Ok(None) => return NodeResult::plain(Outcome::Error, Some(format!("input {input} does not exist"))),
                Err(e) => return NodeResult::plain(Outcome::Error, Some(e)),
            }
        }
        let prompt = build_prompt(&PromptInput {
            task: &self.args.task,
            attempt,
            prior: &self.state.outputs,
            gates: self.state.gates.as_ref(),
            diff: diff.as_deref(),
            inputs: &inputs,
        });
        let backend = match self.args.engine {
            EngineKind::Fake => Backend::Fake { scenario: &self.args.scenario },
            EngineKind::Strands => {
                Backend::Model { id: &model_id, openai_base_url: self.cfg.engines.openai_base_url.as_deref() }
            }
        };
        let reply = run_agent(backend, &role, &prompt, schema_for_role(&name), &self.workdir).await;
        let cost = cost_usd(&self.cfg.price_table(), &reply.model, &reply.usage);
        let base = NodeResult {
            outcome: Outcome::Error,
            reason: None,
            output: reply.value.clone(),
            model: Some(reply.model.clone()),
            usage: reply.usage,
            cost,
        };
        if let Some(e) = reply.error {
            return NodeResult { reason: Some(e), ..base };
        }
        match check_verdict(&name, reply.value.as_ref()) {
            Ok(c) => {
                self.state.outputs.insert(name, c.value);
                NodeResult { outcome: c.outcome, reason: c.reason, ..base }
            }
            Err(e) if reply.text.trim().is_empty() => NodeResult { reason: Some(e), ..base },
            Err(e) => NodeResult {
                reason: Some(format!("{e}; reply text: {}", factory_core::prompt::clip(&reply.text, 300))),
                ..base
            },
        }
    }

    fn gates(&mut self, tier: Tier) -> NodeResult {
        let target = self.root.join("target");
        let ctx = Ctx { dir: &self.workdir, target_dir: &target, config: self.cfg };
        let (run, skipped) = run_gates(&ctx, tier, |r| eprintln!("         {}", crate::gates::render_line(r)));
        self.state.changed_paths = git::changed_paths(&self.workdir, &self.cfg.git.base_branch).unwrap_or_default();
        let outcome = match run.exit() {
            GateExit::Passed => Outcome::Pass,
            GateExit::Failed | GateExit::CouldNotLook => Outcome::Fail,
            GateExit::DidNotRun => Outcome::Error,
        };
        let reason = (outcome != Outcome::Pass).then(|| run.headline(&skipped));
        let output = serde_json::to_value(&run).ok();
        self.state.gates = Some(run);
        NodeResult { output, ..NodeResult::plain(outcome, reason) }
    }

    fn route(&mut self) -> NodeResult {
        let features = self.state.features(self.cfg);
        let fallback = default_policy(self.cfg.autonomy.ask_below_confidence, self.cfg.engines.budget_usd_per_run);
        let policy_text = match read_optional(&self.root.join(&self.cfg.paths.policy_file)) {
            Ok(t) => t,
            Err(e) => return NodeResult::plain(Outcome::Error, Some(e)),
        };
        let policy = match parse_policy(policy_text.as_deref(), &fallback) {
            Ok(p) => p,
            Err(e) => return NodeResult::plain(Outcome::Error, Some(e)),
        };
        let decisions_path = self.root.join(&self.cfg.paths.decisions_file);
        let (history, _bad) = match read_optional(&decisions_path) {
            Ok(t) => parse_decisions(t.as_deref().unwrap_or("")),
            Err(e) => return NodeResult::plain(Outcome::Error, Some(e)),
        };
        let past: Vec<_> = history.iter().map(DecisionRecord::past).collect();
        let result = route(&features, &policy, &self.cfg.route_options(), &past);
        let id = new_id("dec");
        let record = DecisionRecord::new(
            id.clone(),
            now_iso(),
            self.run_id.clone(),
            self.args.task.id.clone(),
            features,
            result,
        );
        self.decision = Some(record.choice);
        let output = serde_json::to_value(&record).ok();
        // A fake run's decision is not evidence about the router: it never
        // enters the log that `learn` reads.
        if self.args.engine != EngineKind::Fake {
            let line = match serde_json::to_string(&record) {
                Ok(l) => l,
                Err(e) => return NodeResult::plain(Outcome::Error, Some(e.to_string())),
            };
            if let Err(e) = append_line(&decisions_path, &line) {
                return NodeResult::plain(Outcome::Error, Some(e));
            }
            self.decision_id = Some(id);
        }
        let outcome = match record.choice {
            Choice::Auto => Outcome::Pass,
            Choice::Ask => Outcome::Ask,
        };
        NodeResult { output, ..NodeResult::plain(outcome, Some(record.reason)) }
    }

    fn action(&mut self, action: &str) -> NodeResult {
        match action {
            "publish" => {
                if self.decision != Some(Choice::Auto) {
                    return NodeResult::plain(Outcome::Pass, Some("not published: the router asked a human".into()));
                }
                if self.args.engine == EngineKind::Fake {
                    return NodeResult::plain(Outcome::Pass, Some("not published: fake engine".into()));
                }
                if self.args.in_place {
                    return NodeResult::plain(Outcome::Pass, Some("not published: --in-place".into()));
                }
                let msg =
                    format!("{}\n\nfactory run {} (task {})\n", self.args.task.title, self.run_id, self.args.task.id);
                match git::commit_all(&self.workdir, &msg) {
                    Ok(Some(c)) => {
                        self.commit = Some(c.clone());
                        NodeResult::plain(
                            Outcome::Pass,
                            Some(format!("committed {c} locally; push and PR are not automated yet")),
                        )
                    }
                    Ok(None) => NodeResult::plain(Outcome::Pass, Some("nothing to commit".into())),
                    Err(e) => NodeResult::plain(Outcome::Error, Some(e)),
                }
            }
            other => NodeResult::plain(Outcome::Error, Some(format!("unknown action {other}"))),
        }
    }
}
