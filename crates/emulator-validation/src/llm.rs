//! Spec 01 task D4: a Bedrock Converse call under a ledger reservation (R8.3, R8.9, R8.13).
//!
//! reserve w → Converse with maxTokens → settle at the cost from the reported usage.
//! Prices are the illustrative spec 01 prices: 3 $/M input, 15 $/M output tokens.

use crate::ledger::{Ledgers, Money, Reservation, err};
use aws_sdk_bedrockruntime::Client;
use aws_sdk_bedrockruntime::types::{ContentBlock, ConversationRole, InferenceConfiguration, Message, SystemContentBlock};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// µ$ per input and output token.
pub const PRICE_IN: Money = 3;
pub const PRICE_OUT: Money = 15;
/// Allowance for the provider's chat template, on top of the request's bytes (R8.13).
pub const MARGIN_TOKENS: u64 = 64;
pub const PER_MESSAGE_TOKENS: u64 = 8;

/// Upper bound on input tokens: the UTF-8 byte length of every text the request
/// carries plus a fixed template margin. Conservative for this experiment only;
/// production needs the provider's tokenizer or a documented bound for it.
pub fn input_token_bound(system: Option<&str>, messages: &[&str]) -> u64 {
    let bytes = system.map_or(0, str::len) + messages.iter().map(|m| m.len()).sum::<usize>();
    let parts = messages.len() as u64 + u64::from(system.is_some());
    bytes as u64 + MARGIN_TOKENS + PER_MESSAGE_TOKENS * parts
}

/// `w = input_bound · p_in + max_tokens · p_out` (R2.2).
pub fn worst_case(input_bound: u64, max_tokens: u64) -> Money {
    input_bound as Money * PRICE_IN + max_tokens as Money * PRICE_OUT
}

/// `a = input · p_in + output · p_out` (R2.3).
pub fn cost(input_tokens: u64, output_tokens: u64) -> Money {
    input_tokens as Money * PRICE_IN + output_tokens as Money * PRICE_OUT
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The ledger refused the reservation; no request was sent.
    Denied { w: Money },
    /// Settled at `a ≤ w`.
    Completed { w: Money, a: Money, input_tokens: u64, output_tokens: u64, input_bound: u64, stop_reason: String },
    /// The call failed after the request may have been sent: settled at `w` (R8.9).
    Failed { w: Money, error: String },
    /// The reported usage broke the bound (input above the byte bound, output above
    /// max_tokens, or a > w): settled at `w`, and the experiment must report it.
    BoundViolated { w: Money, a: Money, input_tokens: u64, output_tokens: u64, input_bound: u64 },
}

/// A Bedrock client plus a count of Converse requests sent, so tests can check
/// "calls sent = successful reservations".
#[derive(Clone)]
pub struct Llm {
    client: Client,
    model_id: String,
    sent: Arc<AtomicU64>,
}

impl Llm {
    pub fn new(client: Client, model_id: impl Into<String>) -> Self {
        Self { client, model_id: model_id.into(), sent: Arc::default() }
    }

    pub fn calls_sent(&self) -> u64 {
        self.sent.load(Ordering::SeqCst)
    }

    /// One call charged to ledger `pk`.
    pub async fn call(
        &self,
        ledgers: &Ledgers,
        pk: &str,
        system: Option<&str>,
        prompt: &str,
        max_tokens: u64,
    ) -> Result<Outcome, String> {
        if max_tokens == 0 || max_tokens > i32::MAX as u64 {
            return Err(format!("max_tokens {max_tokens} out of range"));
        }
        let input_bound = input_token_bound(system, &[prompt]);
        let w = worst_case(input_bound, max_tokens);
        if ledgers.reserve(pk, w).await? == Reservation::Denied {
            return Ok(Outcome::Denied { w });
        }
        let (input_tokens, output_tokens, stop_reason) = match self.converse(system, prompt, max_tokens).await {
            Ok(Sent::Reply { input_tokens, output_tokens, stop_reason }) => (input_tokens, output_tokens, stop_reason),
            Ok(Sent::Failed(error)) => {
                ledgers.settle(pk, w, w).await?;
                return Ok(Outcome::Failed { w, error });
            }
            Err(e) => {
                // Nothing was sent: release the whole reservation.
                ledgers.release(pk, w).await?;
                return Err(e);
            }
        };
        let a = cost(input_tokens, output_tokens);
        if input_tokens > input_bound || output_tokens > max_tokens || a > w {
            ledgers.settle(pk, w, w).await?;
            return Ok(Outcome::BoundViolated { w, a, input_tokens, output_tokens, input_bound });
        }
        ledgers.settle(pk, w, a).await?;
        Ok(Outcome::Completed {
            w,
            a,
            input_tokens,
            output_tokens,
            input_bound,
            stop_reason,
        })
    }

    /// Sends one Converse request (counted in `calls_sent`). `Err` means nothing was sent;
    /// `Sent::Failed` means the request may have been sent, so its cost is unknown.
    pub async fn converse(&self, system: Option<&str>, prompt: &str, max_tokens: u64) -> Result<Sent, String> {
        let message = Message::builder()
            .role(ConversationRole::User)
            .content(ContentBlock::Text(prompt.to_string()))
            .build()
            .map_err(|e| format!("cannot build the request: {e}"))?;
        let mut request = self
            .client
            .converse()
            .model_id(&self.model_id)
            .messages(message)
            .inference_config(InferenceConfiguration::builder().max_tokens(max_tokens as i32).build());
        if let Some(s) = system {
            request = request.system(SystemContentBlock::Text(s.to_string()));
        }
        self.sent.fetch_add(1, Ordering::SeqCst);
        let response = match request.send().await {
            Ok(r) => r,
            Err(e) => return Ok(Sent::Failed(err(e))),
        };
        let Some(usage) = response.usage() else {
            return Ok(Sent::Failed("response has no token usage".into()));
        };
        Ok(Sent::Reply {
            input_tokens: usage.input_tokens().max(0) as u64,
            output_tokens: usage.output_tokens().max(0) as u64,
            stop_reason: response.stop_reason().as_str().to_string(),
        })
    }
}

/// What one Converse request returned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sent {
    Reply { input_tokens: u64, output_tokens: u64, stop_reason: String },
    Failed(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bound_counts_utf8_bytes_and_the_margin() {
        // "é" is 2 bytes, "日" 3: a character count would under-count.
        assert_eq!(input_token_bound(None, &["é日"]), 5 + MARGIN_TOKENS + PER_MESSAGE_TOKENS);
        assert_eq!(input_token_bound(Some("ab"), &["c"]), 3 + MARGIN_TOKENS + 2 * PER_MESSAGE_TOKENS);
    }

    #[test]
    fn worst_case_and_cost_use_the_spec_prices() {
        assert_eq!(worst_case(1_000, 2_048), 3_000 + 30_720);
        assert_eq!(cost(1_000, 100), 3_000 + 1_500);
        assert!(cost(1_000, 2_048) <= worst_case(1_000, 2_048));
    }
}
