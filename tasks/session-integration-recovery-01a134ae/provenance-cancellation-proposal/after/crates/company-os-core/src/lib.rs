//! Company OS domain and ledger services.
//!
//! This crate sits above the reusable agent runtime. It deliberately owns
//! product concepts such as tenancy, canonical operator identity, Postgres
//! ledger bootstrap, and operator policy while remaining independent of HTTP,
//! concrete worker transports, and the root `hyper-stigmergy` composition
//! crate.

pub mod ack;
pub mod acp_session;
pub mod application_functions;
pub mod application_models;
pub mod cluster_roles;
pub mod command_ledger;
pub mod command_registry;
pub mod company_op;
pub mod contract_regeneration;
pub mod credential_boundary;
pub mod database;
pub mod decision_episode;
pub mod decision_episode_store;
pub mod decision_learning_consumer;
pub mod deployment_profile;
pub mod dialogue_receipts;
pub mod escalation;
pub mod execution_state;
pub mod execution_state_eval;
pub mod governed_analytics;
pub mod governed_intelligence;
pub mod guardrail_contract;
pub mod identity;
pub mod improvement_episode;
pub mod improvement_episode_store;
pub mod inventory_pilot_episode;
pub mod memory_consolidation;
pub mod migration_history;
pub mod migration_profile;
mod migration_profile_provenance;
pub mod migration_provenance;
mod provenance_git;
pub mod pack;
pub mod run_advisor;
pub mod run_launch;
pub mod runtime_policy;
pub mod step_policy;
pub mod subagent_close;
pub mod task_admission;
pub mod task_type;
pub mod tenant;
pub mod thin_status;
pub mod trigger_check;
pub mod wait_condition;
pub mod workflow_definition;
pub mod workflow_frame;
