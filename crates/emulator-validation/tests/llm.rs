//! Spec 01 task D4: Converse under a reservation, against the emulator.
//! Run: cargo test -p emulator-validation --test llm

use emulator_validation::ledger::{Balance, Ledgers};
use emulator_validation::llm::{Llm, Outcome};
use emulator_validation::{Checks, Emulator, sdk_config, setup};
use std::process::ExitCode;

type R = Result<String, String>;

fn main() -> ExitCode {
    let (emu, rt) = match setup() {
        Ok(x) => x,
        Err(e) => {
            println!("FAIL setup: {e}");
            return ExitCode::FAILURE;
        }
    };
    println!("emulator at {}, table {}", emu.endpoint, emu.table());
    let checks = rt.block_on(run(&emu));
    drop(emu);
    checks.exit_code("llm")
}

/// A completed call must satisfy the bound and leave the ledger at (start − a, 0, a).
async fn completed(l: &Ledgers, pk: &str, start: i64, max_tokens: u64, out: Outcome) -> R {
    let Outcome::Completed { w, a, input_tokens, output_tokens, input_bound, stop_reason } = out else {
        return Err(format!("{out:?}"));
    };
    let b = l.balance(pk).await?;
    let want = Balance { avail: start - a, reserved: 0, spent: a };
    let ok = a <= w && input_tokens <= input_bound && output_tokens <= max_tokens && b == want;
    let detail = format!(
        "w {w}, a {a}, input {input_tokens} ≤ bound {input_bound}, output {output_tokens} ≤ {max_tokens}, stop {stop_reason}, {b:?}"
    );
    if ok { Ok(detail) } else { Err(detail) }
}

async fn run(emu: &Emulator) -> Checks {
    let mut c = Checks::default();
    let config = sdk_config(emu).await;
    let l = match Ledgers::create(aws_sdk_dynamodb::Client::new(&config), &emu.table()).await {
        Ok(l) => l,
        Err(e) => {
            c.check("D4 create table", Err(e));
            return c;
        }
    };
    let model = std::env::var("BEDROCK_MODEL_ID").unwrap_or_else(|_| "us.amazon.nova-micro-v1:0".into());
    let llm = Llm::new(aws_sdk_bedrockruntime::Client::new(&config), model);
    let bad = Llm::new(aws_sdk_bedrockruntime::Client::new(&config), "no-such-model-v1:0");
    const START: i64 = 1_000_000;
    let mut admitted = 0;

    c.check("D4 open ledgers", async {
        l.open("a", START).await?;
        l.open("multibyte", START).await?;
        l.open("short", START).await?;
        l.open("poor", 100).await?;
        l.open("failing", START).await?;
        R::Ok("5 ledgers".into())
    }.await);

    c.check("D4 call with a system prompt: settled at a ≤ w", async {
        let out = llm.call(&l, "a", Some("You are terse."), "Reply with one short sentence.", 64).await?;
        completed(&l, "a", START, 64, out).await
    }.await);
    admitted += 1;

    c.check("D4 multibyte prompt: input tokens within the byte bound", async {
        let out = llm.call(&l, "multibyte", None, "Grüße, 日本語のテスト. Reply briefly.", 64).await?;
        completed(&l, "multibyte", START, 64, out).await
    }.await);
    admitted += 1;

    c.check("D4 max_tokens 5: output tokens ≤ 5", async {
        let out = llm.call(&l, "short", None, "Count from one to fifty in words.", 5).await?;
        completed(&l, "short", START, 5, out).await
    }.await);
    admitted += 1;

    c.check("D4 ledger below w: denied, no request sent, ledger unchanged", async {
        let before = llm.calls_sent();
        let out = llm.call(&l, "poor", None, "hi", 64).await?;
        let b = l.balance("poor").await?;
        let ok = matches!(out, Outcome::Denied { .. }) && llm.calls_sent() == before && b.avail == 100 && b.total() == 100;
        let d = format!("{out:?}, calls sent {} → {}, {b:?}", before, llm.calls_sent());
        if ok { R::Ok(d) } else { R::Err(d) }
    }.await);

    c.check("D4 failing call: settled at w", async {
        let out = bad.call(&l, "failing", None, "hi", 64).await?;
        let b = l.balance("failing").await?;
        match out {
            Outcome::Failed { w, ref error } if b == (Balance { avail: START - w, reserved: 0, spent: w }) => {
                R::Ok(format!("w {w}, {b:?}, error: {error}"))
            }
            other => R::Err(format!("{other:?}, {b:?}")),
        }
    }.await);

    c.check("D4 Converse calls sent = successful reservations", {
        let sent = llm.calls_sent() + bad.calls_sent();
        let reserved = admitted + 1; // + the failing call, which was reserved and sent
        if sent == reserved { Ok(format!("{sent}")) } else { Err(format!("sent {sent}, reserved {reserved}")) }
    });

    c.check("D4 conservation per ledger", async {
        let all = l.all().await?;
        let ok = all.iter().all(|(pk, b)| b.reserved == 0 && b.total() == if pk == "poor" { 100 } else { START });
        if ok { R::Ok(format!("{} ledgers", all.len())) } else { R::Err(format!("{all:?}")) }
    }.await);
    c
}
