#![cfg(feature = "ingest")]

use belief_audit::ingest::{
    load_documents, Archive, Candidate, Extractor, FileOptions, Hypotheses, RawDocument,
    RuleExtractor,
};
use belief_audit::{timestamp_now, Error, Ledger, Result, Scope};
use serde_json::json;
use std::cell::Cell;

fn scope() -> Scope {
    Scope {
        company_id: "founder".into(),
        workflow_id: "reconciliation".into(),
        workflow_version: "v1".into(),
        customer_id: "acme".into(),
    }
}
fn document(id: &str, text: &str) -> RawDocument {
    RawDocument {
        source_type: "email".into(),
        source_id: id.into(),
        evidence_ref: format!("mail:{id}"),
        occurred_at: "2026-11-01T00:00:00Z".into(),
        text: text.into(),
        metadata: json!({}),
    }
}

#[test]
fn raw_import_automatically_builds_five_grounded_assumptions_without_commercial_authority() {
    let mut log = Ledger::in_memory().unwrap();
    let source=document("one","We keep finding errors every week. This is urgent. I own the budget. We currently use Excel. We would pay for a replacement.");
    let result = log
        .ingest_documents(
            &scope(),
            std::slice::from_ref(&source),
            &Hypotheses::default(),
            &RuleExtractor,
        )
        .unwrap();
    assert_eq!(result.sources.len(), 1);
    assert_eq!(result.evidence.len(), 5);
    for receipt in &result.evidence {
        let belief_audit::Event::History(item) = &receipt.event else {
            panic!("raw text must never produce commercial authority")
        };
        assert!(source.text.contains(&item.excerpt));
        assert_eq!(item.signal, "statement");
        assert!(item.evidence_ref.starts_with("belief-audit:source:raw_"));
    }
    let audit = log.read(&scope(), &timestamp_now()).unwrap();
    assert!(audit["audit"]["beliefs"]
        .as_array()
        .unwrap()
        .iter()
        .all(|d| d["state"] == "Assumed"));
    assert_eq!(audit["audit"]["willingness_to_pay"]["status"], "unknown");
    assert!(audit["audit"]["evidence_authority"]
        .as_str()
        .unwrap()
        .contains("automatically extracted"));
}

#[test]
fn repeated_source_extraction_is_cached_without_rerunning_a_model() {
    struct Counting(Cell<usize>);
    impl Extractor for Counting {
        fn name(&self) -> &str {
            "external-model.v1"
        }
        fn extract(&self, document: &RawDocument, _: &Hypotheses) -> Result<Vec<Candidate>> {
            self.0.set(self.0.get() + 1);
            Ok(vec![Candidate {
                dimension: "urgency".into(),
                stance: "supports".into(),
                quote: document.text.clone(),
                compliment: false,
                reason: "external proposal".into(),
            }])
        }
    }
    let extractor = Counting(Cell::new(0));
    let mut log = Ledger::in_memory().unwrap();
    let docs = [document("one", "This is urgent.")];
    let first = log
        .ingest_documents(&scope(), &docs, &Hypotheses::default(), &extractor)
        .unwrap();
    let cutoff = timestamp_now();
    let before = log.read(&scope(), &cutoff).unwrap();
    let replay = log
        .ingest_documents(&scope(), &docs, &Hypotheses::default(), &extractor)
        .unwrap();
    assert_eq!(extractor.0.get(), 1);
    assert_eq!(first.sources, replay.sources);
    assert_eq!(first.extractions, replay.extractions);
    assert_eq!(first.evidence, replay.evidence);
    assert_eq!(log.read(&scope(), &cutoff).unwrap(), before);
}

#[test]
fn model_outage_keeps_raw_sources_for_retry_without_inventing_claims() {
    struct Down;
    impl Extractor for Down {
        fn name(&self) -> &str {
            "down.v1"
        }
        fn extract(&self, _: &RawDocument, _: &Hypotheses) -> Result<Vec<Candidate>> {
            Err(Error::invalid("provider unavailable"))
        }
    }
    let mut log = Ledger::in_memory().unwrap();
    let docs = [document("one", "This is urgent.")];
    assert!(log
        .ingest_documents(&scope(), &docs, &Hypotheses::default(), &Down)
        .is_err());
    assert_eq!(log.source_receipts(&scope()).unwrap().len(), 1);
    assert!(log.export_records().unwrap().is_empty());
    let retried = log
        .ingest_documents(&scope(), &docs, &Hypotheses::default(), &RuleExtractor)
        .unwrap();
    assert_eq!(retried.evidence.len(), 1);
}

#[test]
fn invented_model_quotes_are_rejected_while_original_source_remains() {
    struct Fiction;
    impl Extractor for Fiction {
        fn name(&self) -> &str {
            "fiction.v1"
        }
        fn extract(&self, _: &RawDocument, _: &Hypotheses) -> Result<Vec<Candidate>> {
            Ok(vec![Candidate {
                dimension: "willingness_to_pay".into(),
                stance: "supports".into(),
                quote: "I paid a million dollars.".into(),
                compliment: false,
                reason: String::new(),
            }])
        }
    }
    let mut log = Ledger::in_memory().unwrap();
    assert!(log
        .ingest_documents(
            &scope(),
            &[document("one", "Great idea!")],
            &Hypotheses::default(),
            &Fiction
        )
        .is_err());
    assert_eq!(log.source_receipts(&scope()).unwrap().len(), 1);
    assert!(log.export_records().unwrap().is_empty());
}

#[test]
fn automatic_conflicting_quotes_cite_both_raw_source_receipts() {
    let mut log = Ledger::in_memory().unwrap();
    let first = log
        .ingest_documents(
            &scope(),
            &[document("one", "This is urgent.")],
            &Hypotheses::default(),
            &RuleExtractor,
        )
        .unwrap();
    let cutoff = timestamp_now();
    let before = log.read(&scope(), &cutoff).unwrap();
    let second = log
        .ingest_documents(
            &scope(),
            &[document("two", "This is not urgent.")],
            &Hypotheses::default(),
            &RuleExtractor,
        )
        .unwrap();
    assert_eq!(log.read(&scope(), &cutoff).unwrap(), before);
    let result = log.read(&scope(), &timestamp_now()).unwrap();
    let d = result["audit"]["beliefs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["dimension"] == "urgency")
        .unwrap();
    assert_eq!(d["state"], "Contradicted");
    assert_eq!(
        d["claims"][0]["supporting_receipt_ids"],
        json!([first.evidence[0].id])
    );
    assert_eq!(
        d["claims"][0]["opposing_receipt_ids"],
        json!([second.evidence[0].id])
    );
}

#[test]
fn recovery_bundle_preserves_raw_text_quotes_models_and_replay() {
    let mut log = Ledger::in_memory().unwrap();
    log.ingest_documents(
        &scope(),
        &[document("one", "This is urgent. We use Excel.")],
        &Hypotheses::default(),
        &RuleExtractor,
    )
    .unwrap();
    let cutoff = timestamp_now();
    let before = log.read(&scope(), &cutoff).unwrap();
    let archive = log.archive().unwrap();
    let archive: Archive = serde_json::from_value(serde_json::to_value(archive).unwrap()).unwrap();
    let mut recovered = Ledger::in_memory().unwrap();
    assert!(recovered.restore_archive(&archive).unwrap() > 0);
    assert_eq!(recovered.restore_archive(&archive).unwrap(), 0);
    assert_eq!(recovered.archive().unwrap().sources, archive.sources);
    assert_eq!(recovered.read(&scope(), &cutoff).unwrap(), before);
    let mut corrupt = archive;
    corrupt.extractions[0].candidates[0].quote = "Fabricated quotation".into();
    let mut empty = Ledger::in_memory().unwrap();
    assert!(empty.restore_archive(&corrupt).is_err());
    assert!(empty.source_receipts(&scope()).unwrap().is_empty());
    assert!(empty.export_records().unwrap().is_empty());
}

#[test]
fn source_versions_are_append_only_and_customer_scoped() {
    let mut log = Ledger::in_memory().unwrap();
    let original = document("one", "This is urgent.");
    log.retain_documents(&scope(), std::slice::from_ref(&original))
        .unwrap();
    log.retain_documents(
        &scope(),
        &[RawDocument {
            text: "This is not urgent.".into(),
            ..original
        }],
    )
    .unwrap();
    assert_eq!(log.source_receipts(&scope()).unwrap().len(), 2);
    assert!(log
        .source_receipts(&Scope {
            customer_id: "other".into(),
            ..scope()
        })
        .unwrap()
        .is_empty());
}

#[test]
fn importers_read_raw_text_json_jsonl_and_quoted_csv() {
    let work = tempfile::tempdir().unwrap();
    let options = FileOptions {
        occurred_at: Some("2026-11-01T00:00:00Z".into()),
        ..FileOptions::default()
    };
    for (name, text) in [
        ("note.txt", "This is urgent."),
        ("notes.json", r#"[{"id":"one","body":"This is urgent."}]"#),
        ("notes.jsonl", "{\"body\":\"This is urgent.\"}\n"),
        (
            "notes.csv",
            "id,body\none,\"This is urgent, we need it.\"\n",
        ),
    ] {
        let path = work.path().join(name);
        std::fs::write(&path, text).unwrap();
        let docs = load_documents(path, &options).unwrap();
        assert_eq!(docs.len(), 1);
        assert!(docs[0].text.contains("urgent"));
    }
    let path = work.path().join("no-date.txt");
    std::fs::write(&path, "This is urgent.").unwrap();
    assert!(load_documents(path, &FileOptions::default()).is_err());
}

#[test]
fn eml_and_mbox_decode_headers_and_mime_without_manual_normalization() {
    let work = tempfile::tempdir().unwrap();
    let mail="From: customer@example.com\r\nDate: Sun, 1 Nov 2026 12:00:00 +0000\r\nMessage-ID: <mail-one@example.com>\r\nSubject: Customer call\r\nContent-Type: text/plain; charset=UTF-8\r\nContent-Transfer-Encoding: base64\r\n\r\nVGhpcyBpcyB1cmdlbnQu\r\n";
    let path = work.path().join("call.eml");
    std::fs::write(&path, mail).unwrap();
    let docs = load_documents(path, &FileOptions::default()).unwrap();
    assert!(docs[0].text.contains("This is urgent."));
    assert_eq!(docs[0].source_type, "email");
    let path = work.path().join("mail.mbox");
    std::fs::write(&path,format!("From sender Sun Nov 1 12:00:00 2026\n{mail}\nFrom sender Sun Nov 1 12:00:00 2026\n{mail}")).unwrap();
    assert_eq!(
        load_documents(path, &FileOptions::default()).unwrap().len(),
        2
    );
}

fn mail(from: &str, body: &str) -> RawDocument {
    let mut doc = document(
        &format!("mail-{}", body.len()),
        &format!("From: {from}\nTo: other@example.com\nSubject: Re: pilot\n\n{body}"),
    );
    doc.metadata = json!({"provider":"gmail","customer_email":"buyer@acme.example"});
    doc
}

fn ingest_one(doc: &RawDocument) -> belief_audit::ingest::IngestResult {
    Ledger::in_memory()
        .unwrap()
        .ingest_documents(
            &scope(),
            std::slice::from_ref(doc),
            &Hypotheses::default(),
            &RuleExtractor,
        )
        .unwrap()
}

#[test]
fn founder_authored_email_is_retained_but_offers_no_evidence() {
    let doc = mail(
        "Founder <founder@example.com>",
        "We know manual reconciliation takes hours. This is urgent.",
    );
    let result = ingest_one(&doc);
    assert_eq!(result.sources[0].document, {
        let mut kept = doc.clone();
        kept.normalize().unwrap();
        kept
    });
    assert!(result.evidence.is_empty());
    assert!(result.extractions[0].candidates.is_empty());
    assert_eq!(
        result.extractions[0].skipped.as_deref(),
        Some("email was not written by the customer")
    );
}

#[test]
fn email_with_undeterminable_sender_fails_safe() {
    let mut doc = mail("buyer@acme.example", "This is urgent.");
    doc.metadata = json!({"provider":"gmail"});
    let result = ingest_one(&doc);
    assert!(result.extractions[0].candidates.is_empty());
    assert!(result.extractions[0].skipped.is_some());
}

#[test]
fn customer_email_excludes_quoted_and_reply_marker_text_and_keeps_byte_grounding() {
    let doc = mail(
        "Buyer <BUYER@acme.example>",
        "Thanks for the call. Ça va. This is urgent.\n\
         > We know manual reconciliation takes hours.\n\
         On Mon, 2 Nov 2026 at 10:00, Founder <founder@example.com> wrote:\n\
         We know manual reconciliation takes hours.\n",
    );
    let result = ingest_one(&doc);
    assert_eq!(result.extractions[0].skipped, None);
    let candidates = &result.extractions[0].candidates;
    assert_eq!(candidates.len(), 1, "{candidates:?}");
    assert_eq!(candidates[0].quote, "This is urgent.");
    let start = doc.text.find("This is urgent.").unwrap();
    let belief_audit::Event::History(item) = &result.evidence[0].event else {
        panic!("extraction must record history")
    };
    assert_eq!(
        item.evidence_ref,
        format!(
            "belief-audit:source:{}#bytes={start}-{}",
            result.sources[0].id,
            start + "This is urgent.".len()
        )
    );
}

#[test]
fn plain_customer_email_still_yields_its_candidate() {
    let doc = mail("buyer@acme.example", "This is urgent.");
    let result = ingest_one(&doc);
    assert_eq!(result.extractions[0].candidates.len(), 1);
    assert_eq!(result.extractions[0].skipped, None);
}
