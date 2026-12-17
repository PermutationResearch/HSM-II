//! Stable Company OS HTTP route contracts used by server composition and clients.

pub const EXECUTE_WORKER_PATH: &str = "/api/company/tasks/:task_id/execute-worker";
pub const RUN_TELEMETRY_PATH: &str = "/api/company/tasks/:task_id/run-telemetry";
pub const COMPANY_CONTROL_V2_QUERY_PATH: &str = "/api/company/control/v2/query";
pub const COMPANY_CONTROL_V2_COMMAND_PATH: &str = "/api/company/control/v2/command";
pub const COMPANY_RUNTIME_CHAT_PATH: &str =
    "/api/company/companies/:company_id/runtime/v1/chat/completions";
pub const EXECUTOR_ELICITATION_RESPONSE_PATH: &str =
    "/api/company/companies/:company_id/agent-runs/:run_id/interactions/:resume_token/respond";
pub const AGENT_RUN_RESUME_PATH: &str =
    "/api/company/companies/:company_id/agent-runs/:run_id/resume";
pub const DECISION_EPISODES_PATH: &str = "/api/company/companies/:company_id/decision-episodes";
pub const DECISION_EPISODE_PATH: &str =
    "/api/company/companies/:company_id/decision-episodes/:episode_id";
pub const DECISION_EPISODE_COMMANDS_PATH: &str =
    "/api/company/companies/:company_id/decision-episodes/:episode_id/commands";
pub const DECISION_EPISODE_CODEX_RECOMMENDATION_PATH: &str =
    "/api/company/companies/:company_id/decision-episodes/:episode_id/recommend-with-codex";
pub const DECISION_EPISODE_STORY_PATH: &str =
    "/api/company/companies/:company_id/decision-episodes/:episode_id/story";
pub const DECISION_OUTCOME_REQUESTS_PATH: &str =
    "/api/company/companies/:company_id/decision-episodes/outcome-requests";
pub const DECISION_EPISODE_OUTCOMES_PATH: &str =
    "/api/company/companies/:company_id/decision-episodes/:episode_id/outcomes";
pub const DECISION_EPISODE_EXECUTIONS_PATH: &str =
    "/api/company/companies/:company_id/decision-episodes/:episode_id/executions";
pub const DECISION_EPISODE_SETTLEMENTS_PATH: &str =
    "/api/company/companies/:company_id/decision-episodes/:episode_id/settlements";
pub const IMPROVEMENT_EPISODES_PATH: &str =
    "/api/company/companies/:company_id/improvement-episodes";
pub const QUALIFIED_DECISION_LEARNINGS_PATH: &str =
    "/api/company/companies/:company_id/decision-learnings/qualified";
pub const IMPROVEMENT_EPISODE_PATH: &str =
    "/api/company/companies/:company_id/improvement-episodes/:episode_id";
pub const IMPROVEMENT_EPISODE_EVALUATIONS_PATH: &str =
    "/api/company/companies/:company_id/improvement-episodes/:episode_id/evaluations";
pub const IMPROVEMENT_EPISODE_PROMOTIONS_PATH: &str =
    "/api/company/companies/:company_id/improvement-episodes/:episode_id/promotions";
pub const IMPROVEMENT_EPISODE_SUCCESSORS_PATH: &str =
    "/api/company/companies/:company_id/improvement-episodes/:episode_id/successors";

#[cfg(test)]
mod tests {
    use super::{
        COMPANY_CONTROL_V2_COMMAND_PATH, COMPANY_CONTROL_V2_QUERY_PATH, DECISION_EPISODES_PATH,
        DECISION_EPISODE_COMMANDS_PATH, DECISION_EPISODE_EXECUTIONS_PATH,
        DECISION_EPISODE_OUTCOMES_PATH, DECISION_EPISODE_PATH, DECISION_EPISODE_SETTLEMENTS_PATH,
        DECISION_EPISODE_STORY_PATH, DECISION_OUTCOME_REQUESTS_PATH, IMPROVEMENT_EPISODES_PATH,
        IMPROVEMENT_EPISODE_EVALUATIONS_PATH, IMPROVEMENT_EPISODE_PATH,
        IMPROVEMENT_EPISODE_PROMOTIONS_PATH, IMPROVEMENT_EPISODE_SUCCESSORS_PATH,
        QUALIFIED_DECISION_LEARNINGS_PATH,
    };

    #[test]
    fn control_v2_paths_are_stable() {
        assert_eq!(
            COMPANY_CONTROL_V2_QUERY_PATH,
            "/api/company/control/v2/query"
        );
        assert_eq!(
            COMPANY_CONTROL_V2_COMMAND_PATH,
            "/api/company/control/v2/command"
        );
    }

    #[test]
    fn decision_episode_paths_are_stable() {
        assert_eq!(
            DECISION_EPISODES_PATH,
            "/api/company/companies/:company_id/decision-episodes"
        );
        assert_eq!(
            DECISION_EPISODE_PATH,
            "/api/company/companies/:company_id/decision-episodes/:episode_id"
        );
        assert_eq!(
            DECISION_EPISODE_COMMANDS_PATH,
            "/api/company/companies/:company_id/decision-episodes/:episode_id/commands"
        );
        assert_eq!(
            DECISION_EPISODE_STORY_PATH,
            "/api/company/companies/:company_id/decision-episodes/:episode_id/story"
        );
        assert_eq!(
            DECISION_OUTCOME_REQUESTS_PATH,
            "/api/company/companies/:company_id/decision-episodes/outcome-requests"
        );
        assert_eq!(
            DECISION_EPISODE_OUTCOMES_PATH,
            "/api/company/companies/:company_id/decision-episodes/:episode_id/outcomes"
        );
        assert_eq!(
            DECISION_EPISODE_EXECUTIONS_PATH,
            "/api/company/companies/:company_id/decision-episodes/:episode_id/executions"
        );
        assert_eq!(
            DECISION_EPISODE_SETTLEMENTS_PATH,
            "/api/company/companies/:company_id/decision-episodes/:episode_id/settlements"
        );
    }

    #[test]
    fn improvement_episode_paths_are_stable() {
        assert_eq!(
            QUALIFIED_DECISION_LEARNINGS_PATH,
            "/api/company/companies/:company_id/decision-learnings/qualified"
        );
        assert_eq!(
            IMPROVEMENT_EPISODES_PATH,
            "/api/company/companies/:company_id/improvement-episodes"
        );
        assert_eq!(
            IMPROVEMENT_EPISODE_PATH,
            "/api/company/companies/:company_id/improvement-episodes/:episode_id"
        );
        assert_eq!(
            IMPROVEMENT_EPISODE_EVALUATIONS_PATH,
            "/api/company/companies/:company_id/improvement-episodes/:episode_id/evaluations"
        );
        assert_eq!(
            IMPROVEMENT_EPISODE_PROMOTIONS_PATH,
            "/api/company/companies/:company_id/improvement-episodes/:episode_id/promotions"
        );
        assert_eq!(
            IMPROVEMENT_EPISODE_SUCCESSORS_PATH,
            "/api/company/companies/:company_id/improvement-episodes/:episode_id/successors"
        );
    }
}
