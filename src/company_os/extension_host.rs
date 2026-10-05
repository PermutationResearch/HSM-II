//! Capability host boundary for extensions (Task 17).
//!
//! Extensions have NO direct filesystem/network/process access. Every effect
//! request enters as a typed [`CapabilityRequest`] and is mediated by a
//! deny-by-default [`HostPolicy`]: the capability must be granted (Task 16
//! grants), per-capability quotas must have headroom, and responses are capped.
//! Unknown capabilities fail closed. Prompt batching is a UX concern only —
//! it never substitutes for authorization.

use hsm_api_contract::surface::SurfaceDraft;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

/// Maximum bytes a capability response may return to an extension.
pub const DEFAULT_RESPONSE_CAP_BYTES: usize = 256 * 1024;

/// A typed request from an extension. There is no escape hatch: anything not
/// representable here cannot be requested.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "capability", rename_all = "snake_case")]
pub enum CapabilityRequest {
    /// Invoke a registered tool through the canonical ToolRegistry path.
    Tool { tool_name: String, arguments: Value },
    /// Run a command inside the sandbox provider (never a raw shell).
    Exec { argv: Vec<String> },
    /// Outbound HTTP through the shared guarded client (SSRF-checked).
    Http { method: String, url: String },
    /// Read the dialogue session window.
    Session { recent_turns: usize },
    /// Surface a UI prompt/notification to the operator.
    Ui { message: String },
    /// Publish a bounded declarative Surface for the authenticated extension
    /// run. The host validates its manifest declaration and tenant references.
    SurfacePublish {
        idempotency_key: String,
        content: SurfaceDraft,
    },
    /// Subscribe to or emit a host event.
    Event { topic: String },
}

impl CapabilityRequest {
    /// The grant name this request requires.
    pub fn required_grant(&self) -> &'static str {
        match self {
            Self::Tool { .. } => "tool:invoke",
            Self::Exec { .. } => "exec:sandbox",
            Self::Http { .. } => "http:request",
            Self::Session { .. } => "session:read",
            Self::Ui { .. } => "ui:prompt",
            Self::SurfacePublish { .. } => "ui:surface:publish",
            Self::Event { .. } => "event:bus",
        }
    }
}

/// Per-extension host policy: explicit grants, quotas, and response caps.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HostPolicy {
    /// Granted capability names (from the Task 16 trust record).
    pub grants: Vec<String>,
    /// Remaining invocations per capability name; absent = zero quota.
    pub quotas: HashMap<String, u64>,
    /// Response size cap in bytes.
    pub response_cap_bytes: usize,
}

impl HostPolicy {
    pub fn new(grants: Vec<String>, quotas: HashMap<String, u64>) -> Self {
        Self {
            grants,
            quotas,
            response_cap_bytes: DEFAULT_RESPONSE_CAP_BYTES,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "refusal", rename_all = "snake_case")]
pub enum HostRefusal {
    /// The capability was never granted — deny by default.
    NotGranted { required: String },
    /// Quota exhausted for this capability.
    QuotaExhausted { required: String },
    /// The request payload violates a mediation rule.
    MediationRejected { reason: String },
}

/// Admission decision for one capability request. Mutates the quota on admit.
pub fn admit_request(
    policy: &mut HostPolicy,
    request: &CapabilityRequest,
) -> Result<(), HostRefusal> {
    let required = request.required_grant();
    if !policy.grants.iter().any(|g| g == required) {
        return Err(HostRefusal::NotGranted {
            required: required.to_string(),
        });
    }
    // Mediation rules per capability.
    match request {
        CapabilityRequest::Exec { argv } => {
            if argv.is_empty() {
                return Err(HostRefusal::MediationRejected {
                    reason: "empty argv".into(),
                });
            }
            // Command mediation: no shell interpreters, ever.
            let program = argv[0].rsplit('/').next().unwrap_or(&argv[0]);
            if matches!(program, "sh" | "bash" | "zsh" | "fish" | "dash") {
                return Err(HostRefusal::MediationRejected {
                    reason: format!("shell interpreter `{program}` is not mediated"),
                });
            }
        }
        CapabilityRequest::Http { method, url } => {
            let method = method.to_ascii_uppercase();
            if !matches!(method.as_str(), "GET" | "HEAD" | "POST") {
                return Err(HostRefusal::MediationRejected {
                    reason: format!("http method {method} is not mediated"),
                });
            }
            if !url.starts_with("https://") {
                return Err(HostRefusal::MediationRejected {
                    reason: "only https URLs are mediated".into(),
                });
            }
        }
        CapabilityRequest::Session { recent_turns } => {
            if *recent_turns == 0 || *recent_turns > 200 {
                return Err(HostRefusal::MediationRejected {
                    reason: "session window must be 1..=200 turns".into(),
                });
            }
        }
        CapabilityRequest::Ui { message } => {
            if message.trim().is_empty() || message.len() > 16 * 1024 {
                return Err(HostRefusal::MediationRejected {
                    reason: "UI message must be 1..=16384 bytes".into(),
                });
            }
        }
        CapabilityRequest::Event { topic }
            if topic.is_empty()
                || topic.len() > 128
                || !topic.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b':' | b'/')
                }) =>
        {
            return Err(HostRefusal::MediationRejected {
                reason: "event topic must be 1..=128 safe ASCII bytes".into(),
            });
        }
        _ => {}
    }
    // Quota: absent means zero.
    let Some(remaining) = policy.quotas.get_mut(required) else {
        return Err(HostRefusal::QuotaExhausted {
            required: required.to_string(),
        });
    };
    if *remaining == 0 {
        return Err(HostRefusal::QuotaExhausted {
            required: required.to_string(),
        });
    }
    *remaining -= 1;
    Ok(())
}

/// Cap a capability response to the policy's byte budget, flagging truncation
/// explicitly (silent truncation reads as complete data).
pub fn cap_response(policy: &HostPolicy, response: &str) -> (String, bool) {
    if response.len() <= policy.response_cap_bytes {
        (response.to_string(), false)
    } else {
        let mut end = policy.response_cap_bytes;
        while !response.is_char_boundary(end) {
            end -= 1;
        }
        (response[..end].to_string(), true)
    }
}

/// Fail closed on capability names that do not deserialize into the typed set.
pub fn parse_request(raw: &Value) -> Result<CapabilityRequest, HostRefusal> {
    serde_json::from_value(raw.clone()).map_err(|e| HostRefusal::MediationRejected {
        reason: format!("unknown or malformed capability: {e}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn policy(grants: &[&str], quota: u64) -> HostPolicy {
        let quotas = grants.iter().map(|g| (g.to_string(), quota)).collect();
        HostPolicy::new(grants.iter().map(|g| g.to_string()).collect(), quotas)
    }

    #[test]
    fn ungranted_capabilities_are_denied_by_default() {
        let mut p = policy(&["session:read"], 5);
        let refused = admit_request(
            &mut p,
            &CapabilityRequest::Tool {
                tool_name: "bash".into(),
                arguments: json!({}),
            },
        );
        assert_eq!(
            refused,
            Err(HostRefusal::NotGranted {
                required: "tool:invoke".into()
            })
        );
    }

    #[test]
    fn quotas_deplete_and_then_refuse() {
        let mut p = policy(&["ui:prompt"], 2);
        let req = CapabilityRequest::Ui {
            message: "hi".into(),
        };
        admit_request(&mut p, &req).unwrap();
        admit_request(&mut p, &req).unwrap();
        assert_eq!(
            admit_request(&mut p, &req),
            Err(HostRefusal::QuotaExhausted {
                required: "ui:prompt".into()
            })
        );
    }

    #[test]
    fn granted_without_quota_is_still_refused() {
        let mut p = HostPolicy::new(vec!["event:bus".into()], HashMap::new());
        assert_eq!(
            admit_request(&mut p, &CapabilityRequest::Event { topic: "t".into() }),
            Err(HostRefusal::QuotaExhausted {
                required: "event:bus".into()
            })
        );
    }

    #[test]
    fn extension_surface_publication_requires_its_explicit_host_grant() {
        let content: SurfaceDraft = serde_json::from_value(json!({
            "schema":"hsm.company_os.surface.v0",
            "kind":"run_review",
            "title":"Review",
            "runId":"00000000-0000-4000-8000-000000000001",
            "tree":{"type":"text","key":"summary","text":"Ready"}
        }))
        .unwrap();
        let request = CapabilityRequest::SurfacePublish {
            idempotency_key: "review-v1".into(),
            content,
        };
        let mut denied = policy(&["ui:prompt"], 1);
        assert_eq!(
            admit_request(&mut denied, &request),
            Err(HostRefusal::NotGranted {
                required: "ui:surface:publish".into()
            })
        );

        let mut allowed = policy(&["ui:surface:publish"], 1);
        admit_request(&mut allowed, &request).unwrap();
        assert_eq!(allowed.quotas["ui:surface:publish"], 0);
    }

    #[test]
    fn exec_mediation_blocks_shell_interpreters() {
        let mut p = policy(&["exec:sandbox"], 5);
        for shell in ["bash", "/bin/sh", "zsh"] {
            let refused = admit_request(
                &mut p,
                &CapabilityRequest::Exec {
                    argv: vec![shell.to_string(), "-c".into(), "ls".into()],
                },
            );
            assert!(
                matches!(refused, Err(HostRefusal::MediationRejected { .. })),
                "{shell} must be refused"
            );
        }
        admit_request(
            &mut p,
            &CapabilityRequest::Exec {
                argv: vec!["rg".into(), "pattern".into()],
            },
        )
        .expect("mediated binary is allowed");
    }

    #[test]
    fn http_mediation_requires_https_and_safe_methods() {
        let mut p = policy(&["http:request"], 5);
        let insecure = CapabilityRequest::Http {
            method: "GET".into(),
            url: "http://example.com".into(),
        };
        assert!(matches!(
            admit_request(&mut p, &insecure),
            Err(HostRefusal::MediationRejected { .. })
        ));
        let bad_method = CapabilityRequest::Http {
            method: "DELETE".into(),
            url: "https://example.com".into(),
        };
        assert!(matches!(
            admit_request(&mut p, &bad_method),
            Err(HostRefusal::MediationRejected { .. })
        ));
        admit_request(
            &mut p,
            &CapabilityRequest::Http {
                method: "GET".into(),
                url: "https://example.com".into(),
            },
        )
        .expect("https GET is mediated");
    }

    #[test]
    fn ui_and_event_payloads_are_bounded_and_typed() {
        let mut ui = policy(&["ui:prompt"], 2);
        assert!(
            admit_request(
                &mut ui,
                &CapabilityRequest::Ui {
                    message: "operator prompt".into(),
                },
            )
            .is_ok()
        );
        assert!(matches!(
            admit_request(
                &mut ui,
                &CapabilityRequest::Ui {
                    message: " ".into(),
                },
            ),
            Err(HostRefusal::MediationRejected { .. })
        ));

        let mut events = policy(&["event:bus"], 2);
        assert!(
            admit_request(
                &mut events,
                &CapabilityRequest::Event {
                    topic: "extension.ready/v1".into(),
                },
            )
            .is_ok()
        );
        assert!(matches!(
            admit_request(
                &mut events,
                &CapabilityRequest::Event {
                    topic: "unsafe topic".into(),
                },
            ),
            Err(HostRefusal::MediationRejected { .. })
        ));
    }

    #[test]
    fn unknown_capability_fails_closed() {
        let raw = json!({ "capability": "filesystem_direct", "path": "/etc/passwd" });
        assert!(matches!(
            parse_request(&raw),
            Err(HostRefusal::MediationRejected { .. })
        ));
    }

    #[test]
    fn responses_are_capped_with_explicit_truncation_flag() {
        let mut p = policy(&["session:read"], 1);
        p.response_cap_bytes = 8;
        let (body, truncated) = cap_response(&p, "0123456789abcdef");
        assert_eq!(body, "01234567");
        assert!(truncated);
        let (body, truncated) = cap_response(&p, "tiny");
        assert_eq!(body, "tiny");
        assert!(!truncated);
    }
}
