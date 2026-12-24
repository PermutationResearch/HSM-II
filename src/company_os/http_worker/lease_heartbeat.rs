//! Renews a native worker's lease while it works, and tells it when to stop.

use super::*;

tokio::task_local! {
    /// The run this worker task executes, and whether it has begun to settle it.
    pub(super) static NATIVE_WORKER_SETTLING: (Uuid, std::sync::Arc<std::sync::atomic::AtomicBool>);
}

/// A lost lease is a hard authority boundary: the worker may still finish a
/// local computation, but its receipts and terminal state are fenced out.  The
/// task owns this monitor, so dropping it aborts the background heartbeat on
/// every early-return path.
pub(super) struct NativeWorkerLeaseHeartbeat {
    pub(super) lost: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Set by `settle_native_worker_run`. A settled run has no lease to renew,
    /// so from then on a failed renewal says nothing about the worker.
    pub(super) settling: std::sync::Arc<std::sync::atomic::AtomicBool>,
    #[cfg(test)]
    pub(super) lost_tx: tokio::sync::watch::Sender<bool>,
    pub(super) lost_rx: tokio::sync::watch::Receiver<bool>,
    /// Set once the heartbeat has observed `agent_runs.cancel_requested_at`.
    /// The heartbeat keeps renewing after this so the cancelled settlement
    /// still holds a valid lease.
    pub(super) cancel_requested_rx: tokio::sync::watch::Receiver<bool>,
    pub(super) handle: Option<tokio::task::JoinHandle<()>>,
}

impl NativeWorkerLeaseHeartbeat {
    pub(super) fn spawn(
        pool: PgPool,
        task_id: Uuid,
        company_id: Uuid,
        identity: NativeWorkerDispatchIdentity,
    ) -> Self {
        let lost = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let lost_bg = lost.clone();
        let (lost_tx, lost_rx) = tokio::sync::watch::channel(false);
        let lost_tx_bg = lost_tx.clone();
        let (cancel_requested_tx, cancel_requested_rx) = tokio::sync::watch::channel(false);
        let handle = tokio::spawn(async move {
            let mut interval = tokio::time::interval(NATIVE_WORKER_LEASE_HEARTBEAT_INTERVAL);
            interval.tick().await;
            loop {
                match renew_native_worker_lease(&pool, task_id, company_id, identity).await {
                    Ok(cancel_requested) => {
                        if cancel_requested && !*cancel_requested_tx.borrow() {
                            tracing::warn!(
                                target: "hsm_worker_receipts",
                                %task_id,
                                %company_id,
                                run_id = %identity.run_id,
                                dispatch_generation = %identity.dispatch_generation,
                                "native worker lease heartbeat observed a durable cancel request"
                            );
                            let _ = cancel_requested_tx.send(true);
                        }
                    }
                    Err(error) => {
                        lost_bg.store(true, std::sync::atomic::Ordering::Release);
                        let _ = lost_tx_bg.send(true);
                        tracing::warn!(
                            target: "hsm_worker_receipts",
                            %task_id,
                            %company_id,
                            run_id = %identity.run_id,
                            dispatch_generation = %identity.dispatch_generation,
                            %error,
                            "native worker lease heartbeat lost authority"
                        );
                        return;
                    }
                }
                interval.tick().await;
            }
        });
        Self {
            lost,
            settling: Default::default(),
            #[cfg(test)]
            lost_tx,
            lost_rx,
            cancel_requested_rx,
            handle: Some(handle),
        }
    }

    /// Resolves once the heartbeat has seen a durable cancel request. Never
    /// resolves if the heartbeat dies first; lease loss is the other branch.
    pub(super) async fn cancel_requested(&self) {
        let mut rx = self.cancel_requested_rx.clone();
        while !*rx.borrow_and_update() {
            if rx.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    }

    pub(super) fn lost_flag(&self) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
        self.lost.clone()
    }

    /// Resolves once the lease is lost, unless the worker is already settling
    /// its run. Dropping it there would skip the cleanup after the terminal
    /// receipt; settlement checks the lease itself and stops the worker.
    pub(super) async fn cancelled(&self) {
        let mut lost_rx = self.lost_rx.clone();
        while !*lost_rx.borrow_and_update() {
            if lost_rx.changed().await.is_err() {
                break;
            }
        }
        if self.settling.load(std::sync::atomic::Ordering::Acquire) {
            std::future::pending::<()>().await;
        }
    }

    #[cfg(test)]
    pub(super) fn signal_loss_for_test(&self) {
        self.lost.store(true, std::sync::atomic::Ordering::Release);
        let _ = self.lost_tx.send(true);
    }

    pub(super) async fn shutdown(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.abort();
            match handle.await {
                Ok(()) => {}
                Err(error) if error.is_cancelled() => {}
                Err(error) => {
                    tracing::warn!(%error, "native worker lease heartbeat join failed");
                }
            }
        }
    }
}

impl Drop for NativeWorkerLeaseHeartbeat {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.abort();
        }
    }
}
