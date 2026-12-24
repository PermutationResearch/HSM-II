use super::*;

#[tokio::test]
async fn native_lease_loss_signal_preempts_and_drops_the_active_worker_future() {
    struct DropProbe(Arc<AtomicBool>);
    impl Drop for DropProbe {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    let lost = Arc::new(AtomicBool::new(false));
    let (lost_tx, lost_rx) = tokio::sync::watch::channel(false);
    let (_cancel_requested_tx, cancel_requested_rx) = tokio::sync::watch::channel(false);
    let mut heartbeat = NativeWorkerLeaseHeartbeat {
        lost,
        settling: Default::default(),
        lost_tx,
        lost_rx,
        cancel_requested_rx,
        handle: Some(tokio::spawn(std::future::pending())),
    };
    let dropped = Arc::new(AtomicBool::new(false));
    let work_dropped = dropped.clone();
    let probe = DropProbe(work_dropped);
    let mut work = Box::pin(async move {
        let _probe = probe;
        std::future::pending::<()>().await;
    });
    heartbeat.signal_loss_for_test();
    tokio::select! {
        _ = heartbeat.cancelled() => {}
        _ = &mut work => panic!("pending worker unexpectedly completed"),
    }
    drop(work);
    assert!(dropped.load(Ordering::SeqCst));
    heartbeat.shutdown().await;
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_failed_renewal_after_settlement_does_not_stop_the_cleanup(pool: PgPool) {
    let (company_id, task_id) = seed_native_receipt_task(&pool, "native-renewal-race").await;
    let identity = NativeWorkerDispatchIdentity::new();
    begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        "hsm_native_worker",
        super::super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("begin native dispatch");

    // The second worker settles somebody else's run, as a parent does for a
    // child it failed to start. It must still stop when its own lease is lost.
    for (own_run, finishes) in [(identity.run_id, true), (Uuid::new_v4(), false)] {
        let heartbeat =
            NativeWorkerLeaseHeartbeat::spawn(pool.clone(), task_id, company_id, identity);
        let work = NATIVE_WORKER_SETTLING.scope((own_run, heartbeat.settling.clone()), async {
            settle_native_worker_run(
                &pool,
                task_id,
                company_id,
                identity,
                "worker-test",
                NativeWorkerTerminal::error("hsm_native_worker", Some("expected failure")),
            )
            .await
            .expect("settle the run");
            renew_native_worker_lease(&pool, task_id, company_id, identity)
                .await
                .expect_err("a settled run has no lease to renew");
            heartbeat.signal_loss_for_test();
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        });
        let finished = tokio::select! {
            _ = heartbeat.cancelled() => false,
            _ = work => true,
        };
        assert_eq!(finished, finishes);
    }
}
