use belief_audit::{timestamp_now, CommercialItem, Event, HistoryItem, Ledger, Record, Scope};
use serde_json::{json, Value};

fn scope() -> Scope {
    Scope {
        company_id: "founder".into(),
        workflow_id: "reconciliation".into(),
        workflow_version: "v1".into(),
        customer_id: "acme".into(),
    }
}
fn history(id: &str) -> HistoryItem {
    serde_json::from_value(json!({"source_type":"sales_call","source_id":id,"evidence_ref":format!("call:{id}#00:42"),"occurred_at":"2026-11-01T00:00:00Z","dimension":"urgency","claim":"Customer needs this this month","excerpt":"This is urgent.","signal":"statement","stance":"supports"})).unwrap()
}
fn commercial(id: &str) -> CommercialItem {
    serde_json::from_value(json!({"source_id":id,"evidence_ref":format!("invoice:{id}"),"occurred_at":"2026-11-01T00:00:00Z","kind":"paid_pilot_accepted","source_authority":"payment_receipt","confidence":"verified"})).unwrap()
}
fn dimension(result: &Value, name: &str) -> Value {
    result["audit"]["beliefs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["dimension"] == name)
        .unwrap()
        .clone()
}

#[test]
fn reopens_durable_log_and_reimports_original_receipt() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history.sqlite3");
    let (receipt, before, cutoff) = {
        let mut log = Ledger::open(&path).unwrap();
        let receipt = log.import_history(&scope(), &[history("one")]).unwrap();
        let cutoff = timestamp_now();
        let before = log.read(&scope(), &cutoff).unwrap();
        (receipt, before, cutoff)
    };
    let mut log = Ledger::open(path).unwrap();
    assert_eq!(log.read(&scope(), &cutoff).unwrap(), before);
    assert_eq!(
        log.import_history(&scope(), &[history("one")]).unwrap(),
        receipt
    );
}

#[test]
fn source_conflict_rolls_back_entire_batch() {
    let mut log = Ledger::in_memory().unwrap();
    let original = history("one");
    log.import_history(&scope(), std::slice::from_ref(&original))
        .unwrap();
    let changed = HistoryItem {
        excerpt: "Changed source content".into(),
        ..original
    };
    let refusal = log
        .import_history(&scope(), &[history("new"), changed])
        .unwrap_err();
    assert_eq!(refusal.status(), 409);
    assert_eq!(
        log.export_records().unwrap().len(),
        1,
        "new row in refused batch must roll back"
    );
}

#[test]
fn late_arrivals_and_later_corrections_cannot_rewrite_past_cutoff() {
    let mut log = Ledger::in_memory().unwrap();
    let cutoff = timestamp_now();
    let empty = log.read(&scope(), &cutoff).unwrap();
    let original = log
        .import_history(
            &scope(),
            &[HistoryItem {
                signal: "dated_next_step".into(),
                ..history("one")
            }],
        )
        .unwrap()
        .remove(0);
    assert_eq!(log.read(&scope(), &cutoff).unwrap(), empty);
    let cutoff = timestamp_now();
    let before = log.read(&scope(), &cutoff).unwrap();
    log.import_history(
        &scope(),
        &[HistoryItem {
            stance: "opposes".into(),
            supersedes_id: Some(original.id.clone()),
            ..history("corrected")
        }],
    )
    .unwrap();
    assert_eq!(log.read(&scope(), &cutoff).unwrap(), before);
    let after = log.read(&scope(), &timestamp_now()).unwrap();
    assert_eq!(
        after["audit"]["superseded_receipt_ids"],
        json!([original.id])
    );
    assert_eq!(after["audit"]["receipts"].as_array().unwrap().len(), 2);
    assert_eq!(
        dimension(&after, "urgency")["claims"][0]["supporting_receipt_ids"],
        json!([])
    );
}

#[test]
fn contradiction_cites_both_sides_without_merging_hypotheses() {
    let mut log = Ledger::in_memory().unwrap();
    let receipts = log
        .import_history(
            &scope(),
            &[
                history("yes"),
                HistoryItem {
                    stance: "opposes".into(),
                    signal: "renewal_lapsed".into(),
                    ..history("no")
                },
                HistoryItem {
                    claim: "Other hypothesis".into(),
                    signal: "dated_next_step".into(),
                    ..history("other")
                },
            ],
        )
        .unwrap();
    let result = log.read(&scope(), &timestamp_now()).unwrap();
    let d = dimension(&result, "urgency");
    assert_eq!(d["state"], "Contradicted");
    let claim = d["claims"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["claim"] == "Customer needs this this month")
        .cloned();
    // Explicit text is the public hypothesis identity, independent of private grouping.
    let claim = claim.expect("the exact original hypothesis remains present");
    assert_eq!(claim["supporting_receipt_ids"], json!([receipts[0].id]));
    assert_eq!(claim["opposing_receipt_ids"], json!([receipts[1].id]));
}

#[test]
fn praise_promises_and_engagement_never_become_payment_authority() {
    let mut log = Ledger::in_memory().unwrap();
    for signal in ["statement", "compliment", "second_call_booked"] {
        let item = HistoryItem {
            signal: signal.into(),
            claim: signal.into(),
            excerpt: "Paid! Signed! I will pay! Urgent!".into(),
            ..history(signal)
        };
        log.import_history(&scope(), &[item]).unwrap();
    }
    let result = log.read(&scope(), &timestamp_now()).unwrap();
    assert!(dimension(&result, "urgency")["claims"]
        .as_array()
        .unwrap()
        .iter()
        .all(|c| c["state"] == "Assumed"));
    assert_eq!(result["audit"]["willingness_to_pay"]["status"], "unknown");
}

#[test]
fn commercial_claim_is_narrow_and_equal_times_follow_append_order() {
    let mut log = Ledger::in_memory().unwrap();
    log.import_history(
        &scope(),
        &[HistoryItem {
            dimension: "willingness_to_pay".into(),
            claim: "Customer will pay a million".into(),
            ..history("million")
        }],
    )
    .unwrap();
    let receipts = log
        .import_commercial(
            &scope(),
            &[
                commercial("paid"),
                CommercialItem {
                    kind: "explicit_rejection".into(),
                    source_authority: "customer_rejection".into(),
                    ..commercial("rejected")
                },
            ],
        )
        .unwrap();
    let result = log.read(&scope(), &timestamp_now()).unwrap();
    assert_eq!(result["audit"]["willingness_to_pay"]["status"], "rejected");
    assert_eq!(
        result["audit"]["willingness_to_pay"]["latest_qualifying_event_id"],
        receipts[1].id
    );
    let d = dimension(&result, "willingness_to_pay");
    assert_eq!(d["state"], "Contradicted");
    assert_eq!(
        d["claims"][0]["state"], "Assumed",
        "a paid pilot cannot prove an arbitrary price"
    );
}

#[test]
fn low_confidence_and_model_claims_are_excluded() {
    let mut log = Ledger::in_memory().unwrap();
    log.import_commercial(
        &scope(),
        &[
            CommercialItem {
                confidence: "low".into(),
                ..commercial("low")
            },
            CommercialItem {
                source_authority: "llm_claim".into(),
                ..commercial("model")
            },
        ],
    )
    .unwrap();
    let result = log.read(&scope(), &timestamp_now()).unwrap();
    assert_eq!(result["audit"]["willingness_to_pay"]["status"], "unknown");
    assert_eq!(
        result["audit"]["willingness_to_pay"]["excluded_event_ids"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn corrections_preserve_scope_kind_claim_and_single_lineage() {
    let mut log = Ledger::in_memory().unwrap();
    let first = log
        .import_history(&scope(), &[history("one")])
        .unwrap()
        .remove(0);
    let corrected = HistoryItem {
        supersedes_id: Some(first.id.clone()),
        ..history("correction")
    };
    let foreign = Scope {
        customer_id: "foreign".into(),
        ..scope()
    };
    assert!(log
        .import_history(&foreign, std::slice::from_ref(&corrected))
        .is_err());
    assert!(log
        .import_history(
            &scope(),
            &[HistoryItem {
                claim: "Different".into(),
                ..corrected.clone()
            }]
        )
        .is_err());
    assert!(log
        .import_commercial(
            &scope(),
            &[CommercialItem {
                supersedes_id: Some(first.id),
                ..commercial("wrong-kind")
            }]
        )
        .is_err());
    log.import_history(&scope(), std::slice::from_ref(&corrected))
        .unwrap();
    assert!(log
        .import_history(
            &scope(),
            &[HistoryItem {
                source_id: "fork".into(),
                ..corrected
            }]
        )
        .is_err());
}

#[test]
fn foreign_scope_is_empty_and_digest_is_scope_bound() {
    let mut log = Ledger::in_memory().unwrap();
    log.import_history(&scope(), &[history("one")]).unwrap();
    let cutoff = timestamp_now();
    let before = log.read(&scope(), &cutoff).unwrap();
    let other = log
        .read(
            &Scope {
                company_id: "other".into(),
                ..scope()
            },
            &cutoff,
        )
        .unwrap();
    assert_eq!(other["audit"]["receipts"], json!([]));
    assert_eq!(other["audit"]["beliefs"].as_array().unwrap().len(), 5);
    assert_ne!(
        before["audit"]["input_digest"],
        other["audit"]["input_digest"]
    );
}

#[test]
fn python_v2_archive_has_identical_receipts_and_every_replay_digest() {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/python-v2.json")).unwrap();
    let archive: Vec<Record> = serde_json::from_value(fixture["archive"].clone()).unwrap();
    let scope: Scope = serde_json::from_value(fixture["scope"].clone()).unwrap();
    let mut log = Ledger::in_memory().unwrap();
    assert_eq!(log.restore_records(&archive).unwrap(), 4);
    assert_eq!(log.restore_records(&archive).unwrap(), 0);
    assert_eq!(
        serde_json::to_value(log.export_records().unwrap()).unwrap(),
        fixture["archive"]
    );
    for expected in fixture["audits"].as_array().unwrap() {
        assert_eq!(
            log.read(&scope, expected["audit"]["as_of"].as_str().unwrap())
                .unwrap(),
            *expected,
            "Rust must preserve Python v2 replay exactly, including canonical Unicode hashes"
        );
    }
}

#[test]
fn existing_v2_log_reopens_and_corrupt_archives_are_atomic() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("python.sqlite3");
    let fixture: Value = serde_json::from_str(include_str!("fixtures/python-v2.json")).unwrap();
    let archive: Vec<Record> = serde_json::from_value(fixture["archive"].clone()).unwrap();
    {
        let mut log = Ledger::open(&path).unwrap();
        log.restore_records(&archive).unwrap();
    }
    let mut log = Ledger::open(&path).unwrap();
    let mut broken = archive.clone();
    broken[0].content_digest = "sha256:wrong".into();
    assert!(log.restore_records(&broken).is_err());
    assert_eq!(log.export_records().unwrap(), archive);
    drop(log);
    let connection = rusqlite::Connection::open(path).unwrap();
    // The append-only trigger is a storage contract, even for direct SQL callers.
    assert!(connection.execute("DELETE FROM evidence", []).is_err());
    assert!(connection
        .execute("UPDATE evidence SET kind='history'", [])
        .is_err());
    assert_eq!(
        connection
            .query_row("SELECT count(*) FROM evidence", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        4
    );
}

#[test]
fn timezone_normalization_and_invalid_inputs() {
    let mut log = Ledger::in_memory().unwrap();
    let record = log
        .import_history(
            &scope(),
            &[HistoryItem {
                occurred_at: "2026-11-01T01:00:00+01:00".into(),
                ..history("one")
            }],
        )
        .unwrap()
        .remove(0);
    assert_eq!(
        match record.event {
            Event::History(item) => item.occurred_at,
            _ => panic!("history import must produce history"),
        },
        "2026-11-01T00:00:00.000000Z"
    );
    assert!(log.read(&scope(), "2999-01-01T00:00:00Z").is_err());
    assert!(log.read(&scope(), "2026-11-01").is_err());
    assert!(log
        .import_history(
            &scope(),
            &[HistoryItem {
                signal: "budget_owner_introduced".into(),
                ..history("bad")
            }]
        )
        .is_err());
}
