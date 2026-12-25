//! Runner for spec 04 (R6, design 3.2): every case of `estimate_protocol()`, all four
//! strategies, N seeds, each run paired with the same scenario and seed under study 01's rule
//! (`Scenario::with_exact_estimate`). Writes `results.csv`, `summary.md`, `viz-data.json` and
//! `trace.json`.

use super::{TRACE_SEED, default_params, environment, json_array, json_num, json_str, mean_series, ms, trace_fields};
use budget_sim::{
    PartitionCase, Policy, RunResult, Scenario, Strategy, estimate_protocol, mean_ci95, paired_estimate_metrics, reference, simulate,
    simulate_traced,
};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

struct Run {
    run: RunResult,
    base: RunResult,
    row: Vec<(&'static str, f64)>,
}

/// Metrics in the summary's per-group tables; the CSV has all of them.
const KEY_METRICS: [&str; 12] = [
    "utilization",
    "utilization_change",
    "spend_share",
    "overshoot_usd",
    "overshoot_share",
    "overshot",
    "shortfall_peak_usd",
    "under_held_share",
    "overdrawn_ledgers",
    "overdrawn_usd",
    "slack_ratio",
    "false_denial_rate_requests",
];

/// Cases of the replay in trace.json (design 3.2).
const TRACED: [&str; 4] = ["worst case", "q95", "none", "cap 128k / worst case"];

fn is_traced(c: &PartitionCase) -> bool {
    (c.group == "policy" || c.group == "output cap") && TRACED.contains(&c.label.as_str())
}

fn run_case(sc: &Scenario, seeds: u64) -> Vec<Vec<Run>> {
    let paired = sc.with_exact_estimate();
    let mut per_strategy: Vec<Vec<Run>> = Strategy::COMPARED.iter().map(|_| Vec::new()).collect();
    for seed in 1..=seeds {
        let r = reference(sc, seed);
        for (i, s) in Strategy::COMPARED.iter().enumerate() {
            let (run, base) = (simulate(sc, *s, seed, &r), simulate(&paired, *s, seed, &r));
            let mut row = run.metrics();
            row.extend(run.estimate_metrics());
            row.extend(paired_estimate_metrics(&run, &base));
            per_strategy[i].push(Run { run, base, row });
        }
    }
    per_strategy
}

fn run_all(cases: &[PartitionCase], seeds: u64) -> Vec<Vec<Vec<Run>>> {
    std::thread::scope(|scope| {
        let handles: Vec<_> = cases.iter().map(|c| scope.spawn(move || run_case(&c.sc, seeds))).collect();
        handles.into_iter().map(|h| h.join().expect("a simulation run failed; see the panic above")).collect()
    })
}

#[cfg(test)]
/// `results.csv` of the full protocol; for spec 05's guard that spec 04's results never change.
pub fn results_csv(seeds: u64) -> String {
    let cases = estimate_protocol();
    csv(&cases, &run_all(&cases, seeds))
}

pub fn main(out: &Path, seeds: u64) -> ExitCode {
    let started = Instant::now();
    let cases = estimate_protocol();
    let results = run_all(&cases, seeds);
    let elapsed = started.elapsed().as_secs_f64();
    if let Err(e) = fs::create_dir_all(out) {
        eprintln!("cannot create {}: {e}", out.display());
        return ExitCode::FAILURE;
    }
    let written = fs::write(out.join("results.csv"), csv(&cases, &results))
        .and_then(|_| fs::write(out.join("summary.md"), summary(&cases, &results, seeds, elapsed)))
        .and_then(|_| fs::write(out.join("viz-data.json"), viz(&cases, &results, seeds)))
        .and_then(|_| fs::write(out.join("trace.json"), trace_json(&cases)));
    if let Err(e) = written {
        eprintln!("cannot write results: {e}");
        return ExitCode::FAILURE;
    }
    eprintln!("{} cases, wrote results.csv, summary.md, viz-data.json and trace.json to {} in {elapsed:.1} s", cases.len(), out.display());
    ExitCode::SUCCESS
}

fn metric_names(results: &[Vec<Vec<Run>>]) -> Vec<&'static str> {
    results[0][0][0].row.iter().map(|(name, _)| *name).collect()
}

fn value(r: &Run, metric: &str) -> f64 {
    r.row.iter().find(|(n, _)| *n == metric).map_or(f64::NAN, |(_, v)| *v)
}

fn policy_name(p: Policy) -> String {
    match p {
        Policy::WorstCase => "worst case".into(),
        Policy::Quantile(q) => format!("quantile {}", q as f64 / 1_000.0),
        Policy::Adaptive(q) => format!("adaptive {}", q as f64 / 1_000.0),
        Policy::None => "none".into(),
    }
}

/// Policy, input bound %, ledger price %, provider price rise ("at_s:pct"), output cap, input
/// range, workers per sub-agent.
fn case_columns(sc: &Scenario) -> [String; 7] {
    [
        policy_name(sc.policy),
        sc.input_bound_pct.to_string(),
        sc.ledger_price_pct.to_string(),
        sc.price_rise.map_or(String::new(), |(at, pct)| format!("{}:{pct}", at / 1_000_000)),
        sc.cap().to_string(),
        format!("{}-{}", sc.input_tokens.0, sc.input_tokens.1),
        sc.workers_per_sub.to_string(),
    ]
}

fn csv(cases: &[PartitionCase], results: &[Vec<Vec<Run>>]) -> String {
    let mut out = String::from("group,case,scenario,policy,input_bound_pct,ledger_price_pct,price_rise,output_cap,input_tokens,workers_per_sub,strategy,seed");
    for name in metric_names(results) {
        let _ = write!(out, ",{name}");
    }
    out.push('\n');
    for (c, per_strategy) in cases.iter().zip(results) {
        let cols = case_columns(&c.sc).join(",");
        for r in per_strategy.iter().flatten() {
            let _ = write!(out, "{},{},{},{cols},{:?},{}", c.group, c.label, c.sc.name, r.run.strategy, r.run.seed);
            for (_, v) in &r.row {
                let _ = write!(out, ",{v}");
            }
            out.push('\n');
        }
    }
    out
}

fn cell(runs: &[Run], metric: &str) -> String {
    let values: Vec<f64> = runs.iter().map(|r| value(r, metric)).filter(|v| v.is_finite()).collect();
    if values.is_empty() {
        return "–".into();
    }
    let (mean, half) = mean_ci95(&values);
    let n = if values.len() < runs.len() { format!(" (n = {})", values.len()) } else { String::new() };
    format!("{mean:.4} ± {half:.4}{n}")
}

fn max_of(runs: &[Run], metric: &str) -> f64 {
    runs.iter().map(|r| value(r, metric)).filter(|v| v.is_finite()).fold(0.0, f64::max)
}

fn summary(cases: &[PartitionCase], results: &[Vec<Vec<Run>>], seeds: u64, elapsed: f64) -> String {
    let p = Scenario::skewed();
    let mut md = String::new();
    let mut line = |s: String| {
        md.push_str(&s);
        md.push('\n');
    };
    line("# Spec 04: reservation estimation error, simulation summary".into());
    line(String::new());
    line(format!(
        "Generated by `cargo run --release -p budget-sim -- --study 04 --seeds {seeds}`. Each cell is the mean ± the half-width of a two-sided 95% Student's t interval over {seeds} seeds ({} degrees of freedom). Every run is paired with the same scenario and seed under study 01's rule, the exact worst case (R1.3); `*_change` compares the two.",
        seeds.saturating_sub(1)
    ));
    line(String::new());
    line("**Reading the tables.** `utilization` is spend capped at B, as in study 01; `spend_share` is spend / B uncapped, so a value above 1 is an overshoot. `overshot` is 1 for a run that overshoots, so its mean is the share of runs. `shortfall_peak_usd` is the peak over time of Σ max(0, actual − hold) over the calls in flight; `under_held_share` the share of admitted calls whose bill exceeded their hold. `overdrawn_*` count ledgers ending below zero. `slack_ratio` is Σ (hold − actual) / Σ actual over admitted calls. Study 01's assumptions hold unchanged.".into());
    line(String::new());
    line("## Parameters (defaults)".into());
    line(String::new());
    line("| Parameter | Value |".into());
    line("|---|---|".into());
    let mut params = default_params(&p, seeds);
    params.extend([
        ("Policy", "worst case (study 01) unless the case says otherwise".to_string()),
        ("Quantile", format!("q-quantile of the uniform output range {}–{} tokens", p.min_output_tokens, p.max_tokens)),
        ("Adaptive", format!("q-quantile of a {}-bin histogram of settled outputs; the cap for the first {} calls", 64, budget_sim::ADAPTIVE_WARMUP)),
        ("None", "hold 0; a ledger admits while its available balance is above zero".to_string()),
        ("Paired run", "the same scenario with the worst-case policy and exact estimates".to_string()),
    ]);
    for (k, v) in params {
        line(format!("| {k} | {v} |"));
    }
    line(String::new());
    line("## Environment".into());
    line(String::new());
    line("| Item | Value |".into());
    line("|---|---|".into());
    for (k, v) in environment(elapsed, cases.len()) {
        line(format!("| {k} | {v} |"));
    }
    line(String::new());
    line("## Overshoot, every case".into());
    line(String::new());
    line("Mean overshoot in $, the share of runs that overshoot, and the largest overshoot over the seeds.".into());
    line(String::new());
    let mut h = String::from("| Group | Case |");
    let mut sep = String::from("|---|---|");
    for s in Strategy::COMPARED {
        let _ = write!(h, " {s:?} mean / share / max |");
        sep.push_str("---|");
    }
    line(h);
    line(sep);
    for (c, per_strategy) in cases.iter().zip(results) {
        let cells: Vec<String> = per_strategy
            .iter()
            .map(|runs| {
                let mean = |m: &str| mean_ci95(&runs.iter().map(|r| value(r, m)).collect::<Vec<_>>()).0;
                format!("${:.3} / {:.0}% / ${:.3}", mean("overshoot_usd"), 100.0 * mean("overshot"), max_of(runs, "overshoot_usd"))
            })
            .collect();
        line(format!("| {} | {} | {} |", c.group, c.label, cells.join(" | ")));
    }
    line(String::new());
    line("## Key metrics per case".into());
    let mut groups: Vec<&str> = Vec::new();
    for c in cases {
        if !groups.contains(&c.group) {
            groups.push(c.group);
        }
    }
    for group in groups {
        line(String::new());
        line(format!("### {group}"));
        line(String::new());
        let mut h = String::from("| Case | Strategy |");
        let mut sep = String::from("|---|---|");
        for m in KEY_METRICS {
            let _ = write!(h, " {m} |");
            sep.push_str("---|");
        }
        line(h);
        line(sep);
        for (c, per_strategy) in cases.iter().zip(results).filter(|(c, _)| c.group == group) {
            for (s, runs) in Strategy::COMPARED.iter().zip(per_strategy) {
                let cells: Vec<String> = KEY_METRICS.iter().map(|m| cell(runs, m)).collect();
                line(format!("| {} | {s:?} | {} |", c.label, cells.join(" | ")));
            }
        }
    }
    line(String::new());
    line("## All metrics, policy cases (skewed)".into());
    let names = metric_names(results);
    for (c, per_strategy) in cases.iter().zip(results).filter(|(c, _)| c.group == "policy") {
        line(String::new());
        line(format!("### {}", c.label));
        line(String::new());
        let mut h = String::from("| Metric |");
        let mut sep = String::from("|---|");
        for s in Strategy::COMPARED {
            let _ = write!(h, " {s:?} |");
            sep.push_str("---|");
        }
        line(h);
        line(sep);
        for name in &names {
            let cells: Vec<String> = per_strategy.iter().map(|runs| cell(runs, name)).collect();
            line(format!("| {name} | {} |", cells.join(" | ")));
        }
    }
    md
}

/// Chart data: every case's settings and metric means with 95% half-widths, the overshoot of
/// every seed, and for the traced cases the spend and committed timelines (shares of B,
/// averaged over seeds) of the run and of its paired run.
fn viz(cases: &[PartitionCase], results: &[Vec<Vec<Run>>], seeds: u64) -> String {
    let names = metric_names(results);
    let strategies: Vec<String> = Strategy::COMPARED.iter().map(|s| format!("{s:?}")).collect();
    let quoted = |v: &[String]| v.iter().map(|s| json_str(s)).collect::<Vec<_>>().join(",");
    let mut out = format!(
        "{{\"seeds\":{seeds},\"timeline_step_s\":{},\"strategies\":[{}],\"metrics\":[{}],\"cases\":[",
        budget_sim::TIMELINE_STEP / 1_000_000,
        quoted(&strategies),
        quoted(&names.iter().map(|n| n.to_string()).collect::<Vec<_>>())
    );
    for (ci, (c, per_strategy)) in cases.iter().zip(results).enumerate() {
        let sc = &c.sc;
        let [policy, bound, price, rise, cap, input, m] = case_columns(sc);
        if ci > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"group\":{},\"label\":{},\"scenario\":{},\"settings\":{{\"policy\":{},\"input_bound_pct\":{bound},\"ledger_price_pct\":{price},\"price_rise\":{},\"output_cap\":{cap},\"input_tokens\":{},\"workers_per_sub\":{m}}},\"results\":{{",
            json_str(c.group),
            json_str(&c.label),
            json_str(sc.name),
            json_str(&policy),
            json_str(&rise),
            json_str(&input)
        );
        for (si, (s, runs)) in strategies.iter().zip(per_strategy).enumerate() {
            if si > 0 {
                out.push(',');
            }
            let mut cells: Vec<String> = names
                .iter()
                .map(|name| {
                    let values: Vec<f64> = runs.iter().map(|r| value(r, name)).filter(|v| v.is_finite()).collect();
                    let (mean, half) = mean_ci95(&values);
                    format!("{}:[{},{}]", json_str(name), json_num(mean), json_num(half))
                })
                .collect();
            let per_seed: Vec<f64> = runs.iter().map(|r| value(r, "overshoot_usd")).collect();
            cells.push(format!("\"overshoot_per_seed\":{}", json_array(per_seed)));
            let _ = write!(out, "{}:{{{}}}", json_str(s), cells.join(","));
        }
        out.push_str("}}");
    }
    out.push_str("],\"detailed\":{");
    for (di, (c, per_strategy)) in cases.iter().zip(results).filter(|(c, _)| is_traced(c)).enumerate() {
        if di > 0 {
            out.push(',');
        }
        let _ = write!(out, "{}:{{", json_str(&c.label));
        for (si, (s, runs)) in strategies.iter().zip(per_strategy).enumerate() {
            if si > 0 {
                out.push(',');
            }
            let series = |pick: fn(&Run) -> &RunResult| {
                let share = |m: i64, r: &RunResult| m as f64 / r.budget as f64;
                let picked: Vec<RunResult> = runs.iter().map(|r| pick(r).clone()).collect();
                let spent = mean_series(&picked, |r| r.timeline.iter().map(|(sp, _)| share(*sp, r)).collect());
                let committed = mean_series(&picked, |r| r.timeline.iter().map(|(_, cm)| share(*cm, r)).collect());
                format!("{{\"spent_share\":{},\"committed_share\":{}}}", json_array(spent), json_array(committed))
            };
            let _ = write!(out, "{}:{{\"run\":{},\"paired\":{}}}", json_str(s), series(|r| &r.run), series(|r| &r.base));
        }
        out.push('}');
    }
    out.push_str("}}\n");
    out
}

/// Event log of seed `TRACE_SEED`, all strategies, of the traced cases (R6.4): study 01's
/// records, where a call's `worst_case` field is what its ledger held. Times in ms.
fn trace_json(cases: &[PartitionCase]) -> String {
    let mut out = format!("{{\"seed\":{TRACE_SEED},\"cases\":{{");
    for (ci, c) in cases.iter().filter(|c| is_traced(c)).enumerate() {
        let sc = &c.sc;
        let r = reference(sc, TRACE_SEED);
        if ci > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{}:{{\"duration_ms\":{},\"sub_agents\":{},\"workers_per_sub\":{},\"max_worst_case\":{},\"budget\":{},\"policy\":{},\"strategies\":{{",
            json_str(&c.label),
            sc.duration_ms,
            sc.sub_agents,
            sc.workers_per_sub,
            sc.max_worst_case(),
            r.budget,
            json_str(&policy_name(sc.policy))
        );
        for (si, s) in Strategy::COMPARED.iter().enumerate() {
            let (res, t) = simulate_traced(sc, *s, TRACE_SEED, &r);
            if si > 0 {
                out.push(',');
            }
            let _ = write!(
                out,
                "{}:{{{},\"spent\":{},\"overshoot\":{},\"exhaustion_ms\":{}}}",
                json_str(&format!("{s:?}")),
                trace_fields(&t),
                res.spent,
                res.overshoot,
                ms(res.exhaustion)
            );
        }
        out.push_str("}}");
    }
    out.push_str("}}\n");
    out
}
