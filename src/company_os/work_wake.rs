//! Transactional wake delivery for supervised background loops.
//!
//! Every Company OS background loop was a fixed-interval poll: `wait_poller`
//! every 15s, `daemon_scheduler` every 60s, `replanner` and `bead_correlation`
//! every 120s. The work those loops consume is inserted by a transaction that
//! already knows it produced work, so the latency was pure waste — a run parked
//! on a sensor waited an average of 7.5s past the moment its condition became
//! satisfiable, for no reason other than that nobody told the poller.
//!
//! This module is the telling. A producer calls [`wake_in_tx`] in the same
//! transaction as its insert; a single [`PgListener`] task translates the
//! resulting `NOTIFY` into [`super::worker_supervisor::wake`], and the loop's
//! [`super::worker_supervisor::wait_for_work`] returns immediately instead of
//! sleeping out its interval.
//!
//! # Why the poll interval stays
//!
//! `NOTIFY` is not a queue. PostgreSQL delivers it to sessions that are
//! listening *at that moment* and drops it otherwise, and `PgListener`'s own
//! documentation is explicit that notifications arriving while its connection
//! was down "will not be returned" even though it re-subscribes on reconnect.
//! So a producer can commit, a network blip can eat the signal, and no
//! retransmission exists to recover it.
//!
//! The interval each loop already had is therefore retained as a backstop and
//! demoted, not deleted. It converts a lost wake from a stalled queue into
//! ordinary added latency. Two consequences worth stating plainly:
//!
//! - **Correctness never depends on a wake arriving.** Every loop must still be
//!   a level-triggered sweep that finds all due work, exactly as it was when the
//!   only thing that ran it was a timer. A wake says "look now", never "here is
//!   what changed".
//! - **Lengthening the intervals is a separate change.** Doing it in the same
//!   commit that introduces wakes would mean a broken wake path shows up as a
//!   latency regression with no way to attribute it. The intervals move only
//!   after `wakes_by_notify` proves the path carries traffic in production.
//!
//! # Why in-transaction
//!
//! `pg_notify()` executed inside a transaction is queued and delivered **on
//! commit**, and discarded on rollback. That is the property that makes this
//! safe to call next to the insert: a producer cannot wake a consumer for work
//! that never became visible, and cannot commit work without waking. A wake
//! sent from a separate connection after the commit would have both failure
//! modes — a wake for rolled-back work, and a window where committed work has
//! no wake because the process died between the two statements.
//!
//! PostgreSQL also collapses duplicate `(channel, payload)` notifications
//! raised within one transaction, so the empty payload used here gives a batch
//! insert free coalescing: a transaction that produces 500 rows sends one
//! signal.

use sqlx::{PgPool, Postgres, Transaction};

/// A background loop that can be woken.
///
/// Constructed only from the constants below so a typo cannot produce a wake
/// that names a channel nothing listens on — the failure mode that would look
/// exactly like a healthy system running at backstop latency.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WakeTarget {
    worker: &'static str,
}

impl WakeTarget {
    const fn new(worker: &'static str) -> Self {
        Self { worker }
    }

    /// The supervisor name this target wakes. Matches the string the loop
    /// registers with [`super::worker_supervisor::spawn_supervised_loop`], so
    /// the health projection and the wake path cannot drift apart.
    #[must_use]
    pub const fn worker(self) -> &'static str {
        self.worker
    }

    /// The PostgreSQL channel carrying this target's wakes.
    ///
    /// `LISTEN` quotes the name, and `pg_notify` takes it as literal text, so
    /// both sides match on the exact lowercase string produced here.
    #[must_use]
    pub fn channel(self) -> String {
        format!("hsm_wake_{}", self.worker.replace('-', "_"))
    }
}

/// Sensor conditions became due, or a run parked on one.
pub const WAIT_POLLER: WakeTarget = WakeTarget::new("wait_poller");
/// A run reached a state the replanner should reconsider the goal graph against.
pub const REPLANNER: WakeTarget = WakeTarget::new("replanner");
/// A bead projection or outbox row needs reconciling.
///
/// The name is the reconciler's *supervisor* name, hyphens and all, not the
/// module's. They differ here, and a target that guessed the module name would
/// publish onto a channel no loop listens on — visible only as a system that
/// never left backstop latency.
pub const BEAD_CORRELATION: WakeTarget = WakeTarget::new("bead-correlation-reconciler");

/// A daemon was installed whose next occurrence may already be due.
///
/// Not used to drive the schedule itself — cron resolves to the minute, and the
/// scheduler's 60s interval already matches that. This exists so installing a
/// daemon does not wait out a period before its first fire.
pub const DAEMON_SCHEDULER: WakeTarget = WakeTarget::new("daemon_scheduler");
/// A detached result became durable and may resume an idle AgentChat thread.
pub const AGENT_CHAT: WakeTarget = WakeTarget::new("agent_chat_completion");

/// Every target the listener subscribes to.
///
/// A target absent from this list is never listened on, so its wakes are sent
/// into a channel with no subscriber and silently discarded. Keeping the list
/// exhaustive is what makes [`wake_in_tx`] honest.
pub const ALL: &[WakeTarget] = &[
    WAIT_POLLER,
    REPLANNER,
    BEAD_CORRELATION,
    DAEMON_SCHEDULER,
    AGENT_CHAT,
];

/// Publish a wake that becomes visible when the caller's transaction commits.
///
/// Call this next to the insert that produced the work, inside the same
/// transaction. On rollback the wake is discarded with everything else.
///
/// # Errors
///
/// Propagates the `pg_notify` failure. A caller that treats a wake as
/// best-effort should log and continue rather than abort its transaction: the
/// backstop interval already covers a missing wake, so failing the producer's
/// write because the optimization failed would trade a latency problem for a
/// correctness one.
pub async fn wake_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    target: WakeTarget,
) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_notify($1, '')")
        .bind(target.channel())
        .execute(&mut **tx)
        .await
        .map(|_| ())
}

fn wake_listener_enabled() -> bool {
    std::env::var("HSM_WORK_WAKE")
        .map(|v| v.trim() != "0")
        .unwrap_or(true)
}

/// Run the single process-wide wake listener.
///
/// Holds one pooled connection for its lifetime — `LISTEN` is connection-state,
/// so there is no way to share it — which is why this is one listener fanning
/// out to every loop rather than one per loop.
///
/// Disabled with `HSM_WORK_WAKE=0`, which returns every loop to pure backstop
/// polling. That is a supported degraded mode, not an outage.
pub fn start_wake_listener(pool: PgPool) -> Option<tokio::task::JoinHandle<()>> {
    if !wake_listener_enabled() {
        tracing::info!(
            target: "hsm_work_wake",
            "work wake listener disabled via HSM_WORK_WAKE=0; loops run on their backstop intervals"
        );
        return None;
    }
    super::worker_supervisor::configure_supervision(
        "work_wake_listener",
        super::worker_supervisor::SupervisionPolicy::event_driven(),
    );
    Some(super::worker_supervisor::spawn_supervised_loop(
        "work_wake_listener",
        move || {
            let pool = pool.clone();
            async move {
                if let Err(error) = listen_forever(&pool).await {
                    super::worker_supervisor::tick_failed("work_wake_listener", &error);
                    tracing::warn!(target: "hsm_work_wake", "wake listener stopped: {error}");
                }
            }
        },
    ))
}

/// Subscribe and fan notifications out until the connection cannot be rebuilt.
///
/// Returning hands control back to the supervisor, which restarts this with
/// backoff — the loops keep ticking on their backstops in the meantime.
async fn listen_forever(pool: &PgPool) -> Result<(), String> {
    let mut listener = sqlx::postgres::PgListener::connect_with(pool)
        .await
        .map_err(|error| format!("wake listener could not connect: {error}"))?;
    let channels: Vec<String> = ALL.iter().map(|target| target.channel()).collect();
    listener
        .listen_all(channels.iter().map(String::as_str))
        .await
        .map_err(|error| format!("wake listener could not subscribe: {error}"))?;

    // A reconnect loses every notification sent while the socket was down, so
    // treat the gap itself as a wake for all targets rather than trusting that
    // nothing was produced during it. This is why the loop uses `try_recv`
    // (which surfaces the reconnect as `Ok(None)`) instead of `recv`, which
    // reconnects transparently and gives no opportunity to catch up.
    wake_all("subscribed");
    super::worker_supervisor::heartbeat("work_wake_listener");

    loop {
        match listener.try_recv().await {
            Ok(Some(notification)) => {
                super::worker_supervisor::heartbeat("work_wake_listener");
                let channel = notification.channel();
                match ALL.iter().find(|target| target.channel() == channel) {
                    Some(target) => super::worker_supervisor::wake(target.worker()),
                    // Only reachable if something LISTENed outside `ALL`.
                    // Logged rather than ignored: a wake nobody routes is
                    // indistinguishable from a healthy idle loop.
                    None => tracing::warn!(
                        target: "hsm_work_wake",
                        channel,
                        "wake arrived on an unrouted channel"
                    ),
                }
            }
            Ok(None) => wake_all("reconnected"),
            Err(error) => return Err(format!("wake listener receive failed: {error}")),
        }
    }
}

fn wake_all(reason: &'static str) {
    for target in ALL {
        super::worker_supervisor::wake(target.worker());
    }
    tracing::debug!(
        target: "hsm_work_wake",
        reason,
        targets = ALL.len(),
        "woke every target to cover notifications lost outside a subscription"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// Channel names are what the two halves agree on. A target whose channel
    /// collided with another's would route one loop's work to the other.
    #[test]
    fn every_target_has_a_distinct_prefixed_channel() {
        let channels: BTreeSet<String> = ALL.iter().map(|target| target.channel()).collect();
        assert_eq!(channels.len(), ALL.len());
        assert!(channels.iter().all(|c| c.starts_with("hsm_wake_")));
    }

    /// `NAMEDATALEN` truncates identifiers at 63 bytes. Two targets whose names
    /// only differed past that point would silently share a channel.
    #[test]
    fn channel_names_fit_within_the_postgres_identifier_limit() {
        for target in ALL {
            let channel = target.channel();
            assert!(
                channel.len() < 64,
                "{channel} exceeds NAMEDATALEN and would be truncated"
            );
        }
    }

    /// The channel is derived from the supervisor name, so a loop that renames
    /// itself without updating its target stops receiving wakes while still
    /// reporting health under the old name.
    #[test]
    fn channels_are_derived_from_the_supervisor_worker_name() {
        assert_eq!(WAIT_POLLER.worker(), "wait_poller");
        assert_eq!(WAIT_POLLER.channel(), "hsm_wake_wait_poller");
    }
}
