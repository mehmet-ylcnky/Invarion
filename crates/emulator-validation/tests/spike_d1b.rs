//! Spec 01 task D1b (spike): Strands (`strands` = 0.1.0) against the emulator and the
//! design 3.4.1 open questions. Prints PASS/FAIL for checks and INFO for observations.
//!
//! Run: cargo test -p emulator-validation --test spike_d1b
//!
//! Q1  Bedrock provider with a custom endpoint and CA (the emulator).
//! Q2  Token usage in AfterModelCallEvent; how a failure before sending differs from one after;
//!     what BeforeModelCallEvent exposes of the request.
//! Q3  Whether an error from a BeforeModelCallEvent hook stops the model call (and set_cancel).
//! Q4  What an orchestrator sees when a sub-agent (agent as tool) is denied.
//!
//! Q3 and Q4 use strands' MockModel, which counts the requests it receives, so "no model call
//! was sent" is observed, not inferred.

use emulator_validation::{Emulator, sdk_config};
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use strands::agent::AgentAsToolOptions;
use strands::hooks::{AfterModelCallEvent, BeforeModelCallEvent};
use strands::models::bedrock::BedrockModel;
use strands::testing::{MockModel, MockTurn};
use strands::types::{ContentBlock, JsonObject, JsonValue, ToolResultStatus, ToolUseBlock};
use strands::Agent;

const DENIED: &str = "budget denied: reservation failed";

struct Report {
    failures: usize,
}

impl Report {
    fn check(&mut self, name: &str, ok: bool, detail: String) {
        if ok {
            println!("PASS {name}: {detail}");
        } else {
            self.failures += 1;
            println!("FAIL {name}: {detail}");
        }
    }

    fn info(&self, name: &str, detail: String) {
        println!("INFO {name}: {detail}");
    }
}

/// What the AfterModelCallEvent hook saw: (usage as (input, output), error name).
type AfterLog = Arc<Mutex<Vec<(Option<(u64, u64)>, Option<String>)>>>;

fn record_after(agent: &Agent) -> AfterLog {
    let log: AfterLog = Arc::default();
    let sink = log.clone();
    agent.add_hook(move |event: &mut AfterModelCallEvent<'_>| {
        let usage = event
            .stop_data()
            .and_then(|s| s.message.metadata.as_ref())
            .and_then(|m| m.usage)
            .map(|u| (u.input_tokens, u.output_tokens));
        let error = event.error().map(|e| e.name().to_string());
        sink.lock().expect("log").push((usage, error));
    });
    log
}

fn main() -> ExitCode {
    let emu = match Emulator::connect() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("FAIL start emulator: {e}");
            return ExitCode::FAILURE;
        }
    };
    if let Some(ca) = &emu.ca {
        // SAFETY: no other thread exists yet; the Tokio runtime is built after this.
        unsafe { std::env::set_var("SSL_CERT_FILE", ca) };
    }
    println!("emulator at {}", emu.endpoint);
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio runtime");
    let mut report = Report { failures: 0 };
    rt.block_on(async {
        bedrock_questions(&emu, &mut report).await;
        hook_blocks_the_call(&mut report).await;
        cancel_instead_of_error(&mut report).await;
        orchestrator_sees_denied_sub_agent(&mut report).await;
    });
    drop(emu);
    if report.failures == 0 {
        println!("spike D1b: all checks passed");
        ExitCode::SUCCESS
    } else {
        println!("spike D1b: {} check(s) failed", report.failures);
        ExitCode::FAILURE
    }
}

fn bedrock_agent(config: &aws_config::SdkConfig, model_id: &str, max_tokens: u64) -> strands::Result<Agent> {
    let model = BedrockModel::builder()
        .model_id(model_id.to_string())
        .max_tokens(max_tokens)
        .sdk_config(config.clone())
        .build();
    Agent::builder().model(model).printer(false).build()
}

async fn invoke(agent: &mut Agent, prompt: &str) -> Result<String, strands::Error> {
    match tokio::time::timeout(Duration::from_secs(90), agent.invoke(prompt)).await {
        Ok(r) => r.map(|r| format!("stop {}, text {:?}", r.stop_reason(), r.to_string())),
        Err(_) => Err(strands::Error::other("timed out after 90 s")),
    }
}

/// Q1 and Q2 against the emulator's Bedrock Runtime.
async fn bedrock_questions(emu: &Emulator, report: &mut Report) {
    let config = sdk_config(emu).await;
    let model_id = std::env::var("BEDROCK_MODEL_ID").unwrap_or_else(|_| "us.amazon.nova-micro-v1:0".into());

    // Q1, Q2: a normal call; usage must reach AfterModelCallEvent.
    let mut agent = match bedrock_agent(&config, &model_id, 64) {
        Ok(a) => a,
        Err(e) => return report.check("Q1 build Bedrock agent", false, e.to_string()),
    };
    let seen_request: Arc<Mutex<Option<String>>> = Arc::default();
    let sink = seen_request.clone();
    agent.add_hook(move |event: &mut BeforeModelCallEvent<'_>| {
        let a = event.agent();
        *sink.lock().expect("log") = Some(format!(
            "{} messages, system prompt {}, {} tool specs, max_tokens {:?}, projected input tokens {:?}",
            a.messages().len(),
            if a.system_prompt().is_some() { "set" } else { "none" },
            a.tool_registry().tool_specs().len(),
            event.model().get_config().max_tokens,
            event.projected_input_tokens(),
        ));
    });
    let after = record_after(&agent);
    let result = invoke(&mut agent, "Reply with one short sentence.").await;
    report.check("Q1 Bedrock provider through the emulator", result.is_ok(), format!("{result:?}"));
    let log = after.lock().expect("log").clone();
    let usage = log.first().and_then(|(u, _)| *u);
    report.check(
        "Q2 usage in AfterModelCallEvent (stop_data().message.metadata.usage)",
        matches!(usage, Some((i, o)) if i > 0 && o <= 64),
        format!("{log:?}"),
    );
    report.info("Q2 BeforeModelCallEvent request view", format!("{:?}", seen_request.lock().expect("log")));

    // Q2: output cut at max_tokens. strands turns it into a MaxTokensError; is usage still there?
    if let Ok(mut agent) = bedrock_agent(&config, &model_id, 5) {
        let after = record_after(&agent);
        let result = invoke(&mut agent, "Count from one to fifty in words.").await;
        let partial_usage = match &result {
            Err(strands::Error::MaxTokens(e)) => {
                e.partial_message.metadata.as_ref().and_then(|m| m.usage).map(|u| (u.input_tokens, u.output_tokens))
            }
            _ => None,
        };
        report.info(
            "Q2 max_tokens = 5",
            format!(
                "invoke {}; AfterModelCallEvent {:?}; usage on the error's partial message {partial_usage:?}",
                result.as_ref().map_or_else(|e| format!("Err({})", e.name()), |r| r.clone()),
                after.lock().expect("log"),
            ),
        );
    }

    // Q2: a failure after the request reached the provider (unknown model id).
    if let Ok(mut agent) = bedrock_agent(&config, "no-such-model-v1:0", 64) {
        let after = record_after(&agent);
        let result = invoke(&mut agent, "hi").await;
        report.info(
            "Q2 failure after sending (unknown model)",
            format!("invoke {:?}; AfterModelCallEvent {:?}", result.err().map(|e| e.name()), after.lock().expect("log")),
        );
    }

    // Q2: a failure before anything reaches a provider (nothing listens on port 9).
    let unreachable = BedrockModel::builder()
        .model_id(model_id.clone())
        .max_tokens(64)
        .sdk_config(config.clone())
        .endpoint_url("http://127.0.0.1:9".to_string())
        .build();
    if let Ok(mut agent) = Agent::builder().model(unreachable).printer(false).build() {
        let after = record_after(&agent);
        let result = invoke(&mut agent, "hi").await;
        report.info(
            "Q2 failure before sending (connection refused)",
            format!("invoke {:?}; AfterModelCallEvent {:?}", result.err().map(|e| e.name()), after.lock().expect("log")),
        );
    }
}

/// Q3: a BeforeModelCallEvent hook that returns an error.
async fn hook_blocks_the_call(report: &mut Report) {
    let model = MockModel::new().with_turn("must never be sent");
    let Ok(mut agent) = Agent::builder().model(model.clone()).printer(false).build() else {
        return report.check("Q3 build agent", false, String::new());
    };
    agent.add_hook(|_e: &mut BeforeModelCallEvent<'_>| -> Result<(), String> { Err(DENIED.into()) });
    let after_calls = Arc::new(AtomicUsize::new(0));
    let counter = after_calls.clone();
    agent.add_hook(move |_e: &mut AfterModelCallEvent<'_>| {
        counter.fetch_add(1, Ordering::SeqCst);
    });
    let result = agent.invoke("hi").await;
    let sent = model.requests().len();
    let after = after_calls.load(Ordering::SeqCst);
    report.check(
        "Q3 hook error: no model call sent, invocation fails with the hook's error",
        sent == 0 && result.as_ref().is_err_and(|e| e.to_string().contains(DENIED)),
        format!(
            "model requests {sent}, AfterModelCallEvent fired {after}x, invoke {:?}",
            result.map(|r| r.to_string()).map_err(|e| e.to_string())
        ),
    );
}

/// Q3, alternative: set_cancel skips the call but still fires AfterModelCallEvent.
async fn cancel_instead_of_error(report: &mut Report) {
    let model = MockModel::new().with_turn("must never be sent");
    let Ok(mut agent) = Agent::builder().model(model.clone()).printer(false).build() else {
        return report.check("Q3 build agent", false, String::new());
    };
    agent.add_hook(|e: &mut BeforeModelCallEvent<'_>| e.set_cancel(DENIED));
    let after = record_after(&agent);
    let result = agent.invoke("hi").await;
    report.info(
        "Q3 set_cancel",
        format!(
            "model requests {}, AfterModelCallEvent {:?}, invoke {:?}",
            model.requests().len(),
            after.lock().expect("log"),
            result.map(|r| r.to_string()).map_err(|e| e.to_string())
        ),
    );
}

/// Q4: an orchestrator calls a sub-agent (agent as tool) whose model call is denied.
async fn orchestrator_sees_denied_sub_agent(report: &mut Report) {
    let sub_model = MockModel::new().with_turn("sub-agent answer, must never be sent");
    let Ok(sub) = Agent::builder().model(sub_model.clone()).name("worker").description("Does the work").printer(false).build()
    else {
        return report.check("Q4 build sub-agent", false, String::new());
    };
    sub.add_hook(|_e: &mut BeforeModelCallEvent<'_>| -> Result<(), String> { Err(DENIED.into()) });

    let mut input = JsonObject::new();
    input.insert("input".into(), JsonValue::String("do the work".into()));
    let orch_model = MockModel::new()
        .with_turn(MockTurn::content([ContentBlock::from(ToolUseBlock::new("worker", "call-1", JsonValue::Object(input)))]))
        .with_turn("orchestrator final answer");
    let Ok(mut orch) = Agent::builder()
        .model(orch_model.clone())
        .tools([sub.as_tool(AgentAsToolOptions::default())])
        .printer(false)
        .build()
    else {
        return report.check("Q4 build orchestrator", false, String::new());
    };
    let result = orch.invoke("delegate the work").await;
    let tool_result = orch.messages().iter().flat_map(|m| m.content.iter()).find_map(|b| match b {
        ContentBlock::ToolResult(r) => Some(r.clone()),
        _ => None,
    });
    let status_error = tool_result.as_ref().is_some_and(|r| r.status == ToolResultStatus::Error);
    report.check(
        "Q4 denied sub-agent: no sub-agent model call, orchestrator gets an error tool result",
        sub_model.requests().is_empty() && status_error,
        format!(
            "sub-agent model requests {}, orchestrator model requests {}, tool result {:?}, invoke {:?}",
            sub_model.requests().len(),
            orch_model.requests().len(),
            tool_result.map(|r| (r.status, r.content)),
            result.map(|r| r.to_string()).map_err(|e| e.to_string())
        ),
    );
}
