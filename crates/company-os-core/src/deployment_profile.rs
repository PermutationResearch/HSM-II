//! Canonical Company OS deployment-profile boundary.

use std::fmt;

pub const COMPANY_OS_DEPLOYMENT_PROFILE_ENV: &str = "HSM_COMPANY_OS_DEPLOYMENT_PROFILE";

/// One runtime and authority system, with a narrow reporting-only deployment profile.
///
/// `Operational` is intentionally the default: enabling Governed Analytics must be an explicit
/// deployment decision and must never silently remove existing Company OS capabilities.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompanyOsDeploymentProfile {
    Operational,
    GovernedAnalytics,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeploymentProfileError {
    UnknownProfile(String),
}

impl fmt::Display for DeploymentProfileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownProfile(value) => write!(
                formatter,
                "unknown Company OS deployment profile {value:?}; expected operational or governed-analytics"
            ),
        }
    }
}

impl std::error::Error for DeploymentProfileError {}

impl CompanyOsDeploymentProfile {
    pub fn parse(value: Option<&str>) -> Result<Self, DeploymentProfileError> {
        match value.map(str::trim).filter(|value| !value.is_empty()) {
            None | Some("operational") => Ok(Self::Operational),
            Some("governed-analytics") => Ok(Self::GovernedAnalytics),
            Some(other) => Err(DeploymentProfileError::UnknownProfile(other.to_string())),
        }
    }

    pub fn from_environment() -> Result<Self, DeploymentProfileError> {
        Self::parse(
            std::env::var(COMPANY_OS_DEPLOYMENT_PROFILE_ENV)
                .ok()
                .as_deref(),
        )
    }

    pub const fn permits_operational_mutations(self) -> bool {
        matches!(self, Self::Operational)
    }

    pub const fn permits_automatic_provider_failover(self) -> bool {
        matches!(self, Self::Operational)
    }

    pub const fn requires_approved_analytics_queries(self) -> bool {
        // The operational profile keeps its mutation and provider capabilities, but arbitrary
        // SQL is not one of them: ordinary company tables rely on explicit tenant predicates
        // rather than universal RLS. Both profiles therefore use the exact approved-query lane.
        true
    }

    /// Whether a model-facing runtime registry may expose this tool.
    ///
    /// Governed Analytics exposes bounded compiler draft authoring and exact approved-query
    /// execution, pinned semantic-contract metadata and session-scoped output recall. It exposes
    /// no human approval, general mutation, filesystem, shell, discovery, communication, network,
    /// or raw-query tools.
    pub fn permits_model_tool(self, tool_name: &str) -> bool {
        match self {
            Self::Operational => true,
            Self::GovernedAnalytics => {
                matches!(
                    tool_name,
                    "company_sql_query"
                        | "company_analytics_compile"
                        | "company_analytics_contract_get"
                        | "recall_tool_output"
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CompanyOsDeploymentProfile, DeploymentProfileError};

    #[test]
    fn operational_is_the_default_and_preserves_general_capabilities() {
        let profile = CompanyOsDeploymentProfile::parse(None).expect("default profile");

        assert_eq!(profile, CompanyOsDeploymentProfile::Operational);
        assert!(profile.permits_operational_mutations());
        assert!(profile.permits_automatic_provider_failover());
        assert!(profile.requires_approved_analytics_queries());
        assert!(profile.permits_model_tool("bash"));
        assert!(profile.permits_model_tool("company_create_task"));
        assert!(profile.permits_model_tool("company_sql_query"));
        assert!(profile.permits_model_tool("company_analytics_compile"));
        assert!(profile.permits_model_tool("company_analytics_contract_get"));
        assert!(profile.permits_model_tool("recall_tool_output"));
    }

    #[test]
    fn governed_analytics_applies_reporting_controls_only_to_that_profile() {
        let profile = CompanyOsDeploymentProfile::parse(Some("governed-analytics"))
            .expect("governed analytics profile");

        assert_eq!(profile, CompanyOsDeploymentProfile::GovernedAnalytics);
        assert!(!profile.permits_operational_mutations());
        assert!(!profile.permits_automatic_provider_failover());
        assert!(profile.requires_approved_analytics_queries());
        assert!(profile.permits_model_tool("company_sql_query"));
        assert!(profile.permits_model_tool("company_analytics_compile"));
        assert!(profile.permits_model_tool("company_analytics_contract_get"));
        assert!(profile.permits_model_tool("recall_tool_output"));
        for forbidden in [
            "company_create_task",
            "company_analytics_review",
            "write_file",
            "bash",
            "company_schema_search",
            "web_search",
            "company_agent_mail_send",
            "execute_tools_batch",
        ] {
            assert!(
                !profile.permits_model_tool(forbidden),
                "Governed Analytics must hide and refuse {forbidden}"
            );
        }
    }

    #[test]
    fn every_deployment_profile_requires_approved_analytics_queries() {
        for profile in [
            CompanyOsDeploymentProfile::Operational,
            CompanyOsDeploymentProfile::GovernedAnalytics,
        ] {
            assert!(
                profile.requires_approved_analytics_queries(),
                "{profile:?} must never expose caller-provided SQL"
            );
        }
    }

    #[test]
    fn unknown_profile_values_fail_closed_instead_of_silently_changing_authority() {
        assert_eq!(
            CompanyOsDeploymentProfile::parse(Some("regulated-ish")),
            Err(DeploymentProfileError::UnknownProfile(
                "regulated-ish".to_string()
            ))
        );
    }
}
