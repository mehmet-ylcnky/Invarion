//! Spec 02 D2: client-side partition fault layer and settlement outbox (R8.2, design 3.5).
//!
//! All ledgers live in one emulator, so a partition is injected in the client. Each sub-agent
//! talks to the ledgers through its own `PartitionedLedger`. While that sub-agent is cut off,
//! every operation that touches the root's items fails with a synthetic timeout and is never
//! sent; operations on its own ledger pass (worker and ledger are co-located, R2.2). This tests
//! the protocol's reaction to lost replies, not the network or DynamoDB's availability (R8.5).

use crate::ledger::{Balance, Ledgers, Money, Released, Reservation, Settled, TopUp};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// The error of an operation blocked by the partition. The operation was not sent, but the
/// caller cannot know that: it must treat the outcome as unknown, as after a real timeout.
pub const TIMEOUT: &str = "timeout: no reply from the root (link cut, request not sent)";

pub fn is_timeout(e: &str) -> bool {
    e == TIMEOUT
}

/// One flag per sub-agent, set and cleared by the test between phases.
#[derive(Clone)]
pub struct Partition {
    cut: Arc<Vec<AtomicBool>>,
}

impl Partition {
    pub fn new(sub_agents: usize) -> Self {
        Self { cut: Arc::new((0..sub_agents).map(|_| AtomicBool::new(false)).collect()) }
    }

    pub fn cut(&self, sub: usize) {
        self.cut[sub].store(true, Ordering::SeqCst);
    }

    pub fn heal(&self, sub: usize) {
        self.cut[sub].store(false, Ordering::SeqCst);
    }

    pub fn is_cut(&self, sub: usize) -> bool {
        self.cut[sub].load(Ordering::SeqCst)
    }
}

/// Sub-agent `sub`'s view of the ledgers: `root` is the ledger across the cut link.
#[derive(Clone)]
pub struct PartitionedLedger {
    inner: Ledgers,
    partition: Partition,
    sub: usize,
    root: String,
    blocked: Arc<AtomicU64>,
}

impl PartitionedLedger {
    pub fn new(inner: Ledgers, partition: Partition, sub: usize, root: &str) -> Self {
        Self { inner, partition, sub, root: root.to_string(), blocked: Arc::new(AtomicU64::new(0)) }
    }

    /// Operations blocked so far (none of them reached the emulator).
    pub fn blocked(&self) -> u64 {
        self.blocked.load(Ordering::SeqCst)
    }

    /// Fails if the operation touches the root's items while this sub-agent is cut off.
    /// Keyed operations on the root also write `res#`/`tomb#` items, which belong to the root.
    fn guard(&self, ledgers: &[&str]) -> Result<(), String> {
        if self.partition.is_cut(self.sub) && ledgers.contains(&self.root.as_str()) {
            self.blocked.fetch_add(1, Ordering::SeqCst);
            return Err(TIMEOUT.into());
        }
        Ok(())
    }

    pub async fn reserve(&self, pk: &str, w: Money) -> Result<Reservation, String> {
        self.guard(&[pk])?;
        self.inner.reserve(pk, w).await
    }

    pub async fn settle(&self, pk: &str, w: Money, a: Money) -> Result<(), String> {
        self.guard(&[pk])?;
        self.inner.settle(pk, w, a).await
    }

    pub async fn reserve_keyed(&self, pk: &str, id: &str, w: Money) -> Result<Reservation, String> {
        self.guard(&[pk])?;
        self.inner.reserve_keyed(pk, id, w).await
    }

    pub async fn settle_keyed(&self, pk: &str, id: &str, w: Money, a: Money) -> Result<Settled, String> {
        self.guard(&[pk])?;
        self.inner.settle_keyed(pk, id, w, a).await
    }

    pub async fn release_keyed(&self, pk: &str, id: &str, w: Money) -> Result<Released, String> {
        self.guard(&[pk])?;
        self.inner.release_keyed(pk, id, w).await
    }

    pub async fn top_up(&self, from: &str, to: &str, g: Money, token: &str) -> Result<TopUp, String> {
        self.guard(&[from, to])?;
        self.inner.top_up(from, to, g, token).await
    }

    pub async fn balance(&self, pk: &str) -> Result<Balance, String> {
        self.guard(&[pk])?;
        self.inner.balance(pk).await
    }
}

/// A settlement or release waiting for the root to acknowledge it (R3.5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pending {
    Settle { pk: String, id: String, w: Money, a: Money },
    Release { pk: String, id: String, w: Money },
}

/// What one flush did. `kept` entries timed out and stay queued.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flushed {
    pub applied: u64,
    pub already_applied: u64,
    pub tombstoned: u64,
    pub kept: u64,
}

/// An in-memory outbox; durability is assumed, as in design 3.5.
#[derive(Default)]
pub struct Outbox {
    entries: Mutex<Vec<Pending>>,
}

impl Outbox {
    pub fn push(&self, p: Pending) {
        self.entries.lock().expect("outbox lock").push(p);
    }

    pub fn len(&self) -> usize {
        self.entries.lock().expect("outbox lock").len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// A copy of the queued entries, for re-sending them deliberately in a test.
    pub fn entries(&self) -> Vec<Pending> {
        self.entries.lock().expect("outbox lock").clone()
    }

    /// Sends every entry once. Acknowledged entries (applied, already applied, tombstoned) are
    /// removed; timed-out ones are kept. Another error stops the flush and keeps the rest.
    pub async fn flush(&self, l: &PartitionedLedger) -> Result<Flushed, String> {
        let todo = std::mem::take(&mut *self.entries.lock().expect("outbox lock"));
        let mut f = Flushed::default();
        let mut keep = Vec::new();
        let mut failure = None;
        for p in todo {
            if failure.is_some() {
                keep.push(p);
                continue;
            }
            let sent = match &p {
                Pending::Settle { pk, id, w, a } => l.settle_keyed(pk, id, *w, *a).await.map(|s| match s {
                    Settled::Applied => &mut f.applied,
                    Settled::AlreadyApplied => &mut f.already_applied,
                }),
                Pending::Release { pk, id, w } => l.release_keyed(pk, id, *w).await.map(|r| match r {
                    Released::Released => &mut f.applied,
                    Released::Tombstoned => &mut f.tombstoned,
                }),
            };
            match sent {
                Ok(counter) => *counter += 1,
                Err(e) if is_timeout(&e) => {
                    f.kept += 1;
                    keep.push(p);
                }
                Err(e) => {
                    failure = Some(e);
                    keep.push(p);
                }
            }
        }
        // Entries pushed during the flush stay behind the ones kept from before it.
        let mut entries = self.entries.lock().expect("outbox lock");
        keep.append(&mut entries);
        *entries = keep;
        failure.map_or(Ok(f), Err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A client that would fail on any send: the tests below only take paths that send nothing.
    fn offline() -> Ledgers {
        let conf = aws_sdk_dynamodb::Config::builder()
            .behavior_version(aws_sdk_dynamodb::config::BehaviorVersion::latest())
            .region(aws_sdk_dynamodb::config::Region::new("us-east-1"))
            .endpoint_url("http://127.0.0.1:9")
            .build();
        Ledgers::new(aws_sdk_dynamodb::Client::from_conf(conf), "t")
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
    }

    #[test]
    fn flags_are_per_sub_agent() {
        let p = Partition::new(3);
        p.cut(1);
        assert_eq!((p.is_cut(0), p.is_cut(1), p.is_cut(2)), (false, true, false));
        p.heal(1);
        assert!(!p.is_cut(1));
    }

    #[test]
    fn a_cut_sub_agent_cannot_reach_the_root_and_nothing_is_sent() {
        let p = Partition::new(2);
        let l = PartitionedLedger::new(offline(), p.clone(), 0, "root");
        p.cut(0);
        rt().block_on(async {
            assert_eq!(l.reserve_keyed("root", "1", 5).await, Err(TIMEOUT.into()));
            assert_eq!(l.settle_keyed("root", "1", 5, 3).await, Err(TIMEOUT.into()));
            assert_eq!(l.release_keyed("root", "1", 5).await, Err(TIMEOUT.into()));
            assert_eq!(l.top_up("root", "sub-0", 5, "t").await, Err(TIMEOUT.into()));
            assert_eq!(l.balance("root").await, Err(TIMEOUT.into()));
            assert_eq!(l.reserve("root", 5).await, Err(TIMEOUT.into()));
            assert_eq!(l.settle("root", 5, 3).await, Err(TIMEOUT.into()));
        });
        assert_eq!(l.blocked(), 7);
        // Own ledger: passes the guard, so it is sent (and fails here only because the client is offline).
        let own = rt().block_on(l.reserve("sub-0", 5));
        assert!(own.as_ref().is_err_and(|e| !is_timeout(e)), "{own:?}");
        assert_eq!(l.blocked(), 7);
    }

    #[test]
    fn other_sub_agents_are_not_blocked() {
        let p = Partition::new(2);
        p.cut(0);
        let other = PartitionedLedger::new(offline(), p, 1, "root");
        let r = rt().block_on(other.reserve_keyed("root", "1", 5));
        assert!(r.as_ref().is_err_and(|e| !is_timeout(e)), "{r:?}");
        assert_eq!(other.blocked(), 0);
    }

    #[test]
    fn a_flush_while_cut_keeps_every_entry_in_order() {
        let p = Partition::new(1);
        p.cut(0);
        let l = PartitionedLedger::new(offline(), p, 0, "root");
        let o = Outbox::default();
        let settle = Pending::Settle { pk: "root".into(), id: "1".into(), w: 10, a: 4 };
        let release = Pending::Release { pk: "root".into(), id: "2".into(), w: 7 };
        o.push(settle.clone());
        o.push(release.clone());
        let f = rt().block_on(o.flush(&l)).unwrap();
        assert_eq!(f, Flushed { kept: 2, ..Flushed::default() });
        assert_eq!(o.entries(), vec![settle, release]);
    }
}
