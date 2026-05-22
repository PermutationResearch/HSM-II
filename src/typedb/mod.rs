//! TypeDB integration — polymorphic knowledge graph for agent ontology,
//! hypergraph memory, and promise-based multi-agent coordination.
//!
//! # Architecture
//!
//! TypeDB sits alongside Postgres as a **complementary semantic layer**:
//!
//! ```text
//!  ┌─────────────────────────────────────────────────────────────┐
//!  │  HSM Agent System                                           │
//!  │                                                             │
//!  │  Postgres (operational)     TypeDB (semantic/reasoning)     │
//!  │  ─────────────────────      ──────────────────────────────  │
//!  │  agent runs, approvals  →   agent ontology + skill graph    │
//!  │  memory content (text)  →   memory hypergraph (structure)   │
//!  │  task JSONB             →   promise + delegation graph      │
//!  │  tool catalog JSONB     →   capability inheritance tree     │
//!  └─────────────────────────────────────────────────────────────┘
//! ```
//!
//! Postgres remains the source-of-truth for operational data; TypeDB provides
//! the polymorphic type system, n-ary hyperedges, and schema-enforced reasoning
//! that Postgres lacks.
//!
//! # Quick start
//!
//! ```rust,no_run
//! use hyper_stigmergy::typedb::TypeDbClient;
//!
//! # async fn example() -> anyhow::Result<()> {
//! let client = TypeDbClient::from_env().await?;
//!
//! // Sync an agent
//! hyper_stigmergy::typedb::agent_graph::upsert_agent(
//!     &client,
//!     uuid::Uuid::new_v4(),
//!     uuid::Uuid::new_v4(),
//!     "CEO",
//!     "chief-executive",
//!     "active",
//!     Some(500_000),
//! ).await?;
//! # Ok(())
//! # }
//! ```
//!
//! # Environment variables
//!
//! | Variable          | Default            | Description                     |
//! |-------------------|--------------------|---------------------------------|
//! | `TYPEDB_ADDRESS`  | `127.0.0.1:1729`   | TypeDB server address           |
//! | `TYPEDB_USERNAME` | `admin`            | TypeDB username                 |
//! | `TYPEDB_PASSWORD` | `password`         | TypeDB password                 |
//! | `TYPEDB_DATABASE` | `hsm-knowledge`    | Database name                   |

pub mod agent_graph;
pub mod client;
pub mod memory_graph;
pub mod promise_graph;
pub mod schema;

pub use client::TypeDbClient;
