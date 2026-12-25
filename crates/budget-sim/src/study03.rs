//! Runner for spec 03 (R6, design 3.2): every case of `crash_protocol()`, all four strategies,
//! N seeds, each run paired with the same scenario and seed without the crash and without
//! reclaim (`Scenario::without_crashes`). Writes `results.csv`, `summary.md`, `viz-data.json`
//! and `trace.json`.

use super::{TRACE_SEED, default_params, environment, json_array, json_num, json_str, mean_series, ms, trace_fields};
use budget_sim::{
    MsgKind, PartitionCase, RunResult, Scenario, Strategy, crash_protocol, mean_ci95, paired_crash_metrics, reference,
    simulate, simulate_traced,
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
const KEY_METRICS: [&str; 13] = [
    "utilization",
    "utilization_change",
    "fairness_shortfall_change_usd",
    "stranded_peak_usd",
    "stranded_peak_share",
    "stranded_usd_s",
    "detect_s",
    "reclaim_s",
    "charged_worst_case_usd",
    "charged_excess_usd",
    "false_suspicions",
    "stale_admissions",
    "stale_denials",
];

/// Cases of the replay in trace.json (design 3.2: the base case and the false suspicion).
const TRACED: [&str; 4] = [
    "busiest crash",
    "quietest crash",
    "busiest cut off 120-420 s / epochs on",
    "busiest cut off 120-420 s / epochs off",
];

fn is_traced(c: &PartitionCase) -> bool {
    TRACED.contains(&c.label.as_str())
}

fn run_case(sc: &Scenario, seeds: u64) -> Vec<Vec<Run>> {
    let paired = sc.without_crashes();
    let mut per_strategy: Vec<Vec<Run>> = Strategy::COMPARED.iter().map(|_| Vec::new()).collect();
    for seed in 1..=seeds {
        let r = reference(&paired.without_partitions(), seed);
        for (i, s) in Strategy::COMPARED.iter().enumerate() {
            let (run, base) = (simulate(sc, *s, seed, &r), simulate(&paired, *s, seed, &r));
            let mut row = run.metrics();
            row.extend(run.crash_metrics());
            row.extend(paired_crash_metrics(&run, &base));
            per_strategy[i].push(Run { run, base, row });
        }
    }
    per_strategy
}

#[cfg(test)]
/// `results.csv` of the full protocol; for spec 04's guard that spec 03's results never change.
pub fn results_csv(seeds: u64) -> String {
    let cases = crash_protocol();
    let results: Vec<Vec<Vec<Run>>> = std::thread::scope(|scope| {
        let handles: Vec<_> = cases.iter().map(|c| scope.spawn(move || run_case(&c.sc, seeds))).collect();
        handles.into_iter().map(|h| h.join().expect("a simulation run failed")).collect()
    });
    csv(&cases, &results)
}

pub fn main(out: &Path, seeds: u64) -> ExitCode {
    let started = Instant::now();
    let cases = crash_protocol();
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

fn ranks(r: &[usize]) -> String {
    r.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(" ")
}

/// Crashed ranks, crash time (s), detection timeout (s, empty without reclaim), replacement
/// delay (s, empty without), epochs, cut-off ranks (empty without a partition).
fn case_columns(sc: &Scenario) -> [String; 6] {
    let crashed = sc.crashes.iter().flat_map(|c| c.ranks.iter().copied()).collect::<Vec<_>>();
    [
        ranks(&crashed),
        sc.crashes.first().map_or(String::new(), |c| (c.at / 1_000_000).to_string()),
        if sc.reclaim { (sc.detect_ms / 1_000).to_string() } else { String::new() },
        sc.replace_ms.map_or(String::new(), |m| (m / 1_000).to_string()),
        if sc.epochs { "on".into() } else { "off".into() },
        sc.partitions.first().map_or(String::new(), |p| ranks(&p.ranks)),
    ]
}

fn csv(cases: &[PartitionCase], results: &[Vec<Vec<Run>>]) -> String {
    let mut out = String::from("group,case,scenario,crashed_ranks,crash_s,detect_s_setting,replace_s,epochs,cut_ranks,strategy,seed");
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

fn summary(cases: &[PartitionCase], results: &[Vec<Vec<Run>>], seeds: u64, elapsed: f64) -> String {
    let p = Scenario::skewed();
    let mut md = String::new();
    let mut line = |s: String| {
        md.push_str(&s);
        md.push('\n');
    };
    line("# Spec 03: sub-agent crash and reclaim, simulation summary".into());
    line(String::new());
    line(format!(
        "Generated by `cargo run --release -p budget-sim -- --study 03 --seeds {seeds}`. Each cell is the mean ± the half-width of a two-sided 95% Student's t interval over {seeds} seeds ({} degrees of freedom). Every run is paired with the same scenario and seed without the crash and without reclaim (R1.3); `*_change` compares the two.",
        seeds.saturating_sub(1)
    ));
    line(String::new());
    line("**Reading the tables.** Stranded money is money no live agent can spend: a crashed sub-agent's ledger (available and reserved; Central: its open reservations at the root; Optimistic: its open reservations, which stay in the others' views) and revoked money on its way back, until the sub-agent is replaced. `stranded_usd_s` is its integral over the run. A time with no value is left out of its mean, and the cell shows over how many seeds it was defined; `–` means it was never defined. Spec 01's assumptions hold unchanged.".into());
    line(String::new());
    line("## Parameters (defaults)".into());
    line(String::new());
    line("| Parameter | Value |".into());
    line("|---|---|".into());
    let mut params = default_params(&p, seeds);
    params.extend([
        ("Base crash", "ranks 1–3 (busiest) or 8–10 (quietest) crash at 120 s; no replacement".to_string()),
        ("Detection", format!("heartbeat every {} s; suspicion after {} s without one", p.heartbeat_ms / 1_000, p.detect_ms / 1_000)),
        ("Revocation", "new epoch; available balance back to the root; open reservations charged at their worst case".to_string()),
        ("False suspicion", "spec 02's base partition (ranks 1–3 cut off 120–420 s) with detection and a replacement after 10 s".to_string()),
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

/// Chart data: every case's settings and metric means with 95% half-widths, plus for the traced
/// cases the budget timeline and the stranded-money timeline of the crash run and of its paired
/// run, as shares of B, averaged over seeds.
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
        let [crashed, crash_s, detect, replace, epochs, cut] = case_columns(sc);
        if ci > 0 {
            out.push(',');
        }
        let num = |v: &str| if v.is_empty() { "null".to_string() } else { v.to_string() };
        let list = |v: &str| format!("[{}]", v.replace(' ', ","));
        let _ = write!(
            out,
            "{{\"group\":{},\"label\":{},\"scenario\":{},\"settings\":{{\"crashed\":{},\"crash_s\":{},\"detect_s\":{},\"replace_s\":{},\"epochs\":{},\"cut\":{},\"root_reserve_pct\":{}}},\"results\":{{",
            json_str(c.group),
            json_str(&c.label),
            json_str(sc.name),
            list(&crashed),
            num(&crash_s),
            num(&detect),
            num(&replace),
            epochs == "on",
            list(&cut),
            sc.root_reserve_pct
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
                let stranded = mean_series(&picked, |r| r.stranded_timeline.iter().map(|x| share(*x, r)).collect());
                let per_sub = mean_series(&picked, |r| r.spent_per_sub.iter().map(|x| share(*x, r)).collect());
                format!(
                    "{{\"spent_share\":{},\"committed_share\":{},\"stranded_share\":{},\"spent_per_sub_share\":{}}}",
                    json_array(spent),
                    json_array(committed),
                    json_array(stranded),
                    json_array(per_sub)
                )
            };
            let _ = write!(out, "{}:{{\"crash\":{},\"paired\":{}}}", json_str(s), series(|r| &r.run), series(|r| &r.base));
        }
        out.push('}');
    }
    out.push_str("}}\n");
    out
}

/// Event log of seed `TRACE_SEED`, all strategies, of the traced cases (R6.4). Spec 02's records
/// plus crashes `[[ranks], at]`, reclaim events `[time, kind, sub-agent, µ$]` and stranded money
/// every 10 s (µ$). Times in ms.
fn trace_json(cases: &[PartitionCase]) -> String {
    let kinds: Vec<String> = MsgKind::ALL.iter().map(|k| json_str(&format!("{k:?}"))).collect();
    let mut out = format!("{{\"seed\":{TRACE_SEED},\"lost_kinds\":[{}],\"cases\":{{", kinds.join(","));
    for (ci, c) in cases.iter().filter(|c| is_traced(c)).enumerate() {
        let sc = &c.sc;
        let r = reference(&sc.without_crashes().without_partitions(), TRACE_SEED);
        let rank_list = |v: &[usize]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(",");
        let partitions: Vec<String> = sc
            .partitions
            .iter()
            .map(|p| format!("[[{}],{},{}]", rank_list(&p.ranks), ms(p.start), p.end.map_or("null".into(), |e| ms(e).to_string())))
            .collect();
        let crashes: Vec<String> = sc.crashes.iter().map(|k| format!("[[{}],{}]", rank_list(&k.ranks), ms(k.at))).collect();
        if ci > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{}:{{\"duration_ms\":{},\"sub_agents\":{},\"workers_per_sub\":{},\"max_worst_case\":{},\"budget\":{},\"partitions\":[{}],\"crashes\":[{}],\"detect_ms\":{},\"strategies\":{{",
            json_str(&c.label),
            sc.duration_ms,
            sc.sub_agents,
            sc.workers_per_sub,
            sc.max_worst_case(),
            r.budget,
            partitions.join(","),
            crashes.join(","),
            if sc.reclaim { sc.detect_ms.to_string() } else { "null".into() }
        );
        for (si, s) in Strategy::COMPARED.iter().enumerate() {
            let (res, t) = simulate_traced(sc, *s, TRACE_SEED, &r);
            if si > 0 {
                out.push(',');
            }
            let lost: Vec<String> = t.lost.iter().map(|(at, kind, sub)| format!("[{},{},{sub}]", ms(*at), *kind as usize)).collect();
            let reclaim: Vec<String> = t.reclaim.iter().map(|(at, kind, sub, amount)| format!("[{},{},{sub},{amount}]", ms(*at), json_str(kind))).collect();
            let stranded: Vec<String> = res.stranded_timeline.iter().map(|x| x.to_string()).collect();
            let _ = write!(
                out,
                "{}:{{{},\"lost\":[{}],\"reclaim\":[{}],\"stranded\":[{}]}}",
                json_str(&format!("{s:?}")),
                trace_fields(&t),
                lost.join(","),
                reclaim.join(","),
                stranded.join(",")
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

    /// Every output is well-formed on a 2-seed run of two cases.
    #[test]
    fn outputs_are_well_formed() {
        let cases: Vec<PartitionCase> = crash_protocol().into_iter().filter(|c| c.group == "base").take(2).collect();
        let results: Vec<Vec<Vec<Run>>> = cases.iter().map(|c| run_case(&c.sc, 2)).collect();
        let csv = csv(&cases, &results);
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines.len(), 1 + 2 * Strategy::COMPARED.len() * 2);
        let fields = lines[0].split(',').count();
        assert!(lines.iter().all(|l| l.split(',').count() == fields));
        assert!(lines[1].starts_with("base,busiest crash,skewed,1 2 3,120,30,,on,,Central,1,"));
        for json in [viz(&cases, &results, 2), trace_json(&cases)] {
            assert_eq!(json.matches(['{', '[']).count(), json.matches(['}', ']']).count());
            assert!(!json.contains("NaN") && !json.contains(",,") && !json.contains("[,"));
        }
        let md = summary(&cases, &results, 2, 0.0);
        assert!(md.contains("| busiest crash | Central |") && md.contains("### quietest crash (skewed)"));
    }
}
