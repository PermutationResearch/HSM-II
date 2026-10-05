//! JSON-LD export for company memory entries and `memory_edges`.
//!
//! Human-readable JSON with a stable `@context`; canonically mappable to RDF triples.
//! See `docs/company-os/knowledge-representation.md`.

use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

/// Published context IRI (also documented in-repo).
pub const CONTEXT_IRI: &str = "https://permute.ai/hsm-ii/context/v1";

pub fn memory_iri(memory_id: Uuid) -> String {
    format!("urn:hsm:memory:{memory_id}")
}

pub fn company_iri(company_id: Uuid) -> String {
    format!("urn:hsm:company:{company_id}")
}

pub fn edge_iri(edge_id: Uuid) -> String {
    format!("urn:hsm:memory-edge:{edge_id}")
}

pub fn agent_iri(agent_id: Uuid) -> String {
    format!("urn:hsm:company-agent:{agent_id}")
}

/// Inline JSON-LD @context (compact). Mirrors `docs/company-os/hsm-ii-context-v1.jsonld`.
pub fn context_document() -> Value {
    json!({
        "@context": {
            "@vocab": "https://permute.ai/hsm-ii/vocab/",
            "hsm": "https://permute.ai/hsm-ii/vocab/",
            "schema": "https://schema.org/",
            "xsd": "http://www.w3.org/2001/XMLSchema#",
            "id": "@id",
            "type": "@type",
            "MemoryEntry": "hsm:MemoryEntry",
            "MemoryEdge": "hsm:MemoryEdge",
            "HarnessPromotion": "hsm:HarnessPromotion",
            "GovernanceEvent": "hsm:GovernanceEvent",
            "title": "schema:name",
            "summaryL0": "hsm:summaryL0",
            "summaryL1": "hsm:summaryL1",
            "body": "schema:text",
            "scope": "hsm:scope",
            "contextKey": "hsm:contextKey",
            "artifactType": "hsm:artifactType",
            "relationType": "hsm:relationType",
            "confidence": "hsm:confidence",
            "fromMemory": { "@id": "hsm:fromMemory", "@type": "@id" },
            "toMemory": { "@id": "hsm:toMemory", "@type": "@id" },
            "company": { "@id": "hsm:company", "@type": "@id" },
            "supersedes": { "@id": "hsm:supersedes", "@type": "@id" },
            "agent": { "@id": "hsm:agent", "@type": "@id" },
            "tags": { "@id": "hsm:tags", "@container": "@set" },
            "createdAt": { "@id": "hsm:createdAt", "@type": "xsd:dateTime" },
            "updatedAt": { "@id": "hsm:updatedAt", "@type": "xsd:dateTime" },
            "version": "hsm:version",
            "isLatest": "hsm:isLatest",
            "entityType": "hsm:entityType",
            "entityId": "hsm:entityId",
            "source": "hsm:source",
            "kind": "hsm:memoryKind"
        }
    })
}

#[derive(Debug, sqlx::FromRow)]
struct MemoryJsonLdRow {
    id: Uuid,
    company_id: Uuid,
    scope: String,
    company_agent_id: Option<Uuid>,
    title: String,
    body: String,
    tags: Vec<String>,
    source: String,
    summary_l0: Option<String>,
    summary_l1: Option<String>,
    kind: String,
    context_key: Option<String>,
    artifact_type: Option<String>,
    entity_type: Option<String>,
    entity_id: Option<String>,
    supersedes_memory_id: Option<Uuid>,
    is_latest: bool,
    version: i32,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct EdgeJsonLdRow {
    id: Uuid,
    company_id: Uuid,
    from_memory_id: Uuid,
    to_memory_id: Uuid,
    relation_type: String,
    confidence: f32,
    metadata: sqlx::types::Json<Value>,
    created_at: DateTime<Utc>,
}

fn memory_entry_node(row: &MemoryJsonLdRow) -> Value {
    let mut node = json!({
        "@id": memory_iri(row.id),
        "@type": "MemoryEntry",
        "company": { "@id": company_iri(row.company_id) },
        "title": row.title,
        "scope": row.scope,
        "source": row.source,
        "kind": row.kind,
        "version": row.version,
        "isLatest": row.is_latest,
        "createdAt": row.created_at.to_rfc3339(),
        "updatedAt": row.updated_at.to_rfc3339(),
        "tags": row.tags,
    });
    if let Some(ref s0) = row.summary_l0 {
        node["summaryL0"] = json!(s0);
    }
    if let Some(ref s1) = row.summary_l1 {
        node["summaryL1"] = json!(s1);
    }
    if !row.body.is_empty() {
        node["body"] = json!(row.body);
    }
    if let Some(ref ck) = row.context_key {
        node["contextKey"] = json!(ck);
    }
    if let Some(ref at) = row.artifact_type {
        node["artifactType"] = json!(at);
    }
    if let Some(ref et) = row.entity_type {
        node["entityType"] = json!(et);
    }
    if let Some(ref eid) = row.entity_id {
        node["entityId"] = json!(eid);
    }
    if let Some(aid) = row.company_agent_id {
        node["agent"] = json!({ "@id": agent_iri(aid) });
    }
    if let Some(sup) = row.supersedes_memory_id {
        node["supersedes"] = json!({ "@id": memory_iri(sup) });
    }
    node
}

fn memory_edge_node(row: &EdgeJsonLdRow) -> Value {
    json!({
        "@id": edge_iri(row.id),
        "@type": "MemoryEdge",
        "company": { "@id": company_iri(row.company_id) },
        "relationType": row.relation_type,
        "confidence": row.confidence,
        "fromMemory": { "@id": memory_iri(row.from_memory_id) },
        "toMemory": { "@id": memory_iri(row.to_memory_id) },
        "createdAt": row.created_at.to_rfc3339(),
        "metadata": row.metadata.0,
    })
}

/// Build canonical JSON-LD document for one memory entry and incident edges.
pub async fn export_memory_jsonld(
    pool: &PgPool,
    company_id: Uuid,
    memory_id: Uuid,
) -> Result<Value, sqlx::Error> {
    let memory = sqlx::query_as::<_, MemoryJsonLdRow>(
        r#"SELECT id, company_id, scope, company_agent_id, title, body, tags, source,
                  summary_l0, summary_l1, kind, context_key, artifact_type,
                  entity_type, entity_id, supersedes_memory_id, is_latest, version,
                  created_at, updated_at
           FROM company_memory_entries
           WHERE company_id = $1 AND id = $2"#,
    )
    .bind(company_id)
    .bind(memory_id)
    .fetch_optional(pool)
    .await?;

    let Some(memory) = memory else {
        return Ok(json!(null));
    };

    let edges = sqlx::query_as::<_, EdgeJsonLdRow>(
        r#"SELECT id, company_id, from_memory_id, to_memory_id, relation_type,
                  confidence, metadata, created_at
           FROM memory_edges
           WHERE company_id = $1 AND (from_memory_id = $2 OR to_memory_id = $2)
           ORDER BY created_at ASC
           LIMIT 500"#,
    )
    .bind(company_id)
    .bind(memory_id)
    .fetch_all(pool)
    .await?;

    let mut graph = vec![memory_entry_node(&memory)];
    for edge in &edges {
        graph.push(memory_edge_node(edge));
    }

    Ok(json!({
        "@context": CONTEXT_IRI,
        "@id": memory_iri(memory_id),
        "@type": "MemoryEntry",
        "@graph": graph,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_has_memory_types() {
        let ctx = context_document();
        let inner = ctx.get("@context").unwrap();
        assert!(inner.get("MemoryEntry").is_some());
        assert!(inner.get("MemoryEdge").is_some());
    }

    #[test]
    fn iris_are_stable() {
        let id = Uuid::nil();
        assert_eq!(
            memory_iri(id),
            "urn:hsm:memory:00000000-0000-0000-0000-000000000000"
        );
    }
}
