/// TypeQL schema for the HSM knowledge graph.
///
/// Three semantic layers:
///   1. Agent ontology   — agents, skills, capabilities, org hierarchy
///   2. Memory hypergraph — n-ary memory relations replacing the fixed-8-type Postgres edge table
///   3. Promise graph     — multi-agent coordination via promise theory (Mark Burgess)
pub const HSM_SCHEMA: &str = r#"
define

  # ─────────────────────────────── ATTRIBUTES ────────────────────────────────

  attribute hsm-id, value string;
  attribute company-id, value string;

  # Agent attributes
  attribute agent-name, value string;
  attribute agent-role, value string;
  attribute agent-status, value string;
  attribute budget-cents, value integer;

  # Task attributes
  attribute task-title, value string;
  attribute task-status, value string;
  attribute task-priority, value integer;

  # Memory attributes
  attribute memory-content, value string;
  attribute memory-network, value string;       # WorldFacts | Experiences | EntitySummaries | Beliefs
  attribute memory-importance, value double;

  # Relation/edge attributes (used on relations themselves)
  attribute relation-kind, value string;        # updates | extends | derives | contradicts | supports | supersedes | related
  attribute confidence, value double;
  attribute score, value double;

  # Skill / capability attributes
  attribute skill-name, value string;
  attribute proficiency, value double;
  attribute attempt-count, value integer;
  attribute success-count, value integer;

  # Tool attributes
  attribute tool-key, value string;
  attribute tool-display-name, value string;

  # Promise attributes
  attribute promise-content, value string;
  attribute promise-status, value string;       # pending | kept | broken
  attribute resolved-at, value datetime;

  # Shared temporal attributes
  attribute created-at, value datetime;
  attribute valid-from, value datetime;
  attribute valid-to, value datetime;

  # ──────────────────────────────── ENTITIES ─────────────────────────────────

  entity agent,
    owns hsm-id @key,
    owns company-id,
    owns agent-name,
    owns agent-role,
    owns agent-status,
    owns budget-cents,
    plays supervises:superior,
    plays supervises:subordinate,
    plays makes-promise:promisor,
    plays receives-promise:promisee,
    plays delegates-task:delegator,
    plays assigned-to:assignee,
    plays has-skill:agent-side;

  entity task,
    owns hsm-id @key,
    owns company-id,
    owns task-title,
    owns task-status,
    owns task-priority,
    owns created-at,
    plays delegates-task:task-node,
    plays assigned-to:task-node,
    plays spawned-from:child-task,
    plays spawned-from:parent-task;

  entity memory-item,
    owns hsm-id @key,
    owns company-id,
    owns memory-content,
    owns memory-network,
    owns memory-importance,
    owns created-at,
    owns valid-from,
    owns valid-to,
    plays memory-link:source,
    plays memory-link:target;

  entity tool-asset,
    owns tool-key @key,
    owns company-id,
    owns tool-display-name;

  entity skill-type,
    owns skill-name @key,
    plays has-skill:skill-side,
    plays sub-skill:parent-skill,
    plays sub-skill:child-skill;

  entity promise,
    owns hsm-id @key,
    owns company-id,
    owns promise-content,
    owns promise-status,
    owns created-at,
    owns resolved-at,
    plays makes-promise:promise-node,
    plays receives-promise:promise-node;

  # ─────────────────────────────── RELATIONS ─────────────────────────────────

  # Org hierarchy (reporting chain)
  relation supervises,
    relates superior,
    relates subordinate;

  # Hypergraph memory edge — n-ary, typed, confidence-weighted
  # This replaces the fixed-8-type Postgres memory_edges table with a fully
  # polymorphic relation that can carry additional participants in the future.
  relation memory-link,
    relates source,
    relates target,
    owns relation-kind,
    owns confidence,
    owns created-at;

  # Promise theory: promisor makes a promise
  relation makes-promise,
    relates promisor,
    relates promise-node;

  # Promise theory: promisee receives a promise
  relation receives-promise,
    relates promisee,
    relates promise-node;

  # Task delegation (who handed off what, with what confidence)
  relation delegates-task,
    relates delegator,
    relates task-node,
    owns confidence,
    owns created-at;

  # Task assignment (who is responsible, with delegation score)
  relation assigned-to,
    relates assignee,
    relates task-node,
    owns score,
    owns created-at;

  # Task lineage (spawned from parent task)
  relation spawned-from,
    relates child-task,
    relates parent-task;

  # Agent capability profile (proficiency + track record per skill)
  relation has-skill,
    relates agent-side,
    relates skill-side,
    owns proficiency,
    owns attempt-count,
    owns success-count;

  # Skill taxonomy (inheritance/specialisation)
  relation sub-skill,
    relates parent-skill,
    relates child-skill;
"#;

/// Idempotently apply the HSM schema to a TypeDB database.
/// Uses a Schema transaction; safe to call on an existing database — TypeDB
/// `define` is additive and will not destroy existing data.
pub async fn apply_schema(
    driver: &typedb_driver::TypeDBDriver,
    db_name: &str,
) -> anyhow::Result<()> {
    use typedb_driver::TransactionType;

    let tx = driver
        .transaction(db_name, TransactionType::Schema)
        .await
        .map_err(|e| anyhow::anyhow!("TypeDB schema tx open: {e}"))?;

    tx.query(HSM_SCHEMA)
        .await
        .map_err(|e| anyhow::anyhow!("TypeDB schema define: {e}"))?;

    tx.commit()
        .await
        .map_err(|e| anyhow::anyhow!("TypeDB schema commit: {e}"))?;

    Ok(())
}
