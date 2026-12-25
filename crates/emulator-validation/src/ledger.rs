//! Spec 01 task D3: budget ledgers in one DynamoDB table (R8.2, R8.5).
//!
//! One item per ledger: `pk`, and `avail`, `reserved`, `spent` as numbers in µ$.
//! The DynamoDB item is the authority; every change is one conditional write, so
//! concurrent workers cannot over-admit.
//!
//! Spec 02 D1 adds keyed operations: `reserve_keyed` also writes an item `res#<id>`, and
//! `settle_keyed` and `release_keyed` delete it in the same transaction, so a re-sent
//! settlement or release applies at most once. A release for an id that was never reserved
//! leaves a tombstone `tomb#<id>`, and a later `reserve_keyed` with that id is denied.
//!
//! Spec 03 D1 adds epochs. A ledger item may carry an `epoch` attribute; a missing one is
//! epoch 0, so spec 01's and 02's items and operations are unchanged. `reserve_epoch`,
//! `reserve_keyed_epoch` and `top_up_epoch` admit only requests of the epoch an item holds now
//! (`StaleEpoch` otherwise). `revoke` bumps a child's epoch and moves its available balance to
//! the parent in one transaction, at most once per epoch.

use aws_sdk_dynamodb::Client;
use aws_sdk_dynamodb::error::DisplayErrorContext;
use aws_sdk_dynamodb::types::{
    AttributeDefinition, AttributeValue, BillingMode, ConditionCheck, Delete, KeySchemaElement, KeyType, Put,
    ScalarAttributeType, TableStatus, TransactWriteItem, Update,
};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

pub type Money = i64;

/// The balances of one ledger.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Balance {
    pub avail: Money,
    pub reserved: Money,
    pub spent: Money,
}

impl Balance {
    pub fn total(&self) -> Money {
        self.avail + self.reserved + self.spent
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reservation {
    Admitted,
    /// `avail < w`: nothing changed.
    Denied,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopUp {
    Granted,
    /// The source ledger holds less than the amount: nothing changed.
    SourceShort,
}

/// Spec 02: the outcome of a keyed settlement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Settled {
    Applied,
    /// `res#<id>` was already gone: an earlier send was applied, nothing changed.
    AlreadyApplied,
}

/// Spec 02: the outcome of a keyed release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Released {
    Released,
    /// No reservation with this id: a tombstone now denies any later reserve with it.
    Tombstoned,
}

/// Spec 03: the outcome of an epoch-checked reservation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EpochReservation {
    Admitted,
    /// `avail < w`: nothing changed.
    Denied,
    /// The request's epoch is not the ledger's current one: its incarnation was revoked.
    StaleEpoch,
}

/// Spec 03: the outcome of a revocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Revoked {
    /// The child moved to the next epoch and `returned` went to the parent.
    Applied { returned: Money },
    /// The child had already left the expected epoch: an earlier send was applied.
    AlreadyRevoked,
}

/// Spec 03: an open reservation, as stored in its `res#<id>` item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenReservation {
    pub id: String,
    pub ledger: String,
    pub w: Money,
    pub epoch: u64,
}

/// The condition "the item's epoch is `:e`", where a missing epoch is 0.
fn epoch_is(e: u64) -> &'static str {
    if e == 0 { "(attribute_not_exists(epoch) OR epoch = :e)" } else { "epoch = :e" }
}

/// Item keys of a reservation and of its tombstone.
pub fn res_key(id: &str) -> String {
    format!("res#{id}")
}

pub fn tomb_key(id: &str) -> String {
    format!("tomb#{id}")
}

fn is_ledger(pk: &str) -> bool {
    !pk.starts_with("res#") && !pk.starts_with("tomb#") && !pk.starts_with("late#")
}

/// How often a write that lost a race against a concurrent transaction on the same item is tried
/// again, with a back-off of 10, 20, 40 … ms. DynamoDB applied nothing in the attempt that lost
/// (`TransactionConflict`), and the AWS SDKs do not retry it themselves.
const CONFLICT_RETRIES: u32 = 8;

async fn conflict_backoff(attempt: u32) {
    tokio::time::sleep(Duration::from_millis(10 << attempt)).await;
}

pub(crate) fn err<E: std::error::Error>(e: E) -> String {
    let full = DisplayErrorContext(e).to_string();
    // Drop the raw HTTP response the SDK appends.
    full.find(" (").map_or(full.clone(), |i| full[..i].to_string())
}

fn n(v: Money) -> AttributeValue {
    AttributeValue::N(v.to_string())
}

fn key(pk: &str) -> AttributeValue {
    AttributeValue::S(pk.to_string())
}

fn number(item: &HashMap<String, AttributeValue>, field: &str) -> Result<Money, String> {
    item.get(field)
        .and_then(|v| v.as_n().ok())
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| format!("{field} missing or not an integer"))
}

/// Whether transaction item `i` failed its condition.
fn failed(codes: &[String], i: usize) -> bool {
    codes.get(i).is_some_and(|c| c == "ConditionalCheckFailed")
}

fn balance_of(item: &HashMap<String, AttributeValue>) -> Result<Balance, String> {
    Ok(Balance { avail: number(item, "avail")?, reserved: number(item, "reserved")?, spent: number(item, "spent")? })
}

/// A table of ledgers.
#[derive(Clone)]
pub struct Ledgers {
    client: Client,
    table: String,
    /// Writes tried again after a transaction conflict, over all clones of this handle.
    conflicts: Arc<AtomicU64>,
}

impl Ledgers {
    /// Creates the table (on demand, key `pk`) and waits until it is ACTIVE.
    pub async fn create(client: Client, table: &str) -> Result<Self, String> {
        client
            .create_table()
            .table_name(table)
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
        for _ in 0..60 {
            let d = client.describe_table().table_name(table).send().await.map_err(err)?;
            if d.table().and_then(|t| t.table_status()) == Some(&TableStatus::Active) {
                return Ok(Self { client, table: table.to_string(), conflicts: Arc::default() });
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        Err(format!("table {table} not ACTIVE after 30 s"))
    }

    /// A handle on an existing table; sends nothing.
    pub fn new(client: Client, table: &str) -> Self {
        Self { client, table: table.to_string(), conflicts: Arc::default() }
    }

    /// Writes tried again because a concurrent transaction held the same item.
    pub fn conflicts_retried(&self) -> u64 {
        self.conflicts.load(Ordering::SeqCst)
    }

    pub fn table(&self) -> &str {
        &self.table
    }

    /// Creates ledger `pk` with `avail` and nothing reserved or spent. Fails if it exists.
    pub async fn open(&self, pk: &str, avail: Money) -> Result<(), String> {
        if avail < 0 {
            return Err(format!("ledger {pk}: initial avail {avail} < 0"));
        }
        self.client
            .put_item()
            .table_name(&self.table)
            .item("pk", key(pk))
            .item("avail", n(avail))
            .item("reserved", n(0))
            .item("spent", n(0))
            .condition_expression("attribute_not_exists(pk)")
            .send()
            .await
            .map_err(err)?;
        Ok(())
    }

    /// Reserves the worst case `w` if `avail ≥ w` (R2.2).
    pub async fn reserve(&self, pk: &str, w: Money) -> Result<Reservation, String> {
        if w <= 0 {
            return Err(format!("ledger {pk}: worst case {w} must be > 0"));
        }
        let mut attempt = 0;
        loop {
            let out = self
                .client
                .update_item()
                .table_name(&self.table)
                .key("pk", key(pk))
                .update_expression("SET avail = avail - :w, reserved = reserved + :w")
                .condition_expression("avail >= :w")
                .expression_attribute_values(":w", n(w))
                .send()
                .await;
            match out {
                Ok(_) => return Ok(Reservation::Admitted),
                Err(e) if e.as_service_error().is_some_and(|s| s.is_conditional_check_failed_exception()) => {
                    return Ok(Reservation::Denied);
                }
                Err(e) if attempt < CONFLICT_RETRIES && e.as_service_error().is_some_and(|s| s.is_transaction_conflict_exception()) => {
                    self.conflicts.fetch_add(1, Ordering::SeqCst);
                    conflict_backoff(attempt).await;
                    attempt += 1;
                }
                Err(e) => return Err(err(e)),
            }
        }
    }

    /// Settles a reservation of `w` at actual cost `a` and releases `w − a` (R2.3).
    /// `a > w` would break the bound, so it is refused before any write; so is
    /// settling more than is reserved.
    pub async fn settle(&self, pk: &str, w: Money, a: Money) -> Result<(), String> {
        if w <= 0 || !(0..=w).contains(&a) {
            return Err(format!("ledger {pk}: settle needs 0 ≤ a ≤ w and w > 0, got a = {a}, w = {w}"));
        }
        let mut attempt = 0;
        loop {
            let out = self
                .client
                .update_item()
                .table_name(&self.table)
                .key("pk", key(pk))
                .update_expression("SET reserved = reserved - :w, spent = spent + :a, avail = avail + :r")
                .condition_expression("reserved >= :w")
                .expression_attribute_values(":w", n(w))
                .expression_attribute_values(":a", n(a))
                .expression_attribute_values(":r", n(w - a))
                .send()
                .await;
            match out {
                Ok(_) => return Ok(()),
                Err(e) if attempt < CONFLICT_RETRIES && e.as_service_error().is_some_and(|s| s.is_transaction_conflict_exception()) => {
                    self.conflicts.fetch_add(1, Ordering::SeqCst);
                    conflict_backoff(attempt).await;
                    attempt += 1;
                }
                Err(e) => return Err(format!("ledger {pk}: settle w = {w}, a = {a}: {}", err(e))),
            }
        }
    }

    /// Spec 04 R2.4: reserves a hold `h ≥ 0` that may be below the call's worst case. A hold of
    /// 0 (policy "none") is admitted while `avail > 0`.
    pub async fn reserve_hold(&self, pk: &str, h: Money) -> Result<Reservation, String> {
        if h < 0 {
            return Err(format!("ledger {pk}: hold {h} must be ≥ 0"));
        }
        let cond = if h == 0 { "avail > :h" } else { "avail >= :h" };
        match self.update_retry(pk, "SET avail = avail - :h, reserved = reserved + :h", cond, &[(":h", h)]).await? {
            true => Ok(Reservation::Admitted),
            false => Ok(Reservation::Denied),
        }
    }

    /// Spec 04 R8.2: settles a hold `h` at actual cost `a`, which may exceed `h`: the available
    /// balance may go below zero, so an overspend is visible in the ledger.
    pub async fn settle_over(&self, pk: &str, h: Money, a: Money) -> Result<(), String> {
        if h < 0 || a < 0 {
            return Err(format!("ledger {pk}: settle_over needs h, a ≥ 0, got h = {h}, a = {a}"));
        }
        let expr = "SET reserved = reserved - :h, spent = spent + :a, avail = avail + :d";
        match self.update_retry(pk, expr, "reserved >= :h", &[(":h", h), (":a", a), (":d", h - a)]).await? {
            true => Ok(()),
            false => Err(format!("ledger {pk}: settle_over h = {h}: less than h reserved")),
        }
    }

    /// One conditional update, retried after a transaction conflict. `false`: the condition failed.
    async fn update_retry(&self, pk: &str, expr: &str, cond: &str, values: &[(&str, Money)]) -> Result<bool, String> {
        let mut attempt = 0;
        loop {
            let mut u = self.client.update_item().table_name(&self.table).key("pk", key(pk)).update_expression(expr).condition_expression(cond);
            for (name, v) in values {
                u = u.expression_attribute_values(*name, n(*v));
            }
            match u.send().await {
                Ok(_) => return Ok(true),
                Err(e) if e.as_service_error().is_some_and(|s| s.is_conditional_check_failed_exception()) => return Ok(false),
                Err(e) if attempt < CONFLICT_RETRIES && e.as_service_error().is_some_and(|s| s.is_transaction_conflict_exception()) => {
                    self.conflicts.fetch_add(1, Ordering::SeqCst);
                    conflict_backoff(attempt).await;
                    attempt += 1;
                }
                Err(e) => return Err(format!("ledger {pk}: {}", err(e))),
            }
        }
    }

    /// Releases a reservation that was never used (settle at 0).
    pub async fn release(&self, pk: &str, w: Money) -> Result<(), String> {
        self.settle(pk, w, 0).await
    }

    /// Moves `g` from ledger `from` to ledger `to` in one transaction, conditioned
    /// on `from.avail ≥ g` (R8.5). `token` makes a retry idempotent: the same token
    /// sent again within DynamoDB's idempotency window applies the move once.
    pub async fn top_up(&self, from: &str, to: &str, g: Money, token: &str) -> Result<TopUp, String> {
        if g <= 0 || from == to {
            return Err(format!("top-up {from} → {to}: needs g > 0 and two ledgers, got g = {g}"));
        }
        let update = |pk: &str, expr: &str, cond: &str| -> Result<TransactWriteItem, String> {
            let u = Update::builder()
                .table_name(&self.table)
                .key("pk", key(pk))
                .update_expression(expr)
                .condition_expression(cond)
                .expression_attribute_values(":g", n(g))
                .build()
                .map_err(err)?;
            Ok(TransactWriteItem::builder().update(u).build())
        };
        let mut attempt = 0;
        loop {
            // A retry after a conflict keeps the token, so a caller's replay of this top-up can
            // never apply it a second time. Whether DynamoDB remembers the token of a cancelled
            // attempt is not documented; if it does, the retries fail and report an error.
            let out = self
                .client
                .transact_write_items()
                .transact_items(update(from, "SET avail = avail - :g", "avail >= :g")?)
                // The receiver must exist; a missing one would otherwise be created with only `avail`.
                .transact_items(update(to, "SET avail = avail + :g", "attribute_exists(pk)")?)
                .client_request_token(token)
                .send()
                .await;
            match out {
                Ok(_) => return Ok(TopUp::Granted),
                Err(e) => {
                    use aws_sdk_dynamodb::operation::transact_write_items::TransactWriteItemsError;
                    // Reasons are per item, in order: [0] is the source's `avail >= :g`.
                    if let Some(TransactWriteItemsError::TransactionCanceledException(x)) = e.as_service_error() {
                        let codes: Vec<&str> = x.cancellation_reasons().iter().map(|r| r.code().unwrap_or("")).collect();
                        if attempt < CONFLICT_RETRIES && codes.contains(&"TransactionConflict") {
                            self.conflicts.fetch_add(1, Ordering::SeqCst);
                            conflict_backoff(attempt).await;
                            attempt += 1;
                            continue;
                        }
                        if codes.first() == Some(&"ConditionalCheckFailed") && codes.get(1).is_some_and(|c| *c != "ConditionalCheckFailed") {
                            return Ok(TopUp::SourceShort);
                        }
                        return Err(format!("top-up {from} → {to} cancelled, reasons {codes:?}"));
                    }
                    return Err(err(e));
                }
            }
        }
    }

    /// Strongly consistent balance of one ledger.
    pub async fn balance(&self, pk: &str) -> Result<Balance, String> {
        let got = self
            .client
            .get_item()
            .table_name(&self.table)
            .key("pk", key(pk))
            .consistent_read(true)
            .send()
            .await
            .map_err(err)?;
        let item = got.item().ok_or_else(|| format!("ledger {pk} does not exist"))?;
        balance_of(item).map_err(|e| format!("ledger {pk}: {e}"))
    }

    /// Spec 02 D1: reserves `w` under reservation `id`, in one transaction that updates the
    /// ledger, writes `res#<id>` and checks that `tomb#<id>` does not exist. Denied if
    /// `avail < w` or the id is tombstoned; reusing an open id is an error.
    pub async fn reserve_keyed(&self, pk: &str, id: &str, w: Money) -> Result<Reservation, String> {
        if w <= 0 {
            return Err(format!("ledger {pk}: worst case {w} must be > 0"));
        }
        let ledger = self.update(pk, "SET avail = avail - :w, reserved = reserved + :w", "avail >= :w", &[(":w", w)])?;
        let res = Put::builder()
            .table_name(&self.table)
            .item("pk", key(&res_key(id)))
            .item("ledger", key(pk))
            .item("w", n(w))
            .condition_expression("attribute_not_exists(pk)")
            .build()
            .map_err(err)?;
        let tomb = self.absent(&tomb_key(id))?;
        match self.transact(vec![ledger, TransactWriteItem::builder().put(res).build(), tomb]).await? {
            None => Ok(Reservation::Admitted),
            Some(c) if failed(&c, 1) => Err(format!("ledger {pk}: reservation id {id} is already open")),
            Some(c) if failed(&c, 0) || failed(&c, 2) => Ok(Reservation::Denied),
            Some(c) => Err(format!("reserve {id} on {pk} cancelled, reasons {c:?}")),
        }
    }

    /// Spec 02 D1: settles reservation `id` of `w` at `a`, deleting `res#<id>` on the condition
    /// that it exists. A second settle of the same id finds it gone and applies nothing.
    pub async fn settle_keyed(&self, pk: &str, id: &str, w: Money, a: Money) -> Result<Settled, String> {
        if w <= 0 || !(0..=w).contains(&a) {
            return Err(format!("ledger {pk}: settle needs 0 ≤ a ≤ w and w > 0, got a = {a}, w = {w}"));
        }
        let ledger = self.update(
            pk,
            "SET reserved = reserved - :w, spent = spent + :a, avail = avail + :r",
            "reserved >= :w",
            &[(":w", w), (":a", a), (":r", w - a)],
        )?;
        match self.transact(vec![self.delete_res(id)?, ledger]).await? {
            None => Ok(Settled::Applied),
            Some(c) if failed(&c, 0) => Ok(Settled::AlreadyApplied),
            Some(c) => Err(format!("settle {id} on {pk} cancelled, reasons {c:?}")),
        }
    }

    /// Spec 02 D1: releases reservation `id` of `w`. If no such reservation exists, writes the
    /// tombstone `tomb#<id>` in a transaction that checks `res#<id>` is still absent, so a
    /// reserve that races with it either lands first (and is released) or is denied.
    pub async fn release_keyed(&self, pk: &str, id: &str, w: Money) -> Result<Released, String> {
        if w <= 0 {
            return Err(format!("ledger {pk}: worst case {w} must be > 0"));
        }
        for _ in 0..2 {
            let ledger = self.update(pk, "SET reserved = reserved - :w, avail = avail + :w", "reserved >= :w", &[(":w", w)])?;
            match self.transact(vec![self.delete_res(id)?, ledger]).await? {
                None => return Ok(Released::Released),
                Some(c) if !failed(&c, 0) => return Err(format!("release {id} on {pk} cancelled, reasons {c:?}")),
                Some(_) => {}
            }
            let tomb = Put::builder().table_name(&self.table).item("pk", key(&tomb_key(id))).build().map_err(err)?;
            match self.transact(vec![TransactWriteItem::builder().put(tomb).build(), self.absent(&res_key(id))?]).await? {
                None => return Ok(Released::Tombstoned),
                Some(c) if failed(&c, 1) => {} // the reservation was written meanwhile: release it
                Some(c) => return Err(format!("tombstone {id} cancelled, reasons {c:?}")),
            }
        }
        Err(format!("release {id} on {pk}: reservation kept reappearing"))
    }

    /// Spec 05 R8.2: charges `a` for released reservation `id` once its usage record arrives
    /// (a late charge). In one transaction: write `late#<id>` on the condition that it does not
    /// exist, and move `a` from avail to spent, so avail may go below zero. A record delivered
    /// twice is charged once.
    pub async fn charge_late(&self, pk: &str, id: &str, a: Money) -> Result<Settled, String> {
        if a < 0 {
            return Err(format!("ledger {pk}: late charge {a} must be ≥ 0"));
        }
        let mark = Put::builder()
            .table_name(&self.table)
            .item("pk", key(&format!("late#{id}")))
            .condition_expression("attribute_not_exists(pk)")
            .build()
            .map_err(err)?;
        let ledger = self.update(pk, "SET avail = avail - :a, spent = spent + :a", "attribute_exists(pk)", &[(":a", a)])?;
        match self.transact(vec![TransactWriteItem::builder().put(mark).build(), ledger]).await? {
            None => Ok(Settled::Applied),
            Some(c) if failed(&c, 0) => Ok(Settled::AlreadyApplied),
            Some(c) => Err(format!("late charge {id} on {pk} cancelled, reasons {c:?}")),
        }
    }

    /// Spec 03: the current epoch of item `pk` (0 if it has none), strongly consistent.
    pub async fn epoch(&self, pk: &str) -> Result<u64, String> {
        let got = self.client.get_item().table_name(&self.table).key("pk", key(pk)).consistent_read(true).send().await.map_err(err)?;
        let item = got.item().ok_or_else(|| format!("item {pk} does not exist"))?;
        Ok(item.get("epoch").and_then(|v| v.as_n().ok()).and_then(|v| v.parse().ok()).unwrap_or(0))
    }

    /// Spec 03 D1: reserves `w` at `pk` for a request of epoch `e`, as `reserve`, but only if
    /// `pk`'s epoch is `e`. Hierarchical: a worker at its own sub-agent's ledger.
    pub async fn reserve_epoch(&self, pk: &str, w: Money, e: u64) -> Result<EpochReservation, String> {
        if w <= 0 {
            return Err(format!("ledger {pk}: worst case {w} must be > 0"));
        }
        let cond = format!("avail >= :w AND {}", epoch_is(e));
        let item = self.update_epoch(pk, "SET avail = avail - :w, reserved = reserved + :w", &cond, &[(":w", w)], e)?;
        match self.transact(vec![item]).await? {
            None => Ok(EpochReservation::Admitted),
            Some(_) => self.denied_or_stale(pk, e).await,
        }
    }

    /// Spec 03 D1: `reserve_keyed` for a request of epoch `e`, admitted only if the item
    /// `epoch_pk` (the sub-agent's own ledger item) is at epoch `e`. Central: `pk` is the root,
    /// `epoch_pk` the sub-agent. The reservation item records the epoch and `epoch_pk`.
    pub async fn reserve_keyed_epoch(&self, pk: &str, epoch_pk: &str, id: &str, w: Money, e: u64) -> Result<EpochReservation, String> {
        if w <= 0 {
            return Err(format!("ledger {pk}: worst case {w} must be > 0"));
        }
        let same = pk == epoch_pk;
        let cond = if same { format!("avail >= :w AND {}", epoch_is(e)) } else { "avail >= :w".to_string() };
        let ledger = if same {
            self.update_epoch(pk, "SET avail = avail - :w, reserved = reserved + :w", &cond, &[(":w", w)], e)?
        } else {
            self.update(pk, "SET avail = avail - :w, reserved = reserved + :w", &cond, &[(":w", w)])?
        };
        let res = Put::builder()
            .table_name(&self.table)
            .item("pk", key(&res_key(id)))
            .item("ledger", key(pk))
            .item("by", key(epoch_pk))
            .item("w", n(w))
            .item("epoch", n(e as Money))
            .condition_expression("attribute_not_exists(pk)")
            .build()
            .map_err(err)?;
        let mut items = vec![ledger, TransactWriteItem::builder().put(res).build(), self.absent(&tomb_key(id))?];
        if !same {
            let c = ConditionCheck::builder()
                .table_name(&self.table)
                .key("pk", key(epoch_pk))
                .condition_expression(epoch_is(e))
                .expression_attribute_values(":e", n(e as Money))
                .build()
                .map_err(err)?;
            items.push(TransactWriteItem::builder().condition_check(c).build());
        }
        match self.transact(items).await? {
            None => Ok(EpochReservation::Admitted),
            Some(c) if failed(&c, 1) => Err(format!("ledger {pk}: reservation id {id} is already open")),
            Some(c) if failed(&c, 3) => Ok(EpochReservation::StaleEpoch),
            Some(c) if failed(&c, 2) => Ok(EpochReservation::Denied),
            Some(c) if failed(&c, 0) => if same { self.denied_or_stale(pk, e).await } else { Ok(EpochReservation::Denied) },
            Some(c) => Err(format!("reserve {id} on {pk} cancelled, reasons {c:?}")),
        }
    }

    /// Spec 03 D1: `top_up`, but only into a receiver at epoch `e`, so the root never sends
    /// money to a revoked ledger (task A3's rule; a transaction leaves no money in flight).
    pub async fn top_up_epoch(&self, from: &str, to: &str, g: Money, token: &str, e: u64) -> Result<Option<TopUp>, String> {
        if g <= 0 || from == to {
            return Err(format!("top-up {from} → {to}: needs g > 0 and two ledgers, got g = {g}"));
        }
        let src = self.update(from, "SET avail = avail - :g", "avail >= :g", &[(":g", g)])?;
        let cond = format!("attribute_exists(pk) AND {}", epoch_is(e));
        let dst = self.update_epoch(to, "SET avail = avail + :g", &cond, &[(":g", g)], e)?;
        use aws_sdk_dynamodb::operation::transact_write_items::TransactWriteItemsError;
        let mut attempt = 0;
        loop {
            let out = self.client.transact_write_items().transact_items(src.clone()).transact_items(dst.clone()).client_request_token(token).send().await;
            match out {
                Ok(_) => return Ok(Some(TopUp::Granted)),
                Err(e2) => match e2.as_service_error() {
                    Some(TransactWriteItemsError::TransactionCanceledException(x)) => {
                        let codes: Vec<&str> = x.cancellation_reasons().iter().map(|r| r.code().unwrap_or("")).collect();
                        if attempt < CONFLICT_RETRIES && codes.contains(&"TransactionConflict") {
                            self.conflicts.fetch_add(1, Ordering::SeqCst);
                            conflict_backoff(attempt).await;
                            attempt += 1;
                            continue;
                        }
                        if codes.get(1) == Some(&"ConditionalCheckFailed") {
                            return Ok(None); // the receiver left epoch e: revoked
                        }
                        if codes.first() == Some(&"ConditionalCheckFailed") {
                            return Ok(Some(TopUp::SourceShort));
                        }
                        return Err(format!("top-up {from} → {to} cancelled, reasons {codes:?}"));
                    }
                    _ => return Err(err(e2)),
                },
            }
        }
    }

    /// Spec 03 D1: the parent revokes `child` at epoch `expected`. In one transaction, on the
    /// condition that the child is still at `expected` and holds the `avail` just read: the child
    /// moves to `expected + 1` with `avail = 0`, and the parent gets that `avail`. A balance that
    /// changed meanwhile is read again and retried; a child already past `expected` means an
    /// earlier send was applied, so a revocation sent twice moves the money once.
    pub async fn revoke(&self, child: &str, parent: &str, expected: u64) -> Result<Revoked, String> {
        for _ in 0..20 {
            let b = self.balance(child).await?;
            if self.epoch(child).await? != expected {
                return Ok(Revoked::AlreadyRevoked);
            }
            let next = (expected + 1) as Money;
            let cond = format!("avail = :a AND {}", epoch_is(expected));
            let c = Update::builder()
                .table_name(&self.table)
                .key("pk", key(child))
                .update_expression("SET epoch = :next, avail = :zero")
                .condition_expression(cond)
                .expression_attribute_values(":a", n(b.avail))
                .expression_attribute_values(":e", n(expected as Money))
                .expression_attribute_values(":next", n(next))
                .expression_attribute_values(":zero", n(0))
                .build()
                .map_err(err)?;
            let p = self.update(parent, "SET avail = avail + :a", "attribute_exists(pk)", &[(":a", b.avail)])?;
            match self.transact(vec![TransactWriteItem::builder().update(c).build(), p]).await? {
                None => return Ok(Revoked::Applied { returned: b.avail }),
                Some(codes) if failed(&codes, 0) => continue, // balance or epoch changed: read again
                Some(codes) => return Err(format!("revoke {child} cancelled, reasons {codes:?}")),
            }
        }
        Err(format!("revoke {child}: its balance kept changing"))
    }

    /// Spec 03 D1: the open reservations made under epoch item `epoch_pk` (`reserve_keyed_epoch`).
    pub async fn open_reservations(&self, epoch_pk: &str) -> Result<Vec<OpenReservation>, String> {
        let mut out = Vec::new();
        let mut start = None;
        loop {
            let page = self.client.scan().table_name(&self.table).consistent_read(true).set_exclusive_start_key(start).send().await.map_err(err)?;
            for item in page.items() {
                let pk = item.get("pk").and_then(|v| v.as_s().ok()).cloned().unwrap_or_default();
                let by = item.get("by").and_then(|v| v.as_s().ok());
                if let (Some(id), Some(by)) = (pk.strip_prefix("res#"), by)
                    && by == epoch_pk
                {
                    out.push(OpenReservation {
                        id: id.to_string(),
                        ledger: item.get("ledger").and_then(|v| v.as_s().ok()).cloned().unwrap_or_default(),
                        w: number(item, "w")?,
                        epoch: number(item, "epoch")? as u64,
                    });
                }
            }
            start = page.last_evaluated_key().cloned();
            if start.is_none() {
                break;
            }
        }
        Ok(out)
    }

    /// After a failed epoch-checked write on `pk`: stale if `pk` left epoch `e`, else denied.
    async fn denied_or_stale(&self, pk: &str, e: u64) -> Result<EpochReservation, String> {
        Ok(if self.epoch(pk).await? != e { EpochReservation::StaleEpoch } else { EpochReservation::Denied })
    }

    fn update_epoch(&self, pk: &str, expr: &str, cond: &str, values: &[(&str, Money)], e: u64) -> Result<TransactWriteItem, String> {
        let mut u = Update::builder().table_name(&self.table).key("pk", key(pk)).update_expression(expr).condition_expression(cond);
        for (name, v) in values {
            u = u.expression_attribute_values(*name, n(*v));
        }
        u = u.expression_attribute_values(":e", n(e as Money));
        Ok(TransactWriteItem::builder().update(u.build().map_err(err)?).build())
    }

    /// Whether an item with key `pk` exists (strongly consistent); for checks on `res#`/`tomb#`.
    pub async fn exists(&self, pk: &str) -> Result<bool, String> {
        let got = self.client.get_item().table_name(&self.table).key("pk", key(pk)).consistent_read(true).send().await.map_err(err)?;
        Ok(got.item().is_some())
    }

    fn update(&self, pk: &str, expr: &str, cond: &str, values: &[(&str, Money)]) -> Result<TransactWriteItem, String> {
        let mut u = Update::builder().table_name(&self.table).key("pk", key(pk)).update_expression(expr).condition_expression(cond);
        for (name, v) in values {
            u = u.expression_attribute_values(*name, n(*v));
        }
        Ok(TransactWriteItem::builder().update(u.build().map_err(err)?).build())
    }

    fn delete_res(&self, id: &str) -> Result<TransactWriteItem, String> {
        let d = Delete::builder()
            .table_name(&self.table)
            .key("pk", key(&res_key(id)))
            .condition_expression("attribute_exists(pk)")
            .build()
            .map_err(err)?;
        Ok(TransactWriteItem::builder().delete(d).build())
    }

    /// A condition check that item `pk` does not exist.
    fn absent(&self, pk: &str) -> Result<TransactWriteItem, String> {
        let c = ConditionCheck::builder()
            .table_name(&self.table)
            .key("pk", key(pk))
            .condition_expression("attribute_not_exists(pk)")
            .build()
            .map_err(err)?;
        Ok(TransactWriteItem::builder().condition_check(c).build())
    }

    /// Runs a transaction: `None` if it committed, or the cancellation reason code per item.
    /// A transaction that lost a race against another write on the same item is tried again.
    async fn transact(&self, items: Vec<TransactWriteItem>) -> Result<Option<Vec<String>>, String> {
        use aws_sdk_dynamodb::operation::transact_write_items::TransactWriteItemsError;
        let mut attempt = 0;
        loop {
            match self.client.transact_write_items().set_transact_items(Some(items.clone())).send().await {
                Ok(_) => return Ok(None),
                Err(e) => match e.as_service_error() {
                    Some(TransactWriteItemsError::TransactionCanceledException(x)) => {
                        let codes: Vec<String> = x.cancellation_reasons().iter().map(|r| r.code().unwrap_or("").to_string()).collect();
                        if attempt < CONFLICT_RETRIES && codes.iter().any(|c| c == "TransactionConflict") {
                            self.conflicts.fetch_add(1, Ordering::SeqCst);
                            conflict_backoff(attempt).await;
                            attempt += 1;
                            continue;
                        }
                        return Ok(Some(codes));
                    }
                    _ => return Err(err(e)),
                },
            }
        }
    }

    /// Every ledger in the table, strongly consistent, sorted by key.
    pub async fn all(&self) -> Result<Vec<(String, Balance)>, String> {
        let mut out = Vec::new();
        let mut start = None;
        loop {
            let page = self
                .client
                .scan()
                .table_name(&self.table)
                .consistent_read(true)
                .set_exclusive_start_key(start)
                .send()
                .await
                .map_err(err)?;
            for item in page.items() {
                let pk = item.get("pk").and_then(|v| v.as_s().ok()).ok_or("item without pk")?.clone();
                if !is_ledger(&pk) {
                    continue;
                }
                let b = balance_of(item).map_err(|e| format!("ledger {pk}: {e}"))?;
                out.push((pk, b));
            }
            start = page.last_evaluated_key().cloned();
            if start.is_none() {
                break;
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }
}
