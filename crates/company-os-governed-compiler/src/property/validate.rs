//! Validation of asserted document links and closed historical query coverage.

use super::model::{
    BrokerIncidentId, Citation, DocumentKind, IntercomStatus, InvoiceId, InvoiceRevision,
    PropertyCompileRequest, PropertyEvidence, PropertyQuestion,
};
use crate::{canonical_decimal, CompileError};
use chrono::{DateTime, NaiveDate, Utc};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const COLLECTION_LIMIT: usize = 500;

pub(super) fn error(code: &'static str, message: impl Into<String>) -> CompileError {
    CompileError::new(code, message)
}

pub(super) fn date(value: &str) -> Result<NaiveDate, CompileError> {
    NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .ok()
        .filter(|date| date.format("%Y-%m-%d").to_string() == value)
        .ok_or_else(|| {
            error(
                "invalid_property_date",
                "dates must be exact YYYY-MM-DD calendar dates",
            )
        })
}

fn identifier(value: &str) -> Result<(), CompileError> {
    if value.is_empty()
        || value.len() > 160
        || value.trim() != value
        || value.chars().any(char::is_control)
    {
        return Err(error(
            "invalid_property_identifier",
            "identifiers must contain 1..160 non-control bytes without surrounding whitespace",
        ));
    }
    Ok(())
}

fn namespace(value: &str) -> Result<(), CompileError> {
    identifier(value)?;
    if !value
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b"._:-/".contains(&byte))
    {
        return Err(error("invalid_property_namespace", "namespace keys must use ASCII letters, digits, period, colon, underscore, slash or hyphen"));
    }
    Ok(())
}

pub(super) fn digest(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|v| {
        v.len() == 64
            && v.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

pub(super) fn amount(value: &str) -> Result<(), CompileError> {
    if value.len() > 256 || canonical_decimal(value).is_err() {
        return Err(error(
            "invalid_property_amount",
            "amounts must be bounded plain decimal strings; no floating-point or exponent input",
        ));
    }
    Ok(())
}

fn currency(value: &Option<String>) -> Result<(), CompileError> {
    if value
        .as_ref()
        .is_some_and(|v| v.len() != 3 || !v.bytes().all(|b| b.is_ascii_uppercase()))
    {
        return Err(error(
            "invalid_property_currency",
            "currency must be null or an explicit uppercase three-letter code",
        ));
    }
    Ok(())
}

fn invoice(value: &InvoiceId) -> Result<(), CompileError> {
    namespace(&value.supplier_key)?;
    identifier(&value.invoice_number)
}

fn units(values: &[String], allow_empty: bool) -> Result<(), CompileError> {
    if (!allow_empty && values.is_empty())
        || values.len() > COLLECTION_LIMIT
        || values.iter().collect::<BTreeSet<_>>().len() != values.len()
    {
        return Err(error(
            "invalid_property_units",
            "units must be a bounded unique explicit list",
        ));
    }
    for value in values {
        namespace(value)?;
    }
    Ok(())
}

fn broker(value: &BrokerIncidentId) -> Result<(), CompileError> {
    namespace(&value.broker_key)?;
    identifier(&value.incident_reference)
}

/// Validate every asserted observation, including facts outside the requested building.
///
/// # Errors
/// Refuses malformed identifiers/dates/amounts, missing or cross-building citations,
/// duplicate identities/revisions and ambiguous payment or claim relationships.
pub fn validate_evidence(evidence: &PropertyEvidence) -> Result<(), CompileError> {
    if evidence.documents.is_empty() || evidence.documents.len() > COLLECTION_LIMIT {
        return Err(error(
            "property_evidence_limit",
            "one to 500 source documents are required",
        ));
    }
    for length in [
        evidence.invoice_revisions.len(),
        evidence.payment_acknowledgments.len(),
        evidence.intercom_observations.len(),
        evidence.incident_associations.len(),
        evidence.insurer_claims.len(),
        evidence.broker_statements.len(),
        evidence.heating_annexes.len(),
    ] {
        if length > COLLECTION_LIMIT {
            return Err(error(
                "property_evidence_limit",
                "each evidence collection is limited to 500 observations",
            ));
        }
    }
    let mut documents = BTreeMap::new();
    for document in &evidence.documents {
        namespace(&document.document_id)?;
        namespace(&document.building_key)?;
        date(&document.document_date)?;
        if !digest(&document.digest) {
            return Err(error(
                "invalid_document_digest",
                "document digest must be sha256 with 64 lowercase hex digits",
            ));
        }
        if documents
            .insert(document.document_id.as_str(), document)
            .is_some()
        {
            return Err(error(
                "duplicate_document_id",
                "document identifiers must be unique in a snapshot",
            ));
        }
    }
    let mut observation_ids = BTreeSet::new();
    let mut observation = |id: &str,
                           building: &str,
                           citation: &Citation,
                           kind: DocumentKind|
     -> Result<(), CompileError> {
        namespace(id)?;
        namespace(building)?;
        if !observation_ids.insert((building.to_string(), id.to_string())) {
            return Err(error(
                "duplicate_observation_id",
                "observation identifiers must be unique within a building",
            ));
        }
        let doc = documents
            .get(citation.document_id.as_str())
            .ok_or_else(|| {
                error(
                    "document_not_found",
                    "observation references an undeclared source document",
                )
            })?;
        if doc.building_key != building {
            return Err(error(
                "evidence_building_mismatch",
                "each observation and cited document must name the same building",
            ));
        }
        if citation.digest != doc.digest {
            return Err(error(
                "document_digest_mismatch",
                "observation digest differs from declared document digest",
            ));
        }
        if doc.kind != kind {
            return Err(error(
                "document_kind_mismatch",
                "observation cites a document with an incompatible declared role",
            ));
        }
        if citation.locator.trim().is_empty()
            || citation.locator.len() > 500
            || citation.locator.chars().any(char::is_control)
        {
            return Err(error(
                "invalid_source_locator",
                "source locator must contain 1..500 non-control bytes",
            ));
        }
        if date(&citation.observed_on)? < date(&doc.document_date)? {
            return Err(error(
                "invalid_property_date",
                "observation cannot predate its source document",
            ));
        }
        Ok(())
    };
    let mut revisions = BTreeSet::new();
    let mut latest: BTreeMap<(&str, &InvoiceId), &InvoiceRevision> = BTreeMap::new();
    for value in &evidence.invoice_revisions {
        observation(
            &value.observation_id,
            &value.building_key,
            &value.citation,
            DocumentKind::Invoice,
        )?;
        invoice(&value.invoice)?;
        amount(&value.face_total)?;
        currency(&value.currency)?;
        if value.revision == 0
            || !revisions.insert((&value.building_key, &value.invoice, value.revision))
        {
            return Err(error("ambiguous_invoice_revision", "invoice revision numbers must be positive and unique per building/supplier/invoice"));
        }
        if date(&value.invoice_date)? > date(&value.citation.observed_on)? {
            return Err(error(
                "invalid_property_date",
                "invoice date cannot follow its cited observation",
            ));
        }
        let key = (value.building_key.as_str(), &value.invoice);
        if latest
            .get(&key)
            .is_none_or(|old| old.revision < value.revision)
        {
            latest.insert(key, value);
        }
    }
    let mut payments = BTreeSet::new();
    for value in &evidence.payment_acknowledgments {
        observation(
            &value.observation_id,
            &value.building_key,
            &value.citation,
            DocumentKind::PaymentAcknowledgment,
        )?;
        invoice(&value.invoice)?;
        amount(&value.reported_amount)?;
        currency(&value.currency)?;
        if let Some(balance) = &value.reported_invoice_balance {
            amount(balance)?;
        }
        if !payments.insert((&value.building_key, &value.invoice)) {
            return Err(error(
                "ambiguous_payment_acknowledgments",
                "multiple acknowledgments for one invoice cannot be assumed distinct payments",
            ));
        }
        let face = latest
            .get(&(value.building_key.as_str(), &value.invoice))
            .ok_or_else(|| {
                error(
                    "invoice_not_found",
                    "payment acknowledgment requires an explicitly linked invoice face",
                )
            })?;
        if value
            .currency
            .as_ref()
            .zip(face.currency.as_ref())
            .is_some_and(|(a, b)| a != b)
        {
            return Err(error(
                "currency_conflict",
                "explicit acknowledgment and invoice currencies conflict; no conversion is defined",
            ));
        }
        if date(&value.acknowledged_on)? > date(&value.citation.observed_on)? {
            return Err(error(
                "invalid_property_date",
                "acknowledged payment date cannot follow its cited observation",
            ));
        }
    }
    for value in &evidence.intercom_observations {
        observation(
            &value.observation_id,
            &value.building_key,
            &value.citation,
            DocumentKind::IntercomMessage,
        )?;
        namespace(&value.unit)?;
        if value.requested_count.is_some_and(|n| n == 0 || n > 500)
            || (value.requested_count.is_some()
                && value.status != IntercomStatus::AdditionalTenantAdditionsRequested)
        {
            return Err(error(
                "invalid_intercom_requested_count",
                "a bounded positive requested count belongs only to an additional-tenant request",
            ));
        }
    }
    let mut incident_citations = BTreeSet::new();
    let mut incident_ids = BTreeSet::new();
    for value in &evidence.incident_associations {
        observation(
            &value.observation_id,
            &value.building_key,
            &value.citation,
            DocumentKind::BrokerMessage,
        )?;
        namespace(&value.unit)?;
        broker(&value.broker_incident)?;
        let citation = serde_json::to_string(&value.citation).expect("citation has only strings");
        if !incident_citations.insert((
            &value.building_key,
            &value.unit,
            &value.broker_incident,
            citation,
        )) {
            return Err(error("duplicate_incident_observation", "the same unit/incident/citation cannot be duplicated under a different observation id"));
        }
        incident_ids.insert((&value.building_key, &value.broker_incident));
    }
    let mut claims = BTreeMap::new();
    for value in &evidence.insurer_claims {
        observation(
            &value.observation_id,
            &value.building_key,
            &value.citation,
            DocumentKind::InsurerMessage,
        )?;
        namespace(&value.claim.insurer_key)?;
        identifier(&value.claim.claim_number)?;
        units(&value.units, false)?;
        if let Some(id) = &value.broker_incident {
            broker(id)?;
            if !incident_ids.contains(&(&value.building_key, id)) {
                return Err(error(
                    "broker_incident_not_found",
                    "claim's explicit broker link requires a declared same-building incident",
                ));
            }
        }
        if let Some(event) = &value.event_date {
            if date(event)? > date(&value.citation.observed_on)? {
                return Err(error(
                    "invalid_property_date",
                    "claim event date cannot follow its observation",
                ));
            }
        }
        let association = (&value.units, &value.broker_incident, &value.event_date);
        if claims
            .insert((&value.building_key, &value.claim), association)
            .is_some_and(|old| old != association)
        {
            return Err(error(
                "ambiguous_insurer_claim",
                "one insurer-local claim identity has conflicting asserted associations",
            ));
        }
    }
    for value in &evidence.broker_statements {
        observation(
            &value.observation_id,
            &value.building_key,
            &value.citation,
            DocumentKind::BrokerMessage,
        )?;
        namespace(&value.broker_key)?;
        if value.incident_references.is_empty()
            || value.incident_references.len() > COLLECTION_LIMIT
            || value
                .incident_references
                .iter()
                .collect::<BTreeSet<_>>()
                .len()
                != value.incident_references.len()
        {
            return Err(error(
                "invalid_broker_statement_scope",
                "broker statements require unique explicit incident references",
            ));
        }
        for reference in &value.incident_references {
            let id = BrokerIncidentId {
                broker_key: value.broker_key.clone(),
                incident_reference: reference.clone(),
            };
            broker(&id)?;
            if !incident_ids.contains(&(&value.building_key, &id)) {
                return Err(error(
                    "broker_incident_not_found",
                    "broker statement scope references an undeclared same-building incident",
                ));
            }
        }
        if date(&value.as_of_date)? > date(&value.citation.observed_on)? {
            return Err(error(
                "invalid_property_date",
                "broker statement as-of date cannot follow its observation",
            ));
        }
    }
    let mut annexes = BTreeSet::new();
    for value in &evidence.heating_annexes {
        observation(
            &value.observation_id,
            &value.building_key,
            &value.citation,
            DocumentKind::HeatingAnnex,
        )?;
        namespace(&value.annex_key)?;
        units(&value.units, false)?;
        if !annexes.insert((&value.building_key, &value.annex_key)) {
            return Err(error(
                "ambiguous_heating_annex",
                "a building/annex key must identify one explicit annex observation",
            ));
        }
    }
    Ok(())
}

pub(super) fn validate_request(request: &PropertyCompileRequest) -> Result<(), CompileError> {
    if request.context.company_id.is_nil()
        || request.context.source_id.is_nil()
        || request.query.snapshot_id.is_nil()
    {
        return Err(error(
            "invalid_property_context",
            "company/source/snapshot identifiers must be non-nil UUIDs",
        ));
    }
    namespace(&request.query.building_key)?;
    match &request.query.question {
        PropertyQuestion::SelectedInvoiceReconciliation { invoices } => {
            if invoices.is_empty()
                || invoices.len() > COLLECTION_LIMIT
                || invoices.iter().collect::<BTreeSet<_>>().len() != invoices.len()
            {
                return Err(error(
                    "invalid_property_invoices",
                    "select one to 500 unique supplier-local invoice identities",
                ));
            }
            for id in invoices {
                invoice(id)?;
            }
        }
        PropertyQuestion::InvoicePaymentReview { invoice: id }
        | PropertyQuestion::PaymentAction { invoice: id } => invoice(id)?,
        PropertyQuestion::HeatingAnnexCoverage {
            annex_key,
            units: selected,
        } => {
            namespace(annex_key)?;
            units(selected, true)?;
        }
        PropertyQuestion::DatedIntercomObservations {
            units: selected,
            through_date,
        } => {
            units(selected, false)?;
            date(through_date)?;
        }
        PropertyQuestion::IncidentAssociations { units: selected } => units(selected, false)?,
        PropertyQuestion::CurrentPendingCount | PropertyQuestion::CurrentOpenClaimCount => {}
    }
    match request.query.question {
        PropertyQuestion::CurrentPendingCount => Err(error("current_pending_count_not_established", "dated documentary observations do not establish current pending inventory")),
        PropertyQuestion::CurrentOpenClaimCount => Err(error("current_open_claim_count_not_established", "broker references and insurer associations do not establish current open claim inventory")),
        PropertyQuestion::PaymentAction { .. } => Err(error("payment_action_forbidden", "documentary evidence never authorizes payment, reapproval or a fresh payable")),
        _ => Ok(())
    }
}

/// Validate source facts and requested coverage before the runtime submits any SQL.
///
/// # Errors
/// Refuses unsupported current counts/actions, absent annexes/buildings and any missing
/// explicitly requested invoice/unit subset, as well as invalid documentary evidence.
pub fn validate_evidence_for_query(
    request: &PropertyCompileRequest,
    evidence: &PropertyEvidence,
) -> Result<(), CompileError> {
    validate_request(request)?;
    validate_evidence(evidence)?;
    let building = &request.query.building_key;
    if !evidence
        .documents
        .iter()
        .any(|d| &d.building_key == building)
    {
        return Err(error(
            "building_not_established",
            "snapshot has no explicitly declared documents for the requested building",
        ));
    }
    let missing = || {
        error(
            "requested_subset_not_established",
            "the full requested documentary subset is not present in this building/snapshot",
        )
    };
    match &request.query.question {
        PropertyQuestion::SelectedInvoiceReconciliation { invoices } => {
            for id in invoices {
                if !evidence
                    .invoice_revisions
                    .iter()
                    .any(|v| &v.building_key == building && &v.invoice == id)
                {
                    return Err(missing());
                }
            }
        }
        PropertyQuestion::InvoicePaymentReview { invoice } => {
            if !evidence
                .invoice_revisions
                .iter()
                .any(|v| &v.building_key == building && &v.invoice == invoice)
            {
                return Err(missing());
            }
        }
        PropertyQuestion::HeatingAnnexCoverage { annex_key, units } => {
            let annex = evidence.heating_annexes.iter().find(|v| &v.building_key == building && &v.annex_key == annex_key).ok_or_else(|| error("heating_annex_evidence_missing", "an actual cited annex with an explicit unit list is required; no unit coverage or count may be inferred"))?;
            if units.iter().any(|unit| !annex.units.contains(unit)) {
                return Err(missing());
            }
        }
        PropertyQuestion::DatedIntercomObservations {
            units,
            through_date,
        } => {
            for unit in units {
                if !evidence.intercom_observations.iter().any(|v| {
                    &v.building_key == building
                        && &v.unit == unit
                        && v.citation.observed_on <= *through_date
                }) {
                    return Err(missing());
                }
            }
        }
        PropertyQuestion::IncidentAssociations { units } => {
            for unit in units {
                if !evidence
                    .incident_associations
                    .iter()
                    .any(|v| &v.building_key == building && &v.unit == unit)
                    && !evidence
                        .insurer_claims
                        .iter()
                        .any(|v| &v.building_key == building && v.units.contains(unit))
                {
                    return Err(missing());
                }
            }
        }
        _ => unreachable!("unsupported questions refused before evidence selection"),
    }
    Ok(())
}

/// Validate dates against the actual immutable snapshot capture time, not caller time.
///
/// # Errors
/// Returns `property_evidence_after_snapshot` for any later documentary/business date or
/// an intercom cutoff after capture; the runtime separately rejects future capture times.
pub fn validate_snapshot_for_query(
    request: &PropertyCompileRequest,
    evidence: &PropertyEvidence,
    captured_at: &str,
) -> Result<(), CompileError> {
    validate_evidence_for_query(request, evidence)?;
    let captured = DateTime::parse_from_rfc3339(captured_at)
        .map_err(|_| {
            error(
                "invalid_snapshot_time",
                "snapshot capture time must be RFC3339",
            )
        })?
        .with_timezone(&Utc)
        .date_naive();
    let bytes = serde_json::to_value(evidence).expect("typed evidence serializes");
    check_snapshot_dates(&bytes, captured)?;
    if let PropertyQuestion::DatedIntercomObservations { through_date, .. } =
        &request.query.question
    {
        if date(through_date)? > captured {
            return Err(error(
                "property_evidence_after_snapshot",
                "historical intercom cutoff cannot follow the immutable snapshot capture date",
            ));
        }
    }
    Ok(())
}

fn check_snapshot_dates(
    value: &serde_json::Value,
    captured: NaiveDate,
) -> Result<(), CompileError> {
    match value {
        serde_json::Value::Object(fields) => {
            for (key, value) in fields {
                if ![
                    "document_date",
                    "observed_on",
                    "invoice_date",
                    "acknowledged_on",
                    "event_date",
                    "as_of_date",
                ]
                .contains(&key.as_str())
                {
                    check_snapshot_dates(value, captured)?;
                    continue;
                }
                let Some(value) = value.as_str() else {
                    continue;
                };
                if date(value)? > captured {
                    return Err(error(
                        "property_evidence_after_snapshot",
                        "a documentary/business date follows the immutable snapshot capture date",
                    ));
                }
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                check_snapshot_dates(item, captured)?;
            }
        }
        _ => {}
    }
    Ok(())
}
