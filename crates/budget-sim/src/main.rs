//! Runner for spec 01 (R6, R11.1): every strategy on the uniform and skewed
//! scenarios, the skewed root-latency sweep (R6.2) and the sensitivity sweeps
//! (R6.4), for N seeds each. Writes per-run rows to `results.csv` and
//! mean ± 95% CI tables to `summary.md`, chart data to `viz-data.json` and the
//! event log of one seed to `trace.json` (both for the presentation).
//!
//! With `--study 02` it runs spec 02's partition protocol instead (see `study02.rs`).
//!
//! Usage: cargo run --release -p budget-sim -- [--study 01|02|03] [--seeds N] [--out DIR]

mod study02;
mod study03;
mod study04;
mod study05;

use budget_sim::{Micros, RunResult, Scenario, Strategy, Trace, mean_ci95, reference, simulate, simulate_traced};
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, ExitCode};
use std::time::Instant;

/// Root one-way latencies of the sweep (R6.2), on the skewed scenario.
const LATENCIES_MS: [u64; 4] = [1, 20, 100, 300];

/// Metrics shown in the sensitivity tables; the CSV has all of them.
const SENSITIVITY_METRICS: [&str; 9] = [
    "budget_max_calls",
    "utilization",
    "early_false_denial_rate_requests",
    "false_starvation_s_max",
    "admission_messages_per_call",
    "jain_index",
    "fairness_shortfall_share",
    "overshoot_usd",
    "overshoot_max_calls",
];

struct Args {
    study: u8,
    seeds: u64,
    out: PathBuf,
}

/// One scenario of the experiment. `group` is "protocol" or the name of a sweep.
struct Case {
    group: &'static str,
    label: String,
    sc: Scenario,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args { study: 1, seeds: 30, out: PathBuf::new() };
    let mut out = None;
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--study" => {
                args.study = match it.next().as_deref() {
                    Some("1" | "01") => 1,
                    Some("2" | "02") => 2,
                    Some("3" | "03") => 3,
                    Some("4" | "04") => 4,
                    Some("5" | "05") => 5,
                    v => return Err(format!("--study: expected 01 to 05, got {v:?}")),
                }
            }
            "--seeds" => {
                let v = it.next().ok_or("--seeds needs a value")?;
                args.seeds = v.parse().map_err(|_| format!("--seeds: not a number: {v}"))?;
                if args.seeds == 0 {
                    return Err("--seeds must be at least 1".into());
                }
            }
            "--out" => out = Some(PathBuf::from(it.next().ok_or("--out needs a value")?)),
            "-h" | "--help" => {
                return Err("usage: budget-sim [--study 01|02|03|04|05 (default 01)] [--seeds N (default 30)] [--out DIR]".into());
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    let folder = match args.study {
        1 => "01-central-vs-local-baseline",
        2 => "02-network-partition",
        3 => "03-subagent-crash-reclaim",
        4 => "04-reservation-estimation-error",
        _ => "05-uncertain-outcome",
    };
    args.out = out.unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/simulations").join(folder));
    Ok(args)
}

/// Protocol scenarios (R6.1, R6.2) and sensitivity sweeps (R6.4). Labels have
/// no commas so they can go into the CSV unquoted.
fn cases() -> Vec<Case> {
    let skewed = Scenario::skewed;
    let case = |group, label: String, sc| Case { group, label, sc };
    let mut list = vec![case("protocol", "uniform L = 20 ms".into(), Scenario::uniform())];
    for l in LATENCIES_MS {
        list.push(case("protocol", format!("skewed L = {l} ms"), skewed().with_root_latency(l)));
    }
    for pct in [25, 50, 75] {
        for div in [8, 4, 2] {
            let mut sc = skewed();
            sc.root_reserve_pct = pct;
            sc.topup_divisor = div;
            list.push(case("hierarchical reserve and top-up", format!("reserve {pct}% / top-up B/({div}K)"), sc));
        }
    }
    for (ratio, frac) in [("1.25", (4, 5)), ("1.5", (2, 3)), ("2", (1, 2)), ("3", (1, 3))] {
        let mut sc = skewed();
        sc.budget_fraction = frac;
        list.push(case("budget tightness", format!("D/B = {ratio}"), sc));
    }
    for s in [0.0, 0.75, 1.5, 2.25] {
        let mut sc = skewed();
        sc.skew = s;
        list.push(case("demand skew", format!("s = {s}"), sc));
    }
    for k in [3, 10, 30] {
        let mut sc = skewed();
        sc.sub_agents = k;
        list.push(case("sub-agents", format!("K = {k}"), sc));
    }
    for m in [1, 5, 20] {
        let mut sc = skewed();
        sc.workers_per_sub = m;
        list.push(case("workers per sub-agent", format!("M = {m}"), sc));
    }
    for ms in [250, 1_000, 4_000] {
        let mut sc = skewed();
        sc.sync_ms = ms;
        list.push(case("optimistic sync interval", format!("sync = {ms} ms"), sc));
    }
    // Added after spec 01's protocol: a longer run with the same team and the same D/B gives a
    // budget of more calls, so results can be read at budgets well above the default (~190 max-cost calls).
    for (label, factor) in [("0.25", 1), ("1", 4), ("4", 16), ("16", 64)] {
        let mut sc = skewed();
        sc.duration_ms *= factor;
        list.push(case("budget scale", format!("run {label} h"), sc));
    }
    list
}

/// All strategies on all seeds of one scenario: `[strategy][seed]`.
fn run_case(sc: &Scenario, seeds: u64) -> Vec<Vec<RunResult>> {
    let mut per_strategy = vec![Vec::new(); Strategy::COMPARED.len()];
    for seed in 1..=seeds {
        let r = reference(sc, seed);
        for (i, s) in Strategy::COMPARED.iter().enumerate() {
            per_strategy[i].push(simulate(sc, *s, seed, &r));
        }
    }
    per_strategy
}

/// Every case, every strategy, every seed: `[case][strategy][seed]`.
/// One thread per case; results are joined in case order, so output is deterministic.
/// A safety assertion inside a run panics its thread and fails the whole run here.
fn run_all(cases: &[Case], seeds: u64) -> Vec<Vec<Vec<RunResult>>> {
    std::thread::scope(|scope| {
        let handles: Vec<_> = cases.iter().map(|c| scope.spawn(move || run_case(&c.sc, seeds))).collect();
        handles.into_iter().map(|h| h.join().expect("a simulation run failed; see the panic above")).collect()
    })
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    if args.study == 2 {
        return study02::main(&args.out, args.seeds);
    }
    if args.study == 3 {
        return study03::main(&args.out, args.seeds);
    }
    if args.study == 4 {
        return study04::main(&args.out, args.seeds);
    }
    if args.study == 5 {
        return study05::main(&args.out, args.seeds);
    }
    let started = Instant::now();
    let cases = cases();
    let results = run_all(&cases, args.seeds);
    let elapsed = started.elapsed().as_secs_f64();

    if let Err(e) = fs::create_dir_all(&args.out) {
        eprintln!("cannot create {}: {e}", args.out.display());
        return ExitCode::FAILURE;
    }
    let csv_path = args.out.join("results.csv");
    let md_path = args.out.join("summary.md");
    let viz_path = args.out.join("viz-data.json");
    let trace_path = args.out.join("trace.json");
    let written = fs::write(&csv_path, csv(&cases, &results))
        .and_then(|_| fs::write(&md_path, summary(&cases, &results, args.seeds, elapsed)))
        .and_then(|_| fs::write(&viz_path, viz(&cases, &results, args.seeds)))
        .and_then(|_| fs::write(&trace_path, trace_json(&cases)));
    if let Err(e) = written {
        eprintln!("cannot write results: {e}");
        return ExitCode::FAILURE;
    }
    eprintln!("{} cases, wrote results.csv, summary.md, viz-data.json and trace.json to {} in {elapsed:.1} s", cases.len(), args.out.display());
    ExitCode::SUCCESS
}

fn metric_names(results: &[Vec<Vec<RunResult>>]) -> Vec<&'static str> {
    results[0][0][0].metrics().into_iter().map(|(name, _)| name).collect()
}

fn csv(cases: &[Case], results: &[Vec<Vec<RunResult>>]) -> String {
    let mut out = String::from("group,case,scenario,root_one_way_ms,strategy,seed");
    for name in metric_names(results) {
        let _ = write!(out, ",{name}");
    }
    out.push('\n');
    for (c, per_strategy) in cases.iter().zip(results) {
        for runs in per_strategy {
            for r in runs {
                let _ = write!(
                    out,
                    "{},{},{},{},{:?},{}",
                    c.group, c.label, c.sc.name, c.sc.root_one_way_ms, r.strategy, r.seed
                );
                for (_, v) in r.metrics() {
                    let _ = write!(out, ",{v}");
                }
                out.push('\n');
            }
        }
    }
    out
}

/// mean ± half-width of one metric over the seeds of one group.
fn cell(runs: &[RunResult], metric: &str) -> String {
    let values: Vec<f64> = runs
        .iter()
        .map(|r| r.metrics().into_iter().find(|(n, _)| *n == metric).map_or(f64::NAN, |(_, v)| v))
        .collect();
    let (mean, half) = mean_ci95(&values);
    format!("{mean:.4} ± {half:.4}")
}

fn strategy_header(first: &str) -> String {
    let mut h = format!("| {first} |");
    let mut sep = String::from("\n|---|");
    for s in Strategy::COMPARED {
        let _ = write!(h, " {s:?} |");
        sep.push_str("---|");
    }
    h + &sep
}

fn summary(cases: &[Case], results: &[Vec<Vec<RunResult>>], seeds: u64, elapsed: f64) -> String {
    let p = Scenario::skewed();
    let mut md = String::new();
    let mut line = |s: String| {
        md.push_str(&s);
        md.push('\n');
    };
    line("# Spec 01: central vs local baseline, simulation summary".into());
    line(String::new());
    line(format!(
        "Generated by `cargo run --release -p budget-sim -- --seeds {seeds}`. Each cell is the mean ± the half-width of a two-sided 95% Student's t interval over {seeds} seeds ({} degrees of freedom).",
        seeds.saturating_sub(1)
    ));
    line(String::new());
    line("**Assumptions.** All sub-agents and workers exist from time 0 and cost nothing to start; spawn, planning and aggregation tokens are not modelled (spec 09). Results understate total cost but not the relative cost of enforcement. Prices are illustrative.".into());
    line(String::new());

    line("## Parameters (defaults)".into());
    line(String::new());
    line("| Parameter | Value |".into());
    line("|---|---|".into());
    let params = default_params(&p, seeds);
    for (k, v) in params {
        line(format!("| {k} | {v} |"));
    }
    line(String::new());

    line("## Environment".into());
    line(String::new());
    line("| Item | Value |".into());
    line("|---|---|".into());
    let env = environment(elapsed, cases.len());
    for (k, v) in env {
        line(format!("| {k} | {v} |"));
    }
    line(String::new());

    let protocol: Vec<(&Case, &Vec<Vec<RunResult>>)> =
        cases.iter().zip(results).filter(|(c, _)| c.group == "protocol").collect();

    line("## Latency sweep: governance overhead (skewed)".into());
    line(String::new());
    line(strategy_header("L (ms)"));
    for (c, per_strategy) in &protocol {
        if c.sc.name == "skewed" {
            let cells: Vec<String> = per_strategy.iter().map(|runs| cell(runs, "governance_overhead")).collect();
            line(format!("| {} | {} |", c.sc.root_one_way_ms, cells.join(" | ")));
        }
    }
    line(String::new());

    line("## All metrics, protocol scenarios".into());
    let names = metric_names(results);
    for (c, per_strategy) in &protocol {
        line(String::new());
        line(format!("### {}", c.label));
        line(String::new());
        line(strategy_header("Metric"));
        for name in &names {
            let cells: Vec<String> = per_strategy.iter().map(|runs| cell(runs, name)).collect();
            line(format!("| {name} | {} |", cells.join(" | ")));
        }
    }
    line(String::new());

    line("## Sensitivity sweeps (skewed, L = 20 ms, one parameter at a time)".into());
    line(String::new());
    line("Selected metrics; `results.csv` has all of them for every case.".into());
    let mut groups: Vec<&str> = Vec::new();
    for c in cases {
        if c.group != "protocol" && !groups.contains(&c.group) {
            groups.push(c.group);
        }
    }
    for group in groups {
        line(String::new());
        line(format!("### {group}"));
        line(String::new());
        let mut h = String::from("| Case | Strategy |");
        let mut sep = String::from("|---|---|");
        for m in SENSITIVITY_METRICS {
            let _ = write!(h, " {m} |");
            sep.push_str("---|");
        }
        line(h);
        line(sep);
        for (c, per_strategy) in cases.iter().zip(results).filter(|(c, _)| c.group == group) {
            for (s, runs) in Strategy::COMPARED.iter().zip(per_strategy) {
                let cells: Vec<String> = SENSITIVITY_METRICS.iter().map(|m| cell(runs, m)).collect();
                line(format!("| {} | {s:?} | {} |", c.label, cells.join(" | ")));
            }
        }
    }
    md
}

/// Spec 01's default parameters, as rows of the summary's parameter table.
fn default_params(p: &Scenario, seeds: u64) -> Vec<(&'static str, String)> {
    vec![
        ("Sub-agents K × workers M", format!("{} × {}", p.sub_agents, p.workers_per_sub)),
        ("Think time, rank r", format!("exponential, mean {} ms · r^s; s = 0 (uniform), 1.5 (skewed); rank 1 = highest demand", p.think_ms)),
        ("Input tokens", format!("uniform {}–{}", p.input_tokens.0, p.input_tokens.1)),
        ("Output tokens", format!("uniform {}–{} (max_tokens)", p.min_output_tokens, p.max_tokens)),
        ("Prices (illustrative)", format!("{} $/M input, {} $/M output", p.price_in, p.price_out)),
        ("Call duration", format!("{} ms + {} ms · output tokens", p.call_base_ms, p.call_per_output_token_ms)),
        ("Retry after denial", format!("{} ms, same request", p.retry_ms)),
        ("Worker ↔ own ledger", format!("{} ms round trip", p.local_rtt_ms)),
        ("Sub-agent ↔ root (L)", format!("{} ms one-way; sweep {:?} ms", p.root_one_way_ms, LATENCIES_MS)),
        ("Duration", format!("{} s of simulated time", p.duration_ms / 1_000)),
        ("Budget B", format!("floor(D · {}/{}), D = spend of an unconstrained reference run of the same seed", p.budget_fraction.0, p.budget_fraction.1)),
        ("Hierarchical", format!("root keeps {}%, top-up B/({}K) below 2 max worst cases, {} s back-off", p.root_reserve_pct, p.topup_divisor, p.backoff_ms / 1_000)),
        ("Optimistic", format!("sync every {} ms", p.sync_ms)),
        ("Seeds", format!("1–{seeds}")),
    ]
}

/// Software and hardware of this run, as rows of the summary's environment table.
fn environment(elapsed: f64, cases: usize) -> Vec<(&'static str, String)> {
    vec![
        ("budget-sim", env!("CARGO_PKG_VERSION").to_string()),
        ("Rust", command_output("rustc", &["--version"])),
        ("Git commit", command_output("git", &["rev-parse", "--short", "HEAD"])),
        ("CPU", cpu_model()),
        ("Logical CPUs", std::thread::available_parallelism().map_or("unknown".into(), |n| n.to_string())),
        ("Memory", memory()),
        ("OS", format!("{} {}, kernel {}", std::env::consts::OS, std::env::consts::ARCH, read_trimmed("/proc/sys/kernel/osrelease"))),
        ("Wall time", format!("{elapsed:.1} s for {cases} cases")),
    ]
}

fn command_output(cmd: &str, args: &[&str]) -> String {
    Command::new(cmd)
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "unknown".into())
}

fn read_trimmed(path: &str) -> String {
    fs::read_to_string(path).map_or("unknown".into(), |s| s.trim().to_string())
}

fn cpu_model() -> String {
    fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("model name"))
                .and_then(|l| l.split(':').nth(1))
                .map(|v| v.trim().to_string())
        })
        .unwrap_or_else(|| "unknown".into())
}

fn memory() -> String {
    fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|s| {
            let kb: f64 = s.lines().find(|l| l.starts_with("MemTotal:"))?.split_whitespace().nth(1)?.parse().ok()?;
            Some(format!("{:.1} GiB", kb / (1024.0 * 1024.0)))
        })
        .unwrap_or_else(|| "unknown".into())
}

/// Protocol cases whose budget timeline and spend per sub-agent go into viz-data.json.
const DETAILED: [&str; 2] = ["uniform L = 20 ms", "skewed L = 20 ms"];

fn json_num(v: f64) -> String {
    if v.is_finite() { format!("{v}") } else { "null".into() }
}

fn json_str(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn json_array(values: impl IntoIterator<Item = f64>) -> String {
    format!("[{}]", values.into_iter().map(json_num).collect::<Vec<_>>().join(","))
}

/// Mean over seeds of `f(run)[i]` for every index i.
fn mean_series(runs: &[RunResult], f: impl Fn(&RunResult) -> Vec<f64>) -> Vec<f64> {
    let series: Vec<Vec<f64>> = runs.iter().map(f).collect();
    let len = series.iter().map(Vec::len).min().unwrap_or(0);
    (0..len).map(|i| series.iter().map(|s| s[i]).sum::<f64>() / series.len() as f64).collect()
}

/// Data for the presentation's charts (R10.3, R10.4): every case's scenario parameters and
/// metric means with 95% half-widths, plus, for the detailed cases, the budget timeline and
/// spend per sub-agent as shares of B, averaged over seeds.
fn viz(cases: &[Case], results: &[Vec<Vec<RunResult>>], seeds: u64) -> String {
    let names = metric_names(results);
    let strategies: Vec<String> = Strategy::COMPARED.iter().map(|s| format!("{s:?}")).collect();
    let mut out = format!(
        "{{\"seeds\":{seeds},\"timeline_step_s\":{},\"strategies\":[{}],\"metrics\":[{}],\"cases\":[",
        budget_sim::TIMELINE_STEP / 1_000_000,
        strategies.iter().map(|s| json_str(s)).collect::<Vec<_>>().join(","),
        names.iter().map(|n| json_str(n)).collect::<Vec<_>>().join(",")
    );
    for (ci, (c, per_strategy)) in cases.iter().zip(results).enumerate() {
        let sc = &c.sc;
        if ci > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"group\":{},\"label\":{},\"scenario\":{},\"params\":{{\"root_one_way_ms\":{},\"skew\":{},\"sub_agents\":{},\"workers_per_sub\":{},\"d_over_b\":{},\"root_reserve_pct\":{},\"topup_divisor\":{},\"sync_ms\":{},\"duration_s\":{}}},\"results\":{{",
            json_str(c.group),
            json_str(&c.label),
            json_str(sc.name),
            sc.root_one_way_ms,
            json_num(sc.skew),
            sc.sub_agents,
            sc.workers_per_sub,
            json_num(sc.budget_fraction.1 as f64 / sc.budget_fraction.0 as f64),
            sc.root_reserve_pct,
            sc.topup_divisor,
            sc.sync_ms,
            sc.duration_ms / 1_000
        );
        for (si, (s, runs)) in strategies.iter().zip(per_strategy).enumerate() {
            if si > 0 {
                out.push(',');
            }
            let cells: Vec<String> = names
                .iter()
                .map(|name| {
                    let values: Vec<f64> = runs
                        .iter()
                        .map(|r| r.metrics().into_iter().find(|(n, _)| n == name).map_or(f64::NAN, |(_, v)| v))
                        .collect();
                    let (mean, half) = mean_ci95(&values);
                    format!("{}:[{},{}]", json_str(name), json_num(mean), json_num(half))
                })
                .collect();
            let _ = write!(out, "{}:{{{}}}", json_str(s), cells.join(","));
        }
        out.push_str("}}");
    }
    out.push_str("],\"detailed\":{");
    let mut first = true;
    for (c, per_strategy) in cases.iter().zip(results).filter(|(c, _)| DETAILED.contains(&c.label.as_str())) {
        if !first {
            out.push(',');
        }
        first = false;
        let share = |m: i64, r: &RunResult| m as f64 / r.budget as f64;
        let entitlement = mean_series(&per_strategy[0], |r| r.entitlement_per_sub.iter().map(|e| share(*e, r)).collect());
        let _ = write!(out, "{}:{{\"entitlement_share\":{},\"strategies\":{{", json_str(&c.label), json_array(entitlement));
        for (si, (s, runs)) in strategies.iter().zip(per_strategy).enumerate() {
            if si > 0 {
                out.push(',');
            }
            let spent = mean_series(runs, |r| r.timeline.iter().map(|(sp, _)| share(*sp, r)).collect());
            let committed = mean_series(runs, |r| r.timeline.iter().map(|(_, cm)| share(*cm, r)).collect());
            let per_sub = mean_series(runs, |r| r.spent_per_sub.iter().map(|x| share(*x, r)).collect());
            let _ = write!(
                out,
                "{}:{{\"spent_share\":{},\"committed_share\":{},\"spent_per_sub_share\":{}}}",
                json_str(s),
                json_array(spent),
                json_array(committed),
                json_array(per_sub)
            );
        }
        out.push_str("}}");
    }
    out.push_str("}}\n");
    out
}

/// Seed whose event log goes into trace.json.
const TRACE_SEED: u64 = 1;

/// Event log of seed `TRACE_SEED` for every strategy of the detailed cases, for the
/// presentation's run replay. Times in ms (rounded down), money in µ$. Rows:
/// calls `[worker, admitted, settled, w, a]`, waits `[worker, start, end, denials, false denials]`,
/// grants `[sub-agent, time, amount]`. Worker `i` belongs to sub-agent `i / workers_per_sub`.
fn trace_json(cases: &[Case]) -> String {
    let mut out = format!("{{\"seed\":{TRACE_SEED},\"cases\":{{");
    for (ci, c) in cases.iter().filter(|c| DETAILED.contains(&c.label.as_str())).enumerate() {
        let sc = &c.sc;
        let r = reference(sc, TRACE_SEED);
        if ci > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{}:{{\"duration_ms\":{},\"sub_agents\":{},\"workers_per_sub\":{},\"max_worst_case\":{},\"budget\":{},\"strategies\":{{",
            json_str(&c.label),
            sc.duration_ms,
            sc.sub_agents,
            sc.workers_per_sub,
            sc.max_worst_case(),
            r.budget
        );
        for (si, s) in Strategy::COMPARED.iter().enumerate() {
            let (_, t) = simulate_traced(sc, *s, TRACE_SEED, &r);
            if si > 0 {
                out.push(',');
            }
            let _ = write!(out, "{}:{{{}}}", json_str(&format!("{s:?}")), trace_fields(&t));
        }
        out.push_str("}}");
    }
    out.push_str("}}\n");
    out
}

/// The fields of one strategy's trace object in trace.json (see `trace_json`).
fn trace_fields(t: &Trace) -> String {
    let rows = |v: Vec<String>| v.join(",");
    let calls = t.calls.iter().map(|k| format!("[{},{},{},{},{}]", k.worker, ms(k.admitted), ms(k.settled), k.worst_case, k.actual));
    let waits = t.waits.iter().map(|w| format!("[{},{},{},{},{}]", w.worker, ms(w.start), ms(w.end), w.denials, w.false_denials));
    let grants = t.grants.iter().map(|(sub, at, amount)| format!("[{sub},{},{amount}]", ms(*at)));
    format!(
        "\"initial_avail\":[{}],\"calls\":[{}],\"waits\":[{}],\"grants\":[{}]",
        rows(t.initial_avail.iter().map(|a| a.to_string()).collect()),
        rows(calls.collect()),
        rows(waits.collect()),
        rows(grants.collect())
    )
}

/// µs to ms, rounded down, for trace.json.
fn ms(t: Micros) -> Micros {
    t / 1_000
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fingerprint of spec 01's results.csv (30 seeds), committed next to Cargo.toml.
    const FINGERPRINT: &str = "spec01.fingerprint";

    /// FNV-1a, 64 bit: enough to detect any change in a fixed text; not for security.
    fn fnv1a64(data: &[u8]) -> u64 {
        data.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3))
    }

    fn fingerprint(csv: &str) -> String {
        format!("rows {}\nfnv1a64 {:016x}\n", csv.lines().count() - 1, fnv1a64(csv.as_bytes()))
    }

    /// Spec 02 R1.2, R11.1: spec 01's output must not change. Runs spec 01's whole protocol
    /// (30 seeds) and compares its results.csv text with the committed fingerprint, and with
    /// the local results.csv when it is there (that file is not published).
    ///
    /// Slow in a debug build, so it is ignored by default. Run it in release:
    ///   cargo test --release -p budget-sim spec01_results_are_unchanged -- --ignored
    /// With UPDATE_SPEC01_FINGERPRINT=1 it writes the fingerprint instead, and only if the local
    /// results.csv exists and matches, so the fingerprint is anchored to spec 01's published run.
    #[test]
    #[ignore = "runs spec 01's full protocol; run in release with --ignored"]
    fn spec01_results_are_unchanged() {
        let cases = cases();
        let csv = csv(&cases, &run_all(&cases, 30));
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let local = dir.join("../../docs/simulations/01-central-vs-local-baseline/results.csv");
        let local = fs::read_to_string(&local).ok();
        if let Some(local) = &local {
            assert!(*local == csv, "results differ from the local spec 01 results.csv");
        }
        let path = dir.join(FINGERPRINT);
        if std::env::var_os("UPDATE_SPEC01_FINGERPRINT").is_some() {
            assert!(local.is_some(), "refusing to write the fingerprint without the local results.csv to check against");
            fs::write(&path, fingerprint(&csv)).expect("cannot write the fingerprint");
            return;
        }
        let expected = fs::read_to_string(&path).expect("no spec01.fingerprint; see this test's comment");
        assert_eq!(fingerprint(&csv), expected, "spec 01's results changed");
    }

    /// Spec 03 R1.2: spec 02's output must not change either. Same scheme as spec 01's guard,
    /// over `--study 02`'s results.csv (30 seeds):
    ///   cargo test --release -p budget-sim spec02_results_are_unchanged -- --ignored
    /// With UPDATE_SPEC02_FINGERPRINT=1 it writes spec02.fingerprint, only if the local
    /// results.csv exists and matches.
    #[test]
    #[ignore = "runs spec 02's full protocol; run in release with --ignored"]
    fn spec02_results_are_unchanged() {
        let csv = study02::results_csv(30);
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let local = fs::read_to_string(dir.join("../../docs/simulations/02-network-partition/results.csv")).ok();
        if let Some(local) = &local {
            assert!(*local == csv, "results differ from the local spec 02 results.csv");
        }
        let path = dir.join("spec02.fingerprint");
        if std::env::var_os("UPDATE_SPEC02_FINGERPRINT").is_some() {
            assert!(local.is_some(), "refusing to write the fingerprint without the local results.csv to check against");
            fs::write(&path, fingerprint(&csv)).expect("cannot write the fingerprint");
            return;
        }
        let expected = fs::read_to_string(&path).expect("no spec02.fingerprint; see this test's comment");
        assert_eq!(fingerprint(&csv), expected, "spec 02's results changed");
    }

    /// Spec 04 R1.2: spec 03's output must not change either. Same scheme, over `--study 03`'s
    /// results.csv (30 seeds); UPDATE_SPEC03_FINGERPRINT=1 writes spec03.fingerprint.
    #[test]
    #[ignore = "runs spec 03's full protocol; run in release with --ignored"]
    fn spec03_results_are_unchanged() {
        let csv = study03::results_csv(30);
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let local = fs::read_to_string(dir.join("../../docs/simulations/03-subagent-crash-reclaim/results.csv")).ok();
        if let Some(local) = &local {
            assert!(*local == csv, "results differ from the local spec 03 results.csv");
        }
        let path = dir.join("spec03.fingerprint");
        if std::env::var_os("UPDATE_SPEC03_FINGERPRINT").is_some() {
            assert!(local.is_some(), "refusing to write the fingerprint without the local results.csv to check against");
            fs::write(&path, fingerprint(&csv)).expect("cannot write the fingerprint");
            return;
        }
        let expected = fs::read_to_string(&path).expect("no spec03.fingerprint; see this test's comment");
        assert_eq!(fingerprint(&csv), expected, "spec 03's results changed");
    }

    /// Spec 05 R1.2: spec 04's output must not change either; UPDATE_SPEC04_FINGERPRINT=1 writes it.
    #[test]
    #[ignore = "runs spec 04's full protocol; run in release with --ignored"]
    fn spec04_results_are_unchanged() {
        let csv = study04::results_csv(30);
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let local = fs::read_to_string(dir.join("../../docs/simulations/04-reservation-estimation-error/results.csv")).ok();
        if let Some(local) = &local {
            assert!(*local == csv, "results differ from the local spec 04 results.csv");
        }
        let path = dir.join("spec04.fingerprint");
        if std::env::var_os("UPDATE_SPEC04_FINGERPRINT").is_some() {
            assert!(local.is_some(), "refusing to write the fingerprint without the local results.csv to check against");
            fs::write(&path, fingerprint(&csv)).expect("cannot write the fingerprint");
            return;
        }
        let expected = fs::read_to_string(&path).expect("no spec04.fingerprint; see this test's comment");
        assert_eq!(fingerprint(&csv), expected, "spec 04's results changed");
    }

    #[test]
    fn fingerprint_detects_a_one_byte_change() {
        let a = "h\n1,2\n";
        assert_eq!(fingerprint(a), fingerprint(a));
        assert_ne!(fingerprint(a), fingerprint("h\n1,3\n"));
        assert!(fingerprint(a).starts_with("rows 1\n"));
    }
}

