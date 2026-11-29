//! Operator-only fixed Mac baseline. This is not a general execution lane.

mod http;
pub(crate) mod store;

pub(crate) use http::router;

pub(crate) const SCHEMA: &str = "hsm.company_os.workspace_baseline_selftest.v1";
pub(crate) const BACKEND: &str = "hsm_operator_workspace_baseline_v1";
pub(crate) const TOOL: &str = "company_workspace_baseline_selftest";
pub(crate) const KIND: &str = "macos_seatbelt_fixed_fixture_v1";

#[cfg(test)]
mod tests;
