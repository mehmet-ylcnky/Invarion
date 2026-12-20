//! Spec 01 task D6: a budget plugin for Strands agents (R8.8, R8.9, R8.12).
//!
//! Before each model call it reserves the worst case at the agent's ledger and,
//! if the ledger denies, fails the call so no request is sent. After the call it
//! settles at the cost of the reported usage. Settle rules (design 3.4.1, from
//! spike D1b):
//! - a response: the usage on the response message;
//! - `MaxTokensError` (output cut at max_tokens): the usage on its partial message;
//! - any other error: the worst case, because the request may have reached the
//!   provider (strands cannot tell a refused connection from a reset after sending).
//!
//! The plugin runs inside the agent's process, so it is a client of the ledger, not
//! the authority: the DynamoDB ledger is. An agent that skips the plugin and holds
//! provider credentials can still call the model (no invocation enforcement).

use crate::ledger::{Ledgers, Money, Reservation};
use crate::llm::{MARGIN_TOKENS, cost, worst_case};
use std::fmt::Debug;
use std::sync::{Arc, Mutex, PoisonError};
use strands::hooks::{AfterModelCallEvent, BeforeModelCallEvent, Hook};
use strands::{Agent, BoxError, Error, async_trait};

/// What the plugin did, for checks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PluginStats {
    pub reservations: u64,
    pub denials: u64,
    /// Settled at the usage of a response.
    pub settled_usage: u64,
    /// Settled at the usage of a MaxTokensError's partial message.
    pub settled_partial: u64,
    /// Settled at the worst case after a failed call.
    pub settled_worst_case: u64,
    /// Reported usage above the bound (input or output); settled at the worst case.
    pub violations: u64,
    /// Σ settled cost.
    pub spent: Money,
}

struct Pending {
    w: Money,
    input_bound: u64,
    max_tokens: u64,
}

struct Inner {
    ledgers: Ledgers,
    pk: String,
    pending: Mutex<Option<Pending>>,
    stats: Mutex<PluginStats>,
}

impl Inner {
    fn stats(&self) -> std::sync::MutexGuard<'_, PluginStats> {
        self.stats.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One plugin per agent, bound to that agent's ledger.
#[derive(Clone)]
pub struct BudgetPlugin(Arc<Inner>);

struct Before(Arc<Inner>);
struct After(Arc<Inner>);

impl BudgetPlugin {
    pub fn new(ledgers: Ledgers, ledger: impl Into<String>) -> Self {
        Self(Arc::new(Inner {
            ledgers,
            pk: ledger.into(),
            pending: Mutex::new(None),
            stats: Mutex::default(),
        }))
    }

    /// Registers the before and after hooks on `agent`.
    pub fn attach(&self, agent: &Agent) {
        // Dropping the cleanup handle keeps the hook registered.
        let _ = agent.add_hook_impl::<BeforeModelCallEvent<'_>>(Before(self.0.clone()));
        let _ = agent.add_hook_impl::<AfterModelCallEvent<'_>>(After(self.0.clone()));
    }

    pub fn ledger(&self) -> &str {
        &self.0.pk
    }

    pub fn stats(&self) -> PluginStats {
        self.0.stats().clone()
    }
}

fn debug_len(x: &impl Debug) -> usize {
    format!("{x:?}").len()
}

#[async_trait]
impl<'a> Hook<BeforeModelCallEvent<'a>> for Before {
    async fn handle(&self, event: &mut BeforeModelCallEvent<'a>) -> Result<(), BoxError> {
        let max_tokens = event
            .model()
            .get_config()
            .max_tokens
            .ok_or("budget: the model sets no max_tokens, so the call has no worst case")?;
        // Input bound (R8.13): the Debug form of everything the request carries. It holds
        // every string's UTF-8 bytes (Debug only adds quotes, escapes and field names), so
        // it is at least the byte length of the serialized request.
        let agent = event.agent();
        let bytes = debug_len(&agent.messages())
            + debug_len(&agent.system_prompt())
            + debug_len(&agent.tool_registry().tool_specs());
        let input_bound = bytes as u64 + MARGIN_TOKENS;
        let w = worst_case(input_bound, max_tokens);
        let inner = &self.0;
        if inner.pending.lock().unwrap_or_else(PoisonError::into_inner).is_some() {
            return Err("budget: the previous model call of this agent was not settled".into());
        }
        match inner.ledgers.reserve(&inner.pk, w).await? {
            Reservation::Admitted => {
                *inner.pending.lock().unwrap_or_else(PoisonError::into_inner) = Some(Pending { w, input_bound, max_tokens });
                inner.stats().reservations += 1;
                Ok(())
            }
            Reservation::Denied => {
                inner.stats().denials += 1;
                Err(format!("budget denied: ledger {} cannot reserve {w} µ$", inner.pk).into())
            }
        }
    }
}

#[async_trait]
impl<'a> Hook<AfterModelCallEvent<'a>> for After {
    async fn handle(&self, event: &mut AfterModelCallEvent<'a>) -> Result<(), BoxError> {
        let inner = &self.0;
        // Nothing reserved: the before hook failed or another hook cancelled the call.
        let Some(p) = inner.pending.lock().unwrap_or_else(PoisonError::into_inner).take() else {
            return Ok(());
        };
        let reported = if let Some(stop) = event.stop_data() {
            stop.message.metadata.as_ref().and_then(|m| m.usage).map(|u| (u, false))
        } else if let Some(Error::MaxTokens(e)) = event.error() {
            e.partial_message.metadata.as_ref().and_then(|m| m.usage).map(|u| (u, true))
        } else {
            None
        };
        let (a, how) = match reported {
            Some((u, partial)) if u.input_tokens <= p.input_bound && u.output_tokens <= p.max_tokens => {
                (cost(u.input_tokens, u.output_tokens), if partial { Settled::Partial } else { Settled::Usage })
            }
            Some(_) => (p.w, Settled::Violation),
            None => (p.w, Settled::WorstCase),
        };
        inner.ledgers.settle(&inner.pk, p.w, a).await?;
        let mut st = inner.stats();
        st.spent += a;
        match how {
            Settled::Usage => st.settled_usage += 1,
            Settled::Partial => st.settled_partial += 1,
            Settled::WorstCase => st.settled_worst_case += 1,
            Settled::Violation => st.violations += 1,
        }
        Ok(())
    }
}

enum Settled {
    Usage,
    Partial,
    WorstCase,
    Violation,
}
