//! Spec 01 task D1 (spike): the AWS SDK for Rust against the emulator's HTTPS
//! endpoint with its per-run CA, through every operation Phase D relies on.
//! Prints one PASS/FAIL line per step; exits non-zero if any step fails.
//!
//! Run: cargo test -p emulator-validation --test spike_d1
//! Model: $BEDROCK_MODEL_ID, default us.amazon.nova-micro-v1:0 (an inference profile; the bare ID is rejected).

// The spike returns SDK errors as-is to inspect service error kinds; their size does not matter here.
#![allow(clippy::result_large_err)]

use aws_sdk_bedrockruntime::types::{
    ContentBlock, ConversationRole, ConverseStreamOutput, InferenceConfiguration, Message,
};
use aws_sdk_dynamodb::error::DisplayErrorContext;
use aws_sdk_dynamodb::types::{
    AttributeDefinition, AttributeValue, BillingMode, KeySchemaElement, KeyType,
    ScalarAttributeType, TableStatus, TransactWriteItem, Update,
};
use emulator_validation::{Emulator, sdk_config};
use std::process::ExitCode;
use std::sync::OnceLock;
use std::time::Duration;

/// This run's table and token prefix, set once in main.
static TABLE: OnceLock<String> = OnceLock::new();
static RUN_ID: OnceLock<String> = OnceLock::new();
const MAX_TOKENS: i32 = 64;

fn table() -> &'static str {
    TABLE.get().expect("set in main")
}

/// A client request token unique to this run, so replays on a persistent
/// emulator never hit a token from an earlier run.
fn token(name: &str) -> String {
    format!("spike-d1-{}-{name}", RUN_ID.get().expect("set in main"))
}

type Res<T> = Result<T, String>;

/// The error with its source chain, without the raw HTTP response the SDK appends.
fn err<E: std::error::Error>(e: E) -> String {
    let full = DisplayErrorContext(e).to_string();
    match full.find(" (") {
        Some(i) => full[..i].to_string(),
        None => full,
    }
}

fn n(v: i64) -> AttributeValue {
    AttributeValue::N(v.to_string())
}

fn s(v: &str) -> AttributeValue {
    AttributeValue::S(v.into())
}

fn main() -> ExitCode {
    let emu = match Emulator::connect() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("FAIL start emulator: {e}");
            return ExitCode::FAILURE;
        }
    };
    let _ = TABLE.set(emu.table());
    let _ = RUN_ID.set(emu.run_id.clone());
    match (&emu.ca, &emu.log) {
        (Some(ca), Some(log)) => {
            println!("started emulator on {} (CA {}, log {})", emu.endpoint, ca.display(), log.display());
            // SAFETY: no other thread exists yet; the Tokio runtime is built after this.
            unsafe { std::env::set_var("SSL_CERT_FILE", ca) };
        }
        _ => println!("using running emulator at {} (EMULATOR_ENDPOINT)", emu.endpoint),
    }
    println!("table {}", table());

    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio runtime");
    let failures = rt.block_on(run(&emu));
    drop(emu);
    if failures == 0 {
        println!("spike D1: all steps passed");
        ExitCode::SUCCESS
    } else {
        println!("spike D1: {failures} step(s) failed");
        ExitCode::FAILURE
    }
}

async fn run(emu: &Emulator) -> usize {
    let config = sdk_config(emu).await;
    let ddb = aws_sdk_dynamodb::Client::new(&config);
    let br = aws_sdk_bedrockruntime::Client::new(&config);
    let model = std::env::var("BEDROCK_MODEL_ID").unwrap_or_else(|_| "us.amazon.nova-micro-v1:0".into());

    let mut failures = 0;
    let mut step = |name: &str, r: Res<String>| match r {
        Ok(detail) => println!("PASS {name}: {detail}"),
        Err(e) => {
            failures += 1;
            println!("FAIL {name}: {e}");
        }
    };

    // Each step only runs if the table exists; later DynamoDB steps depend on earlier ones.
    let table = create_table(&ddb).await;
    let ok = table.is_ok();
    step("CreateTable (on-demand, key pk) and wait for ACTIVE", table);
    if ok {
        step("PutItem ledgers root (avail 100) and child (avail 0)", seed(&ddb).await);
        step("UpdateItem reserve 60 at root: admitted", reserve(&ddb, "root", 60).await.map(|_| "avail 40".to_string()).map_err(err));
        step("UpdateItem reserve 60 at root again: ConditionalCheckFailed", reserve_denied(&ddb).await);
        step("UpdateItem settle w = 60, a = 40", settle(&ddb).await);
        step("TransactWriteItems top-up 30, same token twice: applied once", top_up_twice(&ddb).await);
        step("TransactWriteItems top-up 1000: TransactionCanceled", top_up_too_big(&ddb).await);
        step("Scan: two ledgers, conservation", scan(&ddb).await);
    }
    step(&format!("Converse {model} maxTokens {MAX_TOKENS}: usage"), converse(&br, &model).await);
    step(&format!("ConverseStream {model} maxTokens {MAX_TOKENS}: usage"), converse_stream(&br, &model).await);
    failures
}

async fn create_table(ddb: &aws_sdk_dynamodb::Client) -> Res<String> {
    ddb.create_table()
        .table_name(table())
        .attribute_definitions(
            AttributeDefinition::builder()
                .attribute_name("pk")
                .attribute_type(ScalarAttributeType::S)
                .build()
                .map_err(err)?,
        )
        .key_schema(KeySchemaElement::builder().attribute_name("pk").key_type(KeyType::Hash).build().map_err(err)?)
        .billing_mode(BillingMode::PayPerRequest)
        .send()
        .await
        .map_err(err)?;
    for _ in 0..30 {
        let d = ddb.describe_table().table_name(table()).send().await.map_err(err)?;
        if d.table().and_then(|t| t.table_status()) == Some(&TableStatus::Active) {
            return Ok("ACTIVE".into());
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    Err("table not ACTIVE after 30 s".into())
}

async fn put_ledger(ddb: &aws_sdk_dynamodb::Client, pk: &str, avail: i64) -> Res<()> {
    ddb.put_item()
        .table_name(table())
        .item("pk", s(pk))
        .item("avail", n(avail))
        .item("reserved", n(0))
        .item("spent", n(0))
        .send()
        .await
        .map_err(err)?;
    Ok(())
}

async fn seed(ddb: &aws_sdk_dynamodb::Client) -> Res<String> {
    put_ledger(ddb, "root", 100).await?;
    put_ledger(ddb, "child", 0).await?;
    Ok("2 items".into())
}

/// (avail, reserved, spent) of one ledger, strongly consistent.
async fn ledger(ddb: &aws_sdk_dynamodb::Client, pk: &str) -> Res<(i64, i64, i64)> {
    let got = ddb.get_item().table_name(table()).key("pk", s(pk)).consistent_read(true).send().await.map_err(err)?;
    let item = got.item().ok_or(format!("ledger {pk} missing"))?;
    let num = |k: &str| -> Res<i64> {
        item.get(k)
            .and_then(|v| v.as_n().ok())
            .and_then(|v| v.parse().ok())
            .ok_or(format!("ledger {pk}: {k} missing or not a number"))
    };
    Ok((num("avail")?, num("reserved")?, num("spent")?))
}

async fn reserve(
    ddb: &aws_sdk_dynamodb::Client,
    pk: &str,
    w: i64,
) -> Result<(), aws_sdk_dynamodb::error::SdkError<aws_sdk_dynamodb::operation::update_item::UpdateItemError>> {
    ddb.update_item()
        .table_name(table())
        .key("pk", s(pk))
        .update_expression("SET avail = avail - :w, reserved = reserved + :w")
        .condition_expression("avail >= :w")
        .expression_attribute_values(":w", n(w))
        .send()
        .await
        .map(|_| ())
}

async fn reserve_denied(ddb: &aws_sdk_dynamodb::Client) -> Res<String> {
    match reserve(ddb, "root", 60).await {
        Ok(()) => Err("admitted although avail = 40 < 60".into()),
        Err(e) if e.as_service_error().is_some_and(|s| s.is_conditional_check_failed_exception()) => {
            let l = ledger(ddb, "root").await?;
            if l == (40, 60, 0) { Ok(format!("denied, ledger unchanged {l:?}")) } else { Err(format!("ledger changed to {l:?}")) }
        }
        Err(e) => Err(format!("unexpected error: {}", err(e))),
    }
}

async fn settle(ddb: &aws_sdk_dynamodb::Client) -> Res<String> {
    ddb.update_item()
        .table_name(table())
        .key("pk", s("root"))
        .update_expression("SET reserved = reserved - :w, spent = spent + :a, avail = avail + :r")
        .expression_attribute_values(":w", n(60))
        .expression_attribute_values(":a", n(40))
        .expression_attribute_values(":r", n(20))
        .send()
        .await
        .map_err(err)?;
    let l = ledger(ddb, "root").await?;
    if l == (60, 0, 40) { Ok(format!("root {l:?}")) } else { Err(format!("root is {l:?}, expected (60, 0, 40)")) }
}

async fn top_up(
    ddb: &aws_sdk_dynamodb::Client,
    g: i64,
    token: &str,
) -> Result<(), aws_sdk_dynamodb::error::SdkError<aws_sdk_dynamodb::operation::transact_write_items::TransactWriteItemsError>> {
    let update = |pk: &str, expr: &str, cond: Option<&str>| {
        let mut u = Update::builder()
            .table_name(table())
            .key("pk", s(pk))
            .update_expression(expr)
            .expression_attribute_values(":g", n(g));
        if let Some(c) = cond {
            u = u.condition_expression(c);
        }
        TransactWriteItem::builder().update(u.build().expect("table, key and expression are set")).build()
    };
    ddb.transact_write_items()
        .transact_items(update("root", "SET avail = avail - :g", Some("avail >= :g")))
        .transact_items(update("child", "SET avail = avail + :g", None))
        .client_request_token(token)
        .send()
        .await
        .map(|_| ())
}

async fn top_up_twice(ddb: &aws_sdk_dynamodb::Client) -> Res<String> {
    top_up(ddb, 30, &token("topup-1")).await.map_err(err)?;
    top_up(ddb, 30, &token("topup-1")).await.map_err(|e| format!("replay with the same token failed: {}", err(e)))?;
    let (root, child) = (ledger(ddb, "root").await?, ledger(ddb, "child").await?);
    if root.0 == 30 && child.0 == 30 {
        Ok(format!("root avail {}, child avail {}", root.0, child.0))
    } else {
        Err(format!("root avail {}, child avail {}; expected 30 and 30", root.0, child.0))
    }
}

async fn top_up_too_big(ddb: &aws_sdk_dynamodb::Client) -> Res<String> {
    match top_up(ddb, 1_000, &token("topup-2")).await {
        Ok(()) => Err("transaction applied although root avail < 1000".into()),
        Err(e) if e.as_service_error().is_some_and(|s| s.is_transaction_canceled_exception()) => {
            let child = ledger(ddb, "child").await?;
            if child.0 == 30 { Ok("cancelled, child unchanged".into()) } else { Err(format!("child changed to {child:?}")) }
        }
        Err(e) => Err(format!("unexpected error: {}", err(e))),
    }
}

async fn scan(ddb: &aws_sdk_dynamodb::Client) -> Res<String> {
    let items = ddb.scan().table_name(table()).consistent_read(true).send().await.map_err(err)?.items.unwrap_or_default();
    let total: i64 = items
        .iter()
        .flat_map(|i| ["avail", "reserved", "spent"].map(|k| i.get(k).and_then(|v| v.as_n().ok()).and_then(|v| v.parse::<i64>().ok())))
        .map(|v| v.unwrap_or(i64::MIN / 4))
        .sum();
    // Root started with 100, child with 0: Σ avail + Σ reserved + Σ spent must stay 100.
    if items.len() == 2 && total == 100 { Ok(format!("{} items, total {total}", items.len())) } else { Err(format!("{} items, total {total}", items.len())) }
}

fn prompt() -> Res<Message> {
    Message::builder()
        .role(ConversationRole::User)
        .content(ContentBlock::Text("Reply with one short sentence.".into()))
        .build()
        .map_err(err)
}

fn check_usage(input: i32, output: i32, stop: &str, extra: String) -> Res<String> {
    let detail = format!("inputTokens {input}, outputTokens {output}, stopReason {stop}{extra}");
    if input > 0 && (0..=MAX_TOKENS).contains(&output) { Ok(detail) } else { Err(format!("usage out of range: {detail}")) }
}

async fn converse(br: &aws_sdk_bedrockruntime::Client, model: &str) -> Res<String> {
    let resp = br
        .converse()
        .model_id(model)
        .messages(prompt()?)
        .inference_config(InferenceConfiguration::builder().max_tokens(MAX_TOKENS).build())
        .send()
        .await
        .map_err(err)?;
    let u = resp.usage().ok_or("no usage in the response")?;
    check_usage(u.input_tokens(), u.output_tokens(), resp.stop_reason().as_str(), String::new())
}

async fn converse_stream(br: &aws_sdk_bedrockruntime::Client, model: &str) -> Res<String> {
    let mut out = br
        .converse_stream()
        .model_id(model)
        .messages(prompt()?)
        .inference_config(InferenceConfiguration::builder().max_tokens(MAX_TOKENS).build())
        .send()
        .await
        .map_err(err)?;
    let (mut usage, mut stop, mut deltas) = (None, String::from("none"), 0);
    while let Some(event) = out.stream.recv().await.map_err(err)? {
        match event {
            ConverseStreamOutput::ContentBlockDelta(_) => deltas += 1,
            ConverseStreamOutput::MessageStop(m) => stop = m.stop_reason().as_str().to_string(),
            ConverseStreamOutput::Metadata(m) => usage = m.usage().cloned(),
            _ => {}
        }
    }
    let u = usage.ok_or("no metadata event with usage in the stream")?;
    check_usage(u.input_tokens(), u.output_tokens(), &stop, format!(", {deltas} text deltas"))
}
