//! Compiler-owned SQL over one immutable, typed documentary source snapshot.

/// Bind company, source, snapshot, building and the exact closed question as text.
pub(super) fn emit_sql() -> String {
    r#"WITH source AS (
    SELECT s.manifest->'property_evidence' AS evidence,
           s.captured_at, $5::jsonb AS question
      FROM company_business_source_snapshots s
     WHERE s.company_id=$1::uuid AND s.source_id=$2::uuid AND s.id=$3::uuid
       AND s.manifest->'property_evidence'->>'model'='company_os.property_evidence.v1'
       AND EXISTS (
           SELECT 1
             FROM jsonb_array_elements(s.manifest->'property_evidence'->'documents') AS d(document)
            WHERE d.document->>'building_key'=$4::text
       )
), selected_invoices AS (
    SELECT i.invoice
      FROM source
      CROSS JOIN LATERAL jsonb_array_elements(
          CASE source.question->>'kind'
              WHEN 'selected_invoice_reconciliation' THEN source.question->'invoices'
              WHEN 'invoice_payment_review' THEN jsonb_build_array(source.question->'invoice')
              ELSE '[]'::jsonb
          END
      ) AS i(invoice)
), invoice_revisions AS (
    SELECT item.fact
      FROM source
      CROSS JOIN LATERAL jsonb_array_elements(COALESCE(source.evidence->'invoice_revisions','[]'::jsonb)) AS item(fact)
     WHERE item.fact->>'building_key'=$4::text
       AND EXISTS (
           SELECT 1 FROM selected_invoices selected
            WHERE selected.invoice->>'supplier_key'=item.fact->'invoice'->>'supplier_key'
              AND selected.invoice->>'invoice_number'=item.fact->'invoice'->>'invoice_number'
       )
), latest_invoice_faces AS (
    SELECT DISTINCT ON (fact->'invoice'->>'supplier_key',fact->'invoice'->>'invoice_number') fact
      FROM invoice_revisions
     ORDER BY fact->'invoice'->>'supplier_key',fact->'invoice'->>'invoice_number',(fact->>'revision')::bigint DESC
), payment_acknowledgments AS (
    SELECT item.fact
      FROM source
      CROSS JOIN LATERAL jsonb_array_elements(COALESCE(source.evidence->'payment_acknowledgments','[]'::jsonb)) AS item(fact)
     WHERE item.fact->>'building_key'=$4::text
       AND EXISTS (
           SELECT 1 FROM selected_invoices selected
            WHERE selected.invoice->>'supplier_key'=item.fact->'invoice'->>'supplier_key'
              AND selected.invoice->>'invoice_number'=item.fact->'invoice'->>'invoice_number'
       )
), invoice_pairs AS (
    SELECT face.fact AS face, acknowledgment.fact AS acknowledgment,
           COALESCE(acknowledgment.fact->>'currency',face.fact->>'currency') AS effective_currency
      FROM latest_invoice_faces face
      LEFT JOIN payment_acknowledgments acknowledgment
        ON acknowledgment.fact->'invoice'->>'supplier_key'=face.fact->'invoice'->>'supplier_key'
       AND acknowledgment.fact->'invoice'->>'invoice_number'=face.fact->'invoice'->>'invoice_number'
), currency_totals AS (
    SELECT face->>'currency' AS currency,
           trim_scale(SUM((face->>'face_total')::numeric))::text AS invoice_face_total,
           CASE WHEN bool_and(acknowledgment IS NOT NULL AND effective_currency=face->>'currency')
                THEN trim_scale(SUM((acknowledgment->>'reported_amount')::numeric))::text
                ELSE NULL END AS acknowledged_payment_total,
           CASE WHEN bool_and(acknowledgment IS NOT NULL
                              AND effective_currency=face->>'currency'
                              AND acknowledgment->>'reported_invoice_balance' IS NOT NULL)
                THEN trim_scale(SUM((acknowledgment->>'reported_invoice_balance')::numeric))::text
                ELSE NULL END AS reported_invoice_balance_total
      FROM invoice_pairs
     WHERE face->>'currency' IS NOT NULL
     GROUP BY face->>'currency'
), payment_comparisons AS (
    SELECT jsonb_build_object(
               'invoice',face->'invoice',
               'invoice_revision',(face->>'revision')::bigint,
               'payment_observation_id',acknowledgment->>'observation_id',
               'face_total',face->>'face_total',
               'payment_amount',acknowledgment->>'reported_amount',
               'numeric_amount_difference',trim_scale((acknowledgment->>'reported_amount')::numeric-(face->>'face_total')::numeric)::text,
               'effective_payment_currency',effective_currency,
               'payment_currency_basis',CASE
                   WHEN acknowledgment->>'currency' IS NOT NULL THEN 'acknowledgment_explicit'
                   WHEN face->>'currency' IS NOT NULL THEN 'linked_invoice_face'
                   ELSE 'unverified' END,
               'difference_currency',CASE
                   WHEN face->>'currency'=effective_currency THEN effective_currency ELSE NULL END,
               'reported_status',acknowledgment->>'status',
               'reported_invoice_balance',acknowledgment->'reported_invoice_balance'
           ) AS comparison,
           face->'invoice'->>'supplier_key' AS supplier_key,
           face->'invoice'->>'invoice_number' AS invoice_number
      FROM invoice_pairs
     WHERE acknowledgment IS NOT NULL
), intercom_observations AS (
    SELECT item.fact
      FROM source
      CROSS JOIN LATERAL jsonb_array_elements(COALESCE(source.evidence->'intercom_observations','[]'::jsonb)) AS item(fact)
     WHERE source.question->>'kind'='dated_intercom_observations'
       AND item.fact->>'building_key'=$4::text
       AND item.fact->'citation'->>'observed_on'<=source.question->>'through_date'
       AND EXISTS (
           SELECT 1 FROM jsonb_array_elements_text(source.question->'units') selected(unit)
            WHERE selected.unit=item.fact->>'unit'
       )
), incident_associations AS (
    SELECT item.fact
      FROM source
      CROSS JOIN LATERAL jsonb_array_elements(COALESCE(source.evidence->'incident_associations','[]'::jsonb)) AS item(fact)
     WHERE source.question->>'kind'='incident_associations'
       AND item.fact->>'building_key'=$4::text
       AND EXISTS (
           SELECT 1 FROM jsonb_array_elements_text(source.question->'units') selected(unit)
            WHERE selected.unit=item.fact->>'unit'
       )
), insurer_claims AS (
    SELECT item.fact
      FROM source
      CROSS JOIN LATERAL jsonb_array_elements(COALESCE(source.evidence->'insurer_claims','[]'::jsonb)) AS item(fact)
     WHERE source.question->>'kind'='incident_associations'
       AND item.fact->>'building_key'=$4::text
       AND EXISTS (
           SELECT 1 FROM jsonb_array_elements_text(item.fact->'units') claim_unit(unit)
             JOIN jsonb_array_elements_text(source.question->'units') selected(unit)
               ON selected.unit=claim_unit.unit
       )
), broker_statements AS (
    SELECT item.fact
      FROM source
      CROSS JOIN LATERAL jsonb_array_elements(COALESCE(source.evidence->'broker_statements','[]'::jsonb)) AS item(fact)
     WHERE source.question->>'kind'='incident_associations'
       AND item.fact->>'building_key'=$4::text
       AND EXISTS (
           SELECT 1 FROM incident_associations association
            WHERE association.fact->'broker_incident'->>'broker_key'=item.fact->>'broker_key'
              AND EXISTS (
                  SELECT 1 FROM jsonb_array_elements_text(item.fact->'incident_references') reference(incident)
                   WHERE reference.incident=association.fact->'broker_incident'->>'incident_reference'
              )
       )
), heating_annexes AS (
    SELECT item.fact
      FROM source
      CROSS JOIN LATERAL jsonb_array_elements(COALESCE(source.evidence->'heating_annexes','[]'::jsonb)) AS item(fact)
     WHERE source.question->>'kind'='heating_annex_coverage'
       AND item.fact->>'building_key'=$4::text
       AND item.fact->>'annex_key'=source.question->>'annex_key'
), annex_units AS (
    SELECT DISTINCT annex_unit.unit
      FROM source
      CROSS JOIN heating_annexes annex
      CROSS JOIN LATERAL jsonb_array_elements_text(annex.fact->'units') annex_unit(unit)
     WHERE jsonb_array_length(source.question->'units')=0
        OR EXISTS (
            SELECT 1 FROM jsonb_array_elements_text(source.question->'units') selected(unit)
             WHERE selected.unit=annex_unit.unit
        )
), refusals AS (
    SELECT 'bank_settlement_not_verified'::text AS code FROM source
     WHERE source.question->>'kind' IN ('selected_invoice_reconciliation','invoice_payment_review')
    UNION ALL SELECT 'payer_authority_not_established' FROM source
     WHERE source.question->>'kind' IN ('selected_invoice_reconciliation','invoice_payment_review')
    UNION ALL SELECT 'no_fresh_payable_inferred' FROM source
     WHERE source.question->>'kind' IN ('selected_invoice_reconciliation','invoice_payment_review')
    UNION ALL SELECT 'vendor_wide_balance_not_established' FROM source
     WHERE source.question->>'kind' IN ('selected_invoice_reconciliation','invoice_payment_review')
    UNION ALL SELECT 'currency_unverified' FROM source
     WHERE source.question->>'kind' IN ('selected_invoice_reconciliation','invoice_payment_review')
       AND EXISTS (SELECT 1 FROM invoice_pairs WHERE face->>'currency' IS NULL
                    OR (acknowledgment IS NOT NULL AND effective_currency IS NULL))
    UNION ALL SELECT 'physical_cash_not_verified' FROM source
     WHERE source.question->>'kind' IN ('selected_invoice_reconciliation','invoice_payment_review')
       AND EXISTS (SELECT 1 FROM payment_acknowledgments WHERE fact->>'reported_method'='cash')
    UNION ALL SELECT 'payment_not_established' FROM source
     WHERE source.question->>'kind' IN ('selected_invoice_reconciliation','invoice_payment_review')
       AND EXISTS (SELECT 1 FROM invoice_pairs WHERE acknowledgment IS NULL)
    UNION ALL SELECT 'amount_difference_cause_not_established' FROM source
     WHERE source.question->>'kind' IN ('selected_invoice_reconciliation','invoice_payment_review')
       AND EXISTS (SELECT 1 FROM invoice_pairs WHERE acknowledgment IS NOT NULL
                    AND (acknowledgment->>'reported_amount')::numeric<>(face->>'face_total')::numeric)
    UNION ALL SELECT 'current_pending_count_not_established' FROM source
     WHERE source.question->>'kind'='dated_intercom_observations'
    UNION ALL SELECT 'current_open_claim_count_not_established' FROM source
     WHERE source.question->>'kind'='incident_associations'
)
SELECT jsonb_build_object(
           'kind',source.question->>'kind',
           'building_key',$4::text,
           'invoice_revisions',COALESCE((SELECT jsonb_agg(fact ORDER BY fact->>'observation_id') FROM invoice_revisions),'[]'::jsonb),
           'payment_acknowledgments',COALESCE((SELECT jsonb_agg(fact ORDER BY fact->>'observation_id') FROM payment_acknowledgments),'[]'::jsonb),
           'intercom_observations',COALESCE((SELECT jsonb_agg(fact ORDER BY fact->>'observation_id') FROM intercom_observations),'[]'::jsonb),
           'incident_associations',COALESCE((SELECT jsonb_agg(fact ORDER BY fact->>'observation_id') FROM incident_associations),'[]'::jsonb),
           'insurer_claims',COALESCE((SELECT jsonb_agg(fact ORDER BY fact->>'observation_id') FROM insurer_claims),'[]'::jsonb),
           'broker_statements',COALESCE((SELECT jsonb_agg(fact ORDER BY fact->>'observation_id') FROM broker_statements),'[]'::jsonb),
           'heating_annexes',COALESCE((SELECT jsonb_agg(fact ORDER BY fact->>'observation_id') FROM heating_annexes),'[]'::jsonb),
           'currency_totals',COALESCE((SELECT jsonb_agg(to_jsonb(totals) ORDER BY currency) FROM currency_totals totals),'[]'::jsonb),
           'payment_comparisons',COALESCE((SELECT jsonb_agg(comparison ORDER BY supplier_key,invoice_number) FROM payment_comparisons),'[]'::jsonb),
           'matched_unit_count',CASE WHEN source.question->>'kind'='incident_associations'
               THEN (SELECT COUNT(DISTINCT fact->>'unit') FROM incident_associations) ELSE NULL END,
           'broker_incident_reference_count',CASE WHEN source.question->>'kind'='incident_associations'
               THEN (SELECT COUNT(DISTINCT jsonb_build_array(fact->'broker_incident'->>'broker_key',fact->'broker_incident'->>'incident_reference')) FROM incident_associations) ELSE NULL END,
           'insurer_claim_reference_count',CASE WHEN source.question->>'kind'='incident_associations'
               THEN (SELECT COUNT(DISTINCT jsonb_build_array(fact->'claim'->>'insurer_key',fact->'claim'->>'claim_number')) FROM insurer_claims) ELSE NULL END,
           'annex_distinct_unit_count',CASE WHEN source.question->>'kind'='heating_annex_coverage'
               THEN (SELECT COUNT(*) FROM annex_units) ELSE NULL END,
           'refusals',COALESCE((SELECT jsonb_agg(code ORDER BY code) FROM refusals),'[]'::jsonb)
       ) AS answer,
       source.captured_at AS as_of
  FROM source"#
        .to_string()
}
