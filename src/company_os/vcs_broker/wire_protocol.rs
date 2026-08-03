use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::VCS_BROKER_PROTOCOL_VERSION;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum VcsBrokerResponseStatus {
    Success,
    Error,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct VcsBrokerResponse {
    protocol_version: u16,
    request_id: Uuid,
    status: VcsBrokerResponseStatus,
    workspace_slug: Option<String>,
    content_digest: Option<String>,
    vcs_commit_id: Option<String>,
    vcs_change_id: Option<String>,
    review_artifact_id: Option<Uuid>,
    error_class: Option<String>,
}

impl VcsBrokerResponse {
    pub fn from_json(value: serde_json::Value) -> Result<Self, String> {
        let response: Self = serde_json::from_value(value)
            .map_err(|error| format!("VCS broker response schema is invalid: {error}"))?;
        response.validate()?;
        Ok(response)
    }

    pub(super) fn success(
        request_id: Uuid,
        workspace_slug: &str,
        content_digest: &str,
        vcs_commit_id: &str,
        vcs_change_id: Option<&str>,
    ) -> Result<Self, String> {
        let response = Self {
            protocol_version: VCS_BROKER_PROTOCOL_VERSION,
            request_id,
            status: VcsBrokerResponseStatus::Success,
            workspace_slug: Some(workspace_slug.to_string()),
            content_digest: Some(content_digest.to_string()),
            vcs_commit_id: Some(vcs_commit_id.to_string()),
            vcs_change_id: vcs_change_id.map(str::to_string),
            review_artifact_id: None,
            error_class: None,
        };
        response.validate()?;
        Ok(response)
    }

    pub(super) fn error(request_id: Uuid, error_class: &str) -> Result<Self, String> {
        let response = Self {
            protocol_version: VCS_BROKER_PROTOCOL_VERSION,
            request_id,
            status: VcsBrokerResponseStatus::Error,
            workspace_slug: None,
            content_digest: None,
            vcs_commit_id: None,
            vcs_change_id: None,
            review_artifact_id: None,
            error_class: Some(error_class.to_string()),
        };
        response.validate()?;
        Ok(response)
    }

    pub(super) fn review_success(
        request_id: Uuid,
        workspace_slug: &str,
        content_digest: &str,
        vcs_commit_id: &str,
        vcs_change_id: Option<&str>,
        review_artifact_id: Uuid,
    ) -> Result<Self, String> {
        let mut response = Self::success(
            request_id,
            workspace_slug,
            content_digest,
            vcs_commit_id,
            vcs_change_id,
        )?;
        response.review_artifact_id = Some(review_artifact_id);
        response.validate()?;
        Ok(response)
    }

    #[cfg(test)]
    pub(super) fn success_for_test(
        request_id: Uuid,
        workspace_slug: &str,
        content_digest: &str,
        vcs_commit_id: &str,
        vcs_change_id: Option<&str>,
    ) -> Self {
        Self::success(
            request_id,
            workspace_slug,
            content_digest,
            vcs_commit_id,
            vcs_change_id,
        )
        .unwrap()
    }

    pub(super) fn validate(&self) -> Result<(), String> {
        if self.protocol_version != VCS_BROKER_PROTOCOL_VERSION || self.request_id.is_nil() {
            return Err("VCS broker response identity is invalid".to_string());
        }
        match self.status {
            VcsBrokerResponseStatus::Success => {
                let workspace_slug = self.workspace_slug.as_deref().unwrap_or_default();
                let digest = self.content_digest.as_deref().unwrap_or_default();
                let commit = self.vcs_commit_id.as_deref().unwrap_or_default();
                if workspace_slug.is_empty()
                    || workspace_slug.len() > 256
                    || !workspace_slug.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')
                    })
                    || digest.len() != 64
                    || !digest
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
                    || !matches!(commit.len(), 40 | 64)
                    || !commit.bytes().all(|byte| byte.is_ascii_hexdigit())
                    || self
                        .vcs_change_id
                        .as_ref()
                        .is_some_and(|change| change.is_empty() || change.len() > 128)
                    || self.review_artifact_id.is_some_and(|id| id.is_nil())
                    || self.error_class.is_some()
                {
                    return Err("VCS broker success response is invalid".to_string());
                }
            }
            VcsBrokerResponseStatus::Error => {
                let error_class = self.error_class.as_deref().unwrap_or_default();
                if self.workspace_slug.is_some()
                    || self.content_digest.is_some()
                    || self.vcs_commit_id.is_some()
                    || self.vcs_change_id.is_some()
                    || self.review_artifact_id.is_some()
                    || error_class.is_empty()
                    || error_class.len() > 64
                    || !error_class.bytes().all(|byte| {
                        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_'
                    })
                {
                    return Err("VCS broker error response is invalid".to_string());
                }
            }
        }
        Ok(())
    }

    pub fn request_id(&self) -> Uuid {
        self.request_id
    }

    pub fn is_success(&self) -> bool {
        self.status == VcsBrokerResponseStatus::Success
    }

    pub fn workspace_slug(&self) -> Option<&str> {
        self.workspace_slug.as_deref()
    }

    pub fn content_digest(&self) -> Option<&str> {
        self.content_digest.as_deref()
    }

    pub fn vcs_commit_id(&self) -> Option<&str> {
        self.vcs_commit_id.as_deref()
    }

    pub fn vcs_change_id(&self) -> Option<&str> {
        self.vcs_change_id.as_deref()
    }

    pub fn review_artifact_id(&self) -> Option<Uuid> {
        self.review_artifact_id
    }

    pub fn error_class(&self) -> Option<&str> {
        self.error_class.as_deref()
    }
}
