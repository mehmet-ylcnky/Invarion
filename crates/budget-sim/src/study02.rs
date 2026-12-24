//! Runner for spec 02 (R6, design 3.3): every case of `partition_protocol()`, all four
//! strategies, N seeds, each run paired with the same scenario and seed without the partition
//! (R6.2). Writes `results.csv`, `summary.md`, `viz-data.json` and `trace.json`.

use super::{TRACE_SEED, default_params, environment, json_array, json_num, json_str, mean_series, ms, trace_fields};
use budget_sim::{
    DRAIN_CHECK_AFTER, MsgKind, PartitionCase, RunResult, Scenario, Strategy, mean_ci95, paired_metrics,
    partition_protocol, reference, simulate, simulate_traced,
};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

/// One partition run, its paired run without the partition, and the metrics of the pair.
struct Run {
    run: RunResult,
    base: RunResult,
    row: Vec<(&'static str, f64)>,
}

/// Metrics in the summary's per-group tables; the CSV has all of them.
const KEY_METRICS: [&str; 15] = [
    "liveness_admitted_cut",
    "liveness_spend_cut",
    "liveness_admitted_root",
    "window_spend_share_of_avail_cut",
    "unavailable_rate_attempts_cut",
    "unavailable_rate_requests_cut",
    "unavailable_rate_attempts_root",
    "peak_held_usd",
    "held_drain_s",
    "recovery_s",
    "overshoot_partition_usd",
    "overshoot_partition_max_calls",
    "utilization_change",
    "fairness_shortfall_change_usd",
    "lost_messages",
];

/// Cases of the replay in trace.json (design 3.3: base-busy and base-quiet).
const TRACED: [&str; 2] = ["busiest cut off", "quietest cut off"];

fn is_traced(c: &PartitionCase) -> bool {
    c.group == "base" && TRACED.contains(&c.label.as_str())
}

/// All strategies on all seeds of one case: `[strategy][seed]`.
fn run_case(sc: &Scenario, seeds: u64) -> Vec<Vec<Run>> {
    let paired = sc.without_partitions();
    let mut per_strategy: Vec<Vec<Run>> = Strategy::COMPARED.iter().map(|_| Vec::new()).collect();
    for seed in 1..=seeds {
        let r = reference(&paired, seed);
        for (i, s) in Strategy::COMPARED.iter().enumerate() {
            let (run, base) = (simulate(sc, *s, seed, &r), simulate(&paired, *s, seed, &r));
            let mut row = run.metrics();
            row.extend(run.partition_metrics());
            row.extend(paired_metrics(&run, &base));
            per_strategy[i].push(Run { run, base, row });
        }
    }
    per_strategy
}

/// The results.csv text of the whole protocol with `seeds` seeds (for the guard test in main.rs).
#[cfg(test)]
pub fn results_csv(seeds: u64) -> String {
    let cases = partition_protocol();
    let results: Vec<Vec<Vec<Run>>> = std::thread::scope(|scope| {
        let handles: Vec<_> = cases.iter().map(|c| scope.spawn(move || run_case(&c.sc, seeds))).collect();
        handles.into_iter().map(|h| h.join().expect("a simulation run failed")).collect()
    });
    csv(&cases, &results)
}

pub fn main(out: &Path, seeds: u64) -> ExitCode {
    let started = Instant::now();
    let cases = partition_protocol();
    // One thread per case, joined in case order, so output is deterministic. A safety assertion
    // inside a run panics its thread and fails the whole run here.
    let results: Vec<Vec<Vec<Run>>> = std::thread::scope(|scope| {
        let handles: Vec<_> = cases.iter().map(|c| scope.spawn(move || run_case(&c.sc, seeds))).collect();
        handles.into_iter().map(|h| h.join().expect("a simulation run failed; see the panic above")).collect()
    });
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

/// The window's cut-off ranks ("1 2 3"), start and end in s (end empty: to the end of the run).
fn window_columns(sc: &Scenario) -> (String, String, String) {
    let w = sc.window.as_ref().expect("every spec 02 case has a partition");
    let ranks = w.ranks.iter().map(|r| r.to_string()).collect::<Vec<_>>().join(" ");
    (ranks, (w.start / 1_000_000).to_string(), w.end.map_or(String::new(), |e| (e / 1_000_000).to_string()))
}

fn csv(cases: &[PartitionCase], results: &[Vec<Vec<Run>>]) -> String {
    let mut out = String::from("group,case,scenario,cut_ranks,start_s,end_s,strategy,seed");
    for name in metric_names(results) {
        let _ = write!(out, ",{name}");
    }
    out.push('\n');
    for (c, per_strategy) in cases.iter().zip(results) {
        let (ranks, start, end) = window_columns(&c.sc);
        for r in per_strategy.iter().flatten() {
            let _ = write!(out, "{},{},{},{ranks},{start},{end},{:?},{}", c.group, c.label, c.sc.name, r.run.strategy, r.run.seed);
            for (_, v) in &r.row {
                let _ = write!(out, ",{v}");
            }
            out.push('\n');
        }
    }
    out
}

/// mean ± half-width over the seeds where the metric is defined; "(n = k)" when some are not.
fn cell(runs: &[Run], metric: &str) -> String {
    let values: Vec<f64> = runs.iter().map(|r| value(r, metric)).filter(|v| v.is_finite()).collect();
    if values.is_empty() {
        return "–".into();
    }
    let (mean, half) = mean_ci95(&values);
    let n = if values.len() < runs.len() { format!(" (n = {})", values.len()) } else { String::new() };
    format!("{mean:.4} ± {half:.4}{n}")
}

/// R4.3: in how many runs Σ spent first exceeded B before, during and after the partition.
fn overshoot_phases(sc: &Scenario, runs: &[Run]) -> String {
    let mut n = [0; 3];
    for t in runs.iter().filter_map(|r| r.run.overshoot_at) {
        n[["before", "during", "after"].iter().position(|p| *p == sc.partition_phase(t)).unwrap_or(2)] += 1;
    }
    format!("{} / {} / {}", n[0], n[1], n[2])
}

fn summary(cases: &[PartitionCase], results: &[Vec<Vec<Run>>], seeds: u64, elapsed: f64) -> String {
    let p = Scenario::skewed();
    let mut md = String::new();
    let mut line = |s: String| {
        md.push_str(&s);
        md.push('\n');
    };
    line("# Spec 02: network partition, simulation summary".into());
    line(String::new());
    line(format!(
        "Generated by `cargo run --release -p budget-sim -- --study 02 --seeds {seeds}`. Each cell is the mean ± the half-width of a two-sided 95% Student's t interval over {seeds} seeds ({} degrees of freedom). Every run is paired with the same scenario and seed without the partition (R6.2); `liveness_*` and `*_change` compare the two.",
        seeds.saturating_sub(1)
    ));
    line(String::new());
    line("**Reading the tables.** `_cut` is the cut-off side, `_root` the other sub-agents. A time with no value (held money never cleared, no recovery) is left out of its mean, and the cell shows over how many seeds it was defined; `–` means it was never defined. `window_spend_share_of_avail_cut` is 0 when the side held no money at the start (Central). Spec 01's assumptions hold unchanged.".into());
    line(String::new());

    line("## Parameters (defaults)".into());
    line(String::new());
    line("| Parameter | Value |".into());
    line("|---|---|".into());
    let mut params = default_params(&p, seeds);
    params.extend([
        ("Base partition", "links of ranks 1–3 (busiest) or 8–10 (quietest) to the root cut from 120 s to 420 s".to_string()),
        ("Timeouts", format!("{} ms for admission and top-ups; outbox retry every {} ms; grant re-send every {} ms", p.timeout_ms, p.outbox_retry_ms, p.timeout_ms)),
        ("Drain check", format!("{} s after heal", DRAIN_CHECK_AFTER / 1_000_000)),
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

    line("## Key metrics per case".into());
    line(String::new());
    line("Overshoot phase counts the runs whose spend first exceeded B before / during / after the partition (R4.3).".into());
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
        line(h + " overshoot phase |");
        line(sep + "---|");
        for (c, per_strategy) in cases.iter().zip(results).filter(|(c, _)| c.group == group) {
            for (s, runs) in Strategy::COMPARED.iter().zip(per_strategy) {
                let cells: Vec<String> = KEY_METRICS.iter().map(|m| cell(runs, m)).collect();
                line(format!("| {} | {s:?} | {} | {} |", c.label, cells.join(" | "), overshoot_phases(&c.sc, runs)));
            }
        }
    }
    line(String::new());

    line("## All metrics, base cases".into());
    let names = metric_names(results);
    for (c, per_strategy) in cases.iter().zip(results).filter(|(c, _)| c.group == "base") {
        line(String::new());
        line(format!("### {} ({})", c.label, c.sc.name));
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

/// Chart data: every case's partition, parameters and metric means with 95% half-widths, plus
/// for the traced cases the budget timeline and spend per sub-agent of the partition run and
/// of its paired run, as shares of B, averaged over seeds.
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
        let (ranks, start, end) = window_columns(sc);
        if ci > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"group\":{},\"label\":{},\"scenario\":{},\"partition\":{{\"ranks\":[{}],\"start_s\":{start},\"end_s\":{}}},\"params\":{{\"root_reserve_pct\":{},\"topup_divisor\":{},\"sync_ms\":{},\"timeout_ms\":{},\"duration_s\":{}}},\"results\":{{",
            json_str(c.group),
            json_str(&c.label),
            json_str(sc.name),
            ranks.replace(' ', ","),
            if end.is_empty() { "null" } else { &end },
            sc.root_reserve_pct,
            sc.topup_divisor,
            sc.sync_ms,
            sc.timeout_ms,
            sc.duration_ms / 1_000
        );
        for (si, (s, runs)) in strategies.iter().zip(per_strategy).enumerate() {
            if si > 0 {
                out.push(',');
            }
            let cells: Vec<String> = names
                .iter()
                .map(|name| {
                    let values: Vec<f64> = runs.iter().map(|r| value(r, name)).filter(|v| v.is_finite()).collect();
                    let (mean, half) = mean_ci95(&values);
                    format!("{}:[{},{}]", json_str(name), json_num(mean), json_num(half))
                })
                .collect();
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
                let per_sub = mean_series(&picked, |r| r.spent_per_sub.iter().map(|x| share(*x, r)).collect());
                format!(
                    "{{\"spent_share\":{},\"committed_share\":{},\"spent_per_sub_share\":{}}}",
                    json_array(spent),
                    json_array(committed),
                    json_array(per_sub)
                )
            };
            let _ = write!(out, "{}:{{\"partition\":{},\"paired\":{}}}", json_str(s), series(|r| &r.run), series(|r| &r.base));
        }
        out.push('}');
    }
    out.push_str("}}\n");
    out
}

/// Event log of seed `TRACE_SEED`, all strategies, of the traced cases (R6.5). Spec 01's
/// records plus partitions `[[ranks], start, end or null]`, lost messages `[time, kind, sub-agent]`
/// (kind indexes `lost_kinds`) and outbox entries `[sub-agent, release 0/1, queued, applied, held µ$]`.
/// Times in ms, money in µ$.
fn trace_json(cases: &[PartitionCase]) -> String {
    let kinds: Vec<String> = MsgKind::ALL.iter().map(|k| json_str(&format!("{k:?}"))).collect();
    let mut out = format!("{{\"seed\":{TRACE_SEED},\"lost_kinds\":[{}],\"cases\":{{", kinds.join(","));
    for (ci, c) in cases.iter().filter(|c| is_traced(c)).enumerate() {
        let sc = &c.sc;
        let r = reference(&sc.without_partitions(), TRACE_SEED);
        let partitions: Vec<String> = sc
            .partitions
            .iter()
            .map(|p| {
                let ranks = p.ranks.iter().map(|r| r.to_string()).collect::<Vec<_>>().join(",");
                format!("[[{ranks}],{},{}]", ms(p.start), p.end.map_or("null".into(), |e| ms(e).to_string()))
            })
            .collect();
        if ci > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{}:{{\"duration_ms\":{},\"sub_agents\":{},\"workers_per_sub\":{},\"max_worst_case\":{},\"budget\":{},\"partitions\":[{}],\"strategies\":{{",
            json_str(&c.label),
            sc.duration_ms,
            sc.sub_agents,
            sc.workers_per_sub,
            sc.max_worst_case(),
            r.budget,
            partitions.join(",")
        );
        for (si, s) in Strategy::COMPARED.iter().enumerate() {
            let (_, t) = simulate_traced(sc, *s, TRACE_SEED, &r);
            if si > 0 {
                out.push(',');
            }
            let lost: Vec<String> = t.lost.iter().map(|(at, kind, sub)| format!("[{},{},{sub}]", ms(*at), *kind as usize)).collect();
            let outbox: Vec<String> =
                t.outbox.iter().map(|e| format!("[{},{},{},{},{}]", e.sub, u8::from(e.release), ms(e.queued), ms(e.applied), e.held)).collect();
            let _ = write!(
                out,
                "{}:{{{},\"lost\":[{}],\"outbox\":[{}]}}",
                json_str(&format!("{s:?}")),
                trace_fields(&t),
                lost.join(","),
                outbox.join(",")
            );
        }
        out.push_str("}}");
    }
    out.push_str("}}\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every output is well-formed on a 2-seed run of two cases, and the CSV has one row per
    /// case, strategy and seed with as many fields as the header.
    #[test]
    fn outputs_are_well_formed() {
        let cases: Vec<PartitionCase> = partition_protocol().into_iter().filter(|c| c.group == "base").take(2).collect();
        let results: Vec<Vec<Vec<Run>>> = cases.iter().map(|c| run_case(&c.sc, 2)).collect();
        let csv = csv(&cases, &results);
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines.len(), 1 + 2 * Strategy::COMPARED.len() * 2);
        let fields = lines[0].split(',').count();
        assert!(lines.iter().all(|l| l.split(',').count() == fields));
        assert!(lines[1].starts_with("base,busiest cut off,skewed,1 2 3,120,420,Central,1,"));
        for json in [viz(&cases, &results, 2), trace_json(&cases)] {
            let opens = json.matches(['{', '[']).count();
            assert_eq!(opens, json.matches(['}', ']']).count());
            assert!(!json.contains("NaN") && !json.contains(",,") && !json.contains("[,"));
        }
        let md = summary(&cases, &results, 2, 0.0);
        assert!(md.contains("| busiest cut off | Central |") && md.contains("### quietest cut off (skewed)"));
    }
}
