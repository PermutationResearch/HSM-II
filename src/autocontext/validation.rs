//! AutoContext Validation System
//!
//! Staged validation with rollback capabilities.
//! Ensures only validated knowledge persists.

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use tracing::{info, debug, warn};

use crate::autocontext::*;
use crate::autocontext::agent_loop::ValidationConfig;

/// Staged validator for ensuring quality before persistence
pub struct StagedValidator {
    config: ValidationConfig,
    /// Pending validations waiting for approval
    pending: HashMap<String, PendingValidation>,
    /// Validation history
    history: Vec<ValidationRecord>,
}

/// A validation waiting for approval
#[derive(Clone, Debug)]
pub struct PendingValidation {
    pub id: String,
    pub item_type: ValidationItemType,
    pub item: ValidationItem,
    pub proposed_at: u64,
    pub validation_stage: ValidationStage,
    pub test_results: Vec<TestResult>,
}

/// Type of item being validated
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub enum ValidationItemType {
    Playbook,
    Hint,
    Tool,
    Strategy,
}

/// Item being validated
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ValidationItem {
    Playbook(Playbook),
    Hint(Hint),
    // Tool(Tool),
    Strategy(Strategy),
}

/// Current stage in validation pipeline
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum ValidationStage {
    /// Initial proposal, awaiting tests
    Proposed,
    /// Unit tests passed
    UnitTestsPassed,
    /// Integration tests passed
    IntegrationTestsPassed,
    /// Staged validation passed
    StagedPassed,
    /// Fully approved
    Approved,
    /// Rejected
    Rejected(String),
}

/// Result of a validation test
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TestResult {
    pub test_name: String,
    pub passed: bool,
    pub details: String,
    pub timestamp: u64,
}

/// Record of a completed validation
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ValidationRecord {
    pub id: String,
    pub item_type: ValidationItemType,
    pub result: ValidationResult,
    pub stages_completed: Vec<ValidationStage>,
    pub completed_at: u64,
}

/// Final validation result
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ValidationResult {
    Approved,
    Rejected { reason: String, stage: ValidationStage },
    RolledBack { reason: String },
}

impl StagedValidator {
    pub fn new(config: ValidationConfig) -> Self {
        Self {
            config,
            pending: HashMap::new(),
            history: Vec::new(),
        }
    }

    /// Submit a new item for validation
    pub fn submit(&mut self, item: ValidationItem) -> String {
        let id = format!("val_{}", current_timestamp());
        let item_type = match &item {
            ValidationItem::Playbook(_) => ValidationItemType::Playbook,
            ValidationItem::Hint(_) => ValidationItemType::Hint,
            ValidationItem::Strategy(_) => ValidationItemType::Strategy,
        };

        let pending = PendingValidation {
            id: id.clone(),
            item_type,
            item,
            proposed_at: current_timestamp(),
            validation_stage: ValidationStage::Proposed,
            test_results: Vec::new(),
        };

        self.pending.insert(id.clone(), pending);
        debug!("Submitted {} for validation: {}", 
            match item_type {
                ValidationItemType::Playbook => "playbook",
                ValidationItemType::Hint => "hint",
                ValidationItemType::Tool => "tool",
                ValidationItemType::Strategy => "strategy",
            },
            id
        );

        id
    }

    /// Run unit tests on a pending validation
    pub async fn run_unit_tests(&mut self, validation_id: &str) -> Result<bool> {
        // First, get the item we need to test (without holding mutable borrow)
        let item = self.pending.get(validation_id)
            .map(|p| p.item.clone())
            .ok_or_else(|| anyhow::anyhow!("Validation not found: {}", validation_id))?;

        debug!("Running unit tests for {}", validation_id);

        // Run tests based on item type (this borrows self immutably)
        let tests_passed = match &item {
            ValidationItem::Playbook(playbook) => {
                self.test_playbook_structure(playbook).await
            }
            ValidationItem::Hint(hint) => {
                self.test_hint_validity(hint).await
            }
            ValidationItem::Strategy(strategy) => {
                self.test_strategy_completeness(strategy).await
            }
        };

        // Now get mutable borrow to update
        let pending = self.pending.get_mut(validation_id)
            .ok_or_else(|| anyhow::anyhow!("Validation not found: {}", validation_id))?;

        let result = TestResult {
            test_name: "unit_tests".to_string(),
            passed: tests_passed,
            details: if tests_passed { "All unit tests passed".to_string() } else { "Some tests failed".to_string() },
            timestamp: current_timestamp(),
        };

        pending.test_results.push(result);

        if tests_passed {
            pending.validation_stage = ValidationStage::UnitTestsPassed;
            debug!("Unit tests passed for {}", validation_id);
        } else {
            pending.validation_stage = ValidationStage::Rejected("Unit tests failed".to_string());
            warn!("Unit tests failed for {}", validation_id);
        }

        Ok(tests_passed)
    }

    /// Run integration tests in staged environment
    pub async fn run_integration_tests(&mut self, validation_id: &str, scenario: &Scenario) -> Result<bool> {
        // Check stage first
        let stage = self.pending.get(validation_id)
            .map(|p| p.validation_stage.clone())
            .ok_or_else(|| anyhow::anyhow!("Validation not found: {}", validation_id))?;

        if stage != ValidationStage::UnitTestsPassed {
            return Ok(false);
        }

        // Get item to test
        let item = self.pending.get(validation_id)
            .map(|p| p.item.clone())
            .ok_or_else(|| anyhow::anyhow!("Validation not found: {}", validation_id))?;

        debug!("Running integration tests for {}", validation_id);

        // Simulate integration test
        let tests_passed = match &item {
            ValidationItem::Playbook(playbook) => {
                self.test_playbook_execution(playbook, scenario).await
            }
            ValidationItem::Hint(hint) => {
                self.test_hint_relevance(hint, scenario).await
            }
            ValidationItem::Strategy(strategy) => {
                self.test_strategy_execution(strategy, scenario).await
            }
        };

        // Update results
        let pending = self.pending.get_mut(validation_id)
            .ok_or_else(|| anyhow::anyhow!("Validation not found: {}", validation_id))?;

        let result = TestResult {
            test_name: "integration_tests".to_string(),
            passed: tests_passed,
            details: if tests_passed { "Integration tests passed in staging".to_string() } else { "Integration tests failed".to_string() },
            timestamp: current_timestamp(),
        };

        pending.test_results.push(result);

        if tests_passed {
            pending.validation_stage = ValidationStage::IntegrationTestsPassed;
            debug!("Integration tests passed for {}", validation_id);
        } else {
            pending.validation_stage = ValidationStage::Rejected("Integration tests failed".to_string());
            warn!("Integration tests failed for {}", validation_id);
        }

        Ok(tests_passed)
    }

    /// Run staged validation before production
    pub async fn run_staged_validation(&mut self, validation_id: &str) -> Result<bool> {
        // Check stage first
        let stage = self.pending.get(validation_id)
            .map(|p| p.validation_stage.clone())
            .ok_or_else(|| anyhow::anyhow!("Validation not found: {}", validation_id))?;

        if stage != ValidationStage::IntegrationTestsPassed {
            return Ok(false);
        }

        debug!("Running staged validation for {}", validation_id);

        // Get test results (without mutable borrow)
        let staged_passed = self.pending.get(validation_id)
            .map(|p| p.test_results.iter().all(|r| r.passed))
            .unwrap_or(false);

        // Now update
        let pending = self.pending.get_mut(validation_id)
            .ok_or_else(|| anyhow::anyhow!("Validation not found: {}", validation_id))?;

        let result = TestResult {
            test_name: "staged_validation".to_string(),
            passed: staged_passed,
            details: if staged_passed { "Staged validation passed".to_string() } else { "Staged validation failed".to_string() },
            timestamp: current_timestamp(),
        };

        pending.test_results.push(result);

        if staged_passed {
            pending.validation_stage = ValidationStage::StagedPassed;
            debug!("Staged validation passed for {}", validation_id);
        } else {
            pending.validation_stage = ValidationStage::Rejected("Staged validation failed".to_string());
            warn!("Staged validation failed for {}", validation_id);
        }

        Ok(staged_passed)
    }

    /// Approve a pending validation
    pub fn approve(&mut self, validation_id: &str) -> Result<ValidationResult> {
        let pending = self.pending.remove(validation_id)
            .ok_or_else(|| anyhow::anyhow!("Validation not found: {}", validation_id))?;

        if pending.validation_stage == ValidationStage::StagedPassed ||
           pending.validation_stage == ValidationStage::IntegrationTestsPassed {
            
            let record = ValidationRecord {
                id: validation_id.to_string(),
                item_type: pending.item_type,
                result: ValidationResult::Approved,
                stages_completed: vec![
                    ValidationStage::Proposed,
                    ValidationStage::UnitTestsPassed,
                    ValidationStage::IntegrationTestsPassed,
                ],
                completed_at: current_timestamp(),
            };

            self.history.push(record);
            info!("Approved validation: {}", validation_id);

            Ok(ValidationResult::Approved)
        } else {
            // Put it back
            self.pending.insert(validation_id.to_string(), pending);
            Err(anyhow::anyhow!("Cannot approve: validation not ready"))
        }
    }

    /// Reject a pending validation
    pub fn reject(&mut self, validation_id: &str, reason: &str) -> Result<ValidationResult> {
        let pending = self.pending.remove(validation_id)
            .ok_or_else(|| anyhow::anyhow!("Validation not found: {}", validation_id))?;

        let stage = pending.validation_stage.clone();
        let record = ValidationRecord {
            id: validation_id.to_string(),
            item_type: pending.item_type,
            result: ValidationResult::Rejected {
                reason: reason.to_string(),
                stage: stage.clone(),
            },
            stages_completed: vec![stage],
            completed_at: current_timestamp(),
        };

        self.history.push(record);
        warn!("Rejected validation {}: {}", validation_id, reason);

        Ok(ValidationResult::Rejected {
            reason: reason.to_string(),
            stage: pending.validation_stage,
        })
    }

    /// Rollback a previously approved item
    pub fn rollback(&mut self, validation_id: &str, reason: &str) -> Result<()> {
        // In production, this would remove the item from production
        let record = ValidationRecord {
            id: validation_id.to_string(),
            item_type: ValidationItemType::Playbook, // Would need to look up actual type
            result: ValidationResult::RolledBack { reason: reason.to_string() },
            stages_completed: vec![],
            completed_at: current_timestamp(),
        };

        self.history.push(record);
        warn!("Rolled back validation {}: {}", validation_id, reason);

        Ok(())
    }

    /// Get validation status
    pub fn get_status(&self, validation_id: &str) -> Option<&PendingValidation> {
        self.pending.get(validation_id)
    }

    /// Get validation history
    pub fn get_history(&self) -> &[ValidationRecord] {
        &self.history
    }

    // Test implementations

    async fn test_playbook_structure(&self, playbook: &Playbook) -> bool {
        // Check playbook has required fields
        !playbook.name.is_empty() 
            && !playbook.strategy.approach.is_empty()
            && !playbook.strategy.steps.is_empty()
            && playbook.success_rate > 0.0
            && playbook.success_rate <= 1.0
    }

    async fn test_playbook_execution(&self, playbook: &Playbook, scenario: &Scenario) -> bool {
        // Simulate execution test
        // In production, this would actually execute the playbook
        let simulated_success = playbook.success_rate > 0.6;
        debug!("Simulated playbook execution: {}", 
            if simulated_success { "success" } else { "failure" });
        simulated_success
    }

    async fn test_hint_validity(&self, hint: &Hint) -> bool {
        !hint.trigger.is_empty() 
            && !hint.content.is_empty()
            && hint.confidence > 0.0
            && hint.confidence <= 1.0
    }

    async fn test_hint_relevance(&self, hint: &Hint, scenario: &Scenario) -> bool {
        // Check if hint is relevant to scenario
        let relevance_score = if scenario.description.to_lowercase()
            .contains(&hint.trigger.to_lowercase()) {
            0.8
        } else {
            0.4
        };
        
        relevance_score > 0.5
    }

    async fn test_strategy_completeness(&self, strategy: &Strategy) -> bool {
        !strategy.approach.is_empty()
            && !strategy.steps.is_empty()
            && !strategy.expected_outcomes.is_empty()
    }

    async fn test_strategy_execution(&self, strategy: &Strategy, scenario: &Scenario) -> bool {
        // Simulate strategy execution
        let step_count = strategy.steps.len();
        let has_validation = strategy.steps.iter().any(|s| s.validation_criteria.is_some());
        
        step_count >= 2 && has_validation
    }
}

/// Validation gate for integration with knowledge base
pub struct ValidationGate {
    validator: StagedValidator,
}

impl ValidationGate {
    pub fn new(config: ValidationConfig) -> Self {
        Self {
            validator: StagedValidator::new(config),
        }
    }

    /// Validate a playbook before adding to knowledge base
    pub async fn validate_playbook(&mut self, playbook: &Playbook, scenario: &Scenario) -> Result<bool> {
        let item = ValidationItem::Playbook(playbook.clone());
        let validation_id = self.validator.submit(item);

        // Run through all validation stages
        if !self.validator.run_unit_tests(&validation_id).await? {
            return Ok(false);
        }

        if !self.validator.run_integration_tests(&validation_id, scenario).await? {
            return Ok(false);
        }

        if !self.validator.run_staged_validation(&validation_id).await? {
            return Ok(false);
        }

        // Approve if all stages passed
        let result = self.validator.approve(&validation_id)?;
        
        Ok(matches!(result, ValidationResult::Approved))
    }

    /// Validate a hint before adding to knowledge base
    pub async fn validate_hint(&mut self, hint: &Hint, scenario: &Scenario) -> Result<bool> {
        let item = ValidationItem::Hint(hint.clone());
        let validation_id = self.validator.submit(item);

        if !self.validator.run_unit_tests(&validation_id).await? {
            return Ok(false);
        }

        if !self.validator.run_integration_tests(&validation_id, scenario).await? {
            return Ok(false);
        }

        let result = self.validator.approve(&validation_id)?;
        
        Ok(matches!(result, ValidationResult::Approved))
    }
}

fn current_timestamp() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_test_playbook() -> Playbook {
        Playbook {
            id: "test-pb".to_string(),
            name: "Test Playbook".to_string(),
            description: "For testing".to_string(),
            strategy: Strategy {
                approach: "Test approach".to_string(),
                steps: vec![
                    Step {
                        description: "Step 1".to_string(),
                        tool: Some("test_tool".to_string()),
                        validation_criteria: Some("Check result".to_string()),
                        timeout_secs: Some(60),
                    }
                ],
                expected_outcomes: vec!["Success".to_string()],
                failure_modes: vec!["Timeout".to_string()],
            },
            success_rate: 0.85,
            validation_count: 1,
            created_at: 1234567890,
            last_success_at: None,
            hints: vec![],
            tools: vec![],
            target_runtime: RuntimeTarget::Local,
        }
    }

    #[test]
    fn test_validation_stages() {
        let config = ValidationConfig::default();
        let mut validator = StagedValidator::new(config);
        
        let playbook = create_test_playbook();
        let item = ValidationItem::Playbook(playbook);
        let id = validator.submit(item);
        
        assert_eq!(validator.get_status(&id).unwrap().validation_stage, ValidationStage::Proposed);
    }

    #[test]
    fn test_validation_gate_creation() {
        let config = ValidationConfig::default();
        let _gate = ValidationGate::new(config);
    }
}
