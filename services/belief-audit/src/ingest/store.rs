//! Durable source retention and auditable extraction, separate from source interpretation.

use super::authorship::{offer, Offer};
use super::{
    Archive, Candidate, ExtractionReceipt, Extractor, Hypotheses, IngestResult, RawDocument,
    SourceReceipt,
};
use crate::ledger::append_events;
use crate::model::{canonical, digest, now, parse_time, utc_text};
use crate::{Error, Event, HistoryItem, Ledger, Record, Result, Scope};
use rusqlite::{params, OptionalExtension, TransactionBehavior};

fn source_id(scope: &Scope, document: &RawDocument) -> Result<String> {
    Ok(format!("raw_{}", &digest(&(scope, document))?[7..]))
}
fn extraction_id(source: &str, extractor: &str, hypotheses: &Hypotheses) -> Result<String> {
    Ok(format!(
        "extract_{}",
        &digest(&(source, extractor, hypotheses))?[7..]
    ))
}
fn validate_source(receipt: &SourceReceipt) -> Result<()> {
    receipt.scope.validate()?;
    let mut document = receipt.document.clone();
    document.normalize()?;
    if document != receipt.document
        || receipt.content_digest != document.digest()?
        || receipt.id != source_id(&receipt.scope, &document)?
    {
        return Err(Error::conflict("raw source receipt integrity mismatch"));
    }
    let recorded = parse_time(&receipt.recorded_at)?;
    if recorded > now() || recorded < parse_time(&document.occurred_at)? {
        return Err(Error::conflict("raw source recording time is invalid"));
    }
    Ok(())
}

fn extraction_evidence(
    tx: &rusqlite::Transaction<'_>,
    receipt: &ExtractionReceipt,
    recorded: chrono::DateTime<chrono::Utc>,
) -> Result<Vec<Record>> {
    receipt
        .evidence_ids
        .iter()
        .map(|id| {
            crate::ledger::find(tx, "id", id, recorded)?
                .ok_or_else(|| Error::conflict("extraction evidence receipt missing"))
        })
        .collect()
}

fn candidate_event(
    source: &SourceReceipt,
    extraction: &str,
    hypotheses: &Hypotheses,
    index: usize,
    candidate: &Candidate,
) -> Result<Event> {
    let (start, end) = candidate.ground(&source.document, hypotheses)?;
    Ok(Event::History(HistoryItem {
        source_type: source.document.source_type.clone(),
        source_id: format!("auto:{}:{extraction}:{index}", source.id),
        evidence_ref: format!("belief-audit:source:{}#bytes={start}-{end}", source.id),
        occurred_at: source.document.occurred_at.clone(),
        dimension: candidate.dimension.clone(),
        claim: hypotheses.0[&candidate.dimension].clone(),
        excerpt: candidate.quote.clone(),
        signal: if candidate.compliment {
            "compliment"
        } else {
            "statement"
        }
        .into(),
        stance: candidate.stance.clone(),
        supersedes_id: None,
    }))
}

impl Ledger {
    /// Retain raw sources before inference, so model outages cannot discard history.
    pub fn retain_documents(
        &mut self,
        scope: &Scope,
        documents: &[RawDocument],
    ) -> Result<Vec<SourceReceipt>> {
        scope.validate()?;
        if documents.is_empty() {
            return Err(Error::invalid("at least one raw document is required"));
        }
        let mut documents = documents.to_vec();
        for document in &mut documents {
            document.normalize()?;
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let recorded = utc_text(now());
        let mut result = Vec::with_capacity(documents.len());
        for document in documents {
            let id = source_id(scope, &document)?;
            let old: Option<String> = tx
                .query_row(
                    "SELECT receipt_json FROM raw_sources WHERE id=?1",
                    [&id],
                    |r| r.get(0),
                )
                .optional()?;
            let receipt = if let Some(json) = old {
                let prior: SourceReceipt = serde_json::from_str(&json)?;
                validate_source(&prior)?;
                prior
            } else {
                let receipt = SourceReceipt {
                    id: id.clone(),
                    scope: scope.clone(),
                    content_digest: document.digest()?,
                    document,
                    recorded_at: recorded.clone(),
                };
                tx.execute("INSERT INTO raw_sources(id,scope_key,receipt_json,recorded_us) VALUES(?1,?2,?3,?4)",params![id,digest(scope)?,canonical(&receipt)?,parse_time(&recorded)?.timestamp_micros()])?;
                receipt
            };
            result.push(receipt);
        }
        tx.commit()?;
        Ok(result)
    }

    /// Automatically derive grounded statement receipts from retained raw history.
    ///
    /// Source capture commits before extraction. If a provider fails, sources remain
    /// available for retry. Repeated source/extractor/hypothesis requests reuse the
    /// exact first recorded output and never rerun a nondeterministic model.
    pub fn ingest_documents(
        &mut self,
        scope: &Scope,
        documents: &[RawDocument],
        hypotheses: &Hypotheses,
        extractor: &(impl Extractor + ?Sized),
    ) -> Result<IngestResult> {
        hypotheses.validate()?;
        if extractor.name().trim().is_empty() {
            return Err(Error::invalid("extractor identity is required"));
        }
        let sources = self.retain_documents(scope, documents)?;
        let mut proposals = Vec::new();
        for source in &sources {
            let id = extraction_id(&source.id, extractor.name(), hypotheses)?;
            let cached: Option<String> = self
                .connection
                .query_row(
                    "SELECT receipt_json FROM extraction_receipts WHERE id=?1",
                    [&id],
                    |r| r.get(0),
                )
                .optional()?;
            let mut skipped = None;
            let candidates = match cached {
                Some(json) => serde_json::from_str::<ExtractionReceipt>(&json)?.candidates,
                None => match offer(&source.document) {
                    Offer::Skip(reason) => {
                        skipped = Some(reason.to_owned());
                        Vec::new()
                    }
                    Offer::Extract(view) => {
                        let proposed = extractor.extract(&view, hypotheses).map_err(|e| {
                            Error::invalid(format!("raw sources retained; extraction failed: {e}"))
                        })?;
                        // A quote that also appears in excluded text may ground there first.
                        let mut kept = Vec::new();
                        for candidate in proposed {
                            let (start, end) = candidate.ground(&source.document, hypotheses)?;
                            if view.text.get(start..end) == Some(candidate.quote.as_str()) {
                                kept.push(candidate);
                            }
                        }
                        kept
                    }
                },
            };
            for candidate in &candidates {
                candidate.ground(&source.document, hypotheses)?;
            }
            proposals.push((id, candidates, skipped));
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let recorded = now();
        let mut extractions = Vec::new();
        let mut evidence = Vec::new();
        for (source, (id, candidates, skipped)) in sources.iter().zip(proposals) {
            let cached: Option<String> = tx
                .query_row(
                    "SELECT receipt_json FROM extraction_receipts WHERE id=?1",
                    [&id],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(json) = cached {
                let receipt: ExtractionReceipt = serde_json::from_str(&json)?;
                evidence.extend(extraction_evidence(&tx, &receipt, recorded)?);
                extractions.push(receipt);
                continue;
            }
            let mut events = Vec::with_capacity(candidates.len());
            for (index, candidate) in candidates.iter().enumerate() {
                events.push(candidate_event(source, &id, hypotheses, index, candidate)?);
            }
            let appended = append_events(&tx, scope, events, recorded)?;
            let receipt = ExtractionReceipt {
                id: id.clone(),
                source_id: source.id.clone(),
                extractor: extractor.name().into(),
                hypotheses: hypotheses.clone(),
                candidates,
                evidence_ids: appended.iter().map(|r| r.id.clone()).collect(),
                recorded_at: utc_text(recorded),
                skipped,
            };
            tx.execute(
                "INSERT INTO extraction_receipts(id,source_id,receipt_json) VALUES(?1,?2,?3)",
                params![id, source.id, canonical(&receipt)?],
            )?;
            evidence.extend(appended);
            extractions.push(receipt);
        }
        tx.commit()?;
        Ok(IngestResult {
            sources,
            extractions,
            evidence,
        })
    }

    /// Retrieve retained sources scoped to the caller's customer/workflow identity.
    pub fn source_receipts(&self, scope: &Scope) -> Result<Vec<SourceReceipt>> {
        scope.validate()?;
        let mut stmt = self.connection.prepare_cached(
            "SELECT receipt_json FROM raw_sources WHERE scope_key=?1 ORDER BY sequence",
        )?;
        let mut sources = Vec::new();
        for row in stmt.query_map([digest(scope)?], |r| r.get::<_, String>(0))? {
            let receipt: SourceReceipt = serde_json::from_str(&row?)?;
            validate_source(&receipt)?;
            if &receipt.scope != scope {
                return Err(Error::conflict("raw source scope index mismatch"));
            }
            sources.push(receipt);
        }
        Ok(sources)
    }

    /// Export one consistent recovery bundle including raw source and model lineage.
    pub fn archive(&mut self) -> Result<Archive> {
        self.connection.execute_batch("BEGIN")?;
        let result = (|| {
            let evidence = self.export_records()?;
            let mut sources = Vec::new();
            let mut extractions = Vec::new();
            let mut stmt = self
                .connection
                .prepare("SELECT receipt_json FROM raw_sources ORDER BY sequence")?;
            for row in stmt.query_map([], |r| r.get::<_, String>(0))? {
                let r: SourceReceipt = serde_json::from_str(&row?)?;
                validate_source(&r)?;
                sources.push(r);
            }
            let mut stmt = self
                .connection
                .prepare("SELECT receipt_json FROM extraction_receipts ORDER BY sequence")?;
            for row in stmt.query_map([], |r| r.get::<_, String>(0))? {
                extractions.push(serde_json::from_str(&row?)?);
            }
            Ok(Archive {
                format: "belief-audit.archive.v1".into(),
                evidence,
                sources,
                extractions,
            })
        })();
        match result {
            Ok(archive) => {
                self.connection.execute_batch("COMMIT")?;
                Ok(archive)
            }
            Err(error) => {
                self.connection.execute_batch("ROLLBACK")?;
                Err(error)
            }
        }
    }

    /// Restore raw and interpreted evidence atomically, preserving every original clock.
    pub fn restore_archive(&mut self, archive: &Archive) -> Result<usize> {
        if archive.format != "belief-audit.archive.v1" {
            return Err(Error::invalid("unsupported archive format"));
        }
        for source in &archive.sources {
            validate_source(source)?;
        }
        for record in &archive.evidence {
            record.validate(now())?;
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut restored = 0;
        for source in &archive.sources {
            let existing: Option<String> = tx
                .query_row(
                    "SELECT receipt_json FROM raw_sources WHERE id=?1",
                    [&source.id],
                    |r| r.get(0),
                )
                .optional()?;
            match existing
                .as_deref()
                .map(serde_json::from_str::<SourceReceipt>)
                .transpose()?
            {
                Some(old) if old != *source => {
                    return Err(Error::conflict(
                        "archive raw source conflicts with existing history",
                    ));
                }
                Some(_) => {}
                None => {
                    tx.execute("INSERT INTO raw_sources(id,scope_key,receipt_json,recorded_us) VALUES(?1,?2,?3,?4)",params![source.id,digest(&source.scope)?,canonical(source)?,parse_time(&source.recorded_at)?.timestamp_micros()])?;
                    restored += 1;
                }
            }
        }
        for record in &archive.evidence {
            match crate::ledger::find(&tx, "id", &record.id, now())? {
                Some(old) if &old != record => {
                    return Err(Error::conflict(
                        "archive evidence conflicts with existing history",
                    ))
                }
                Some(_) => {}
                None => {
                    crate::ledger::insert(&tx, record, now())?;
                    restored += 1;
                }
            }
        }
        for extraction in &archive.extractions {
            validate_extraction(&tx, extraction)?;
            let old: Option<String> = tx
                .query_row(
                    "SELECT receipt_json FROM extraction_receipts WHERE id=?1",
                    [&extraction.id],
                    |r| r.get(0),
                )
                .optional()?;
            match old
                .as_deref()
                .map(serde_json::from_str::<ExtractionReceipt>)
                .transpose()?
            {
                Some(old) if old != *extraction => {
                    return Err(Error::conflict(
                        "archive extraction conflicts with existing history",
                    ));
                }
                Some(_) => {}
                None => {
                    tx.execute(
                        "INSERT INTO extraction_receipts(id,source_id,receipt_json) VALUES(?1,?2,?3)",
                        params![extraction.id, extraction.source_id, canonical(extraction)?],
                    )?;
                    restored += 1;
                }
            }
        }
        tx.commit()?;
        Ok(restored)
    }
}

fn validate_extraction(
    tx: &rusqlite::Transaction<'_>,
    extraction: &ExtractionReceipt,
) -> Result<()> {
    let source_json: String = tx.query_row(
        "SELECT receipt_json FROM raw_sources WHERE id=?1",
        [&extraction.source_id],
        |r| r.get(0),
    )?;
    let source: SourceReceipt = serde_json::from_str(&source_json)?;
    validate_source(&source)?;
    extraction.hypotheses.validate()?;
    if extraction.id != extraction_id(&source.id, &extraction.extractor, &extraction.hypotheses)?
        || extraction.candidates.len() != extraction.evidence_ids.len()
    {
        return Err(Error::conflict(
            "extraction identity or evidence lineage mismatch",
        ));
    }
    let recorded = parse_time(&extraction.recorded_at)?;
    if recorded < parse_time(&source.recorded_at)? || recorded > now() {
        return Err(Error::conflict("extraction recording time is invalid"));
    }
    for (index, (candidate, evidence_id)) in extraction
        .candidates
        .iter()
        .zip(&extraction.evidence_ids)
        .enumerate()
    {
        let (start, end) = candidate.ground(&source.document, &extraction.hypotheses)?;
        let evidence = crate::ledger::find(tx, "id", evidence_id, now())?
            .ok_or_else(|| Error::conflict("extraction evidence missing"))?;
        let Event::History(item) = evidence.event else {
            return Err(Error::conflict(
                "extraction cannot create commercial authority",
            ));
        };
        if evidence.scope != source.scope
            || item.excerpt != candidate.quote
            || item.claim != extraction.hypotheses.0[&candidate.dimension]
            || item.signal
                != if candidate.compliment {
                    "compliment"
                } else {
                    "statement"
                }
            || item.stance != candidate.stance
            || item.dimension != candidate.dimension
            || item.source_id != format!("auto:{}:{}:{index}", source.id, extraction.id)
            || item.evidence_ref != format!("belief-audit:source:{}#bytes={start}-{end}", source.id)
            || item.occurred_at != source.document.occurred_at
            || evidence.recorded_at != extraction.recorded_at
        {
            return Err(Error::conflict(
                "extraction receipt does not ground its evidence",
            ));
        }
    }
    Ok(())
}
