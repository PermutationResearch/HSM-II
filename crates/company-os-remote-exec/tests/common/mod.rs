//! Shared setup: a signing key held by the "host", a sandbox booted by the
//! local provider, and a run grant bound to it.

#![allow(dead_code)]

use company_os_remote_exec::{
    LocalProcessProvider, MemoryEntry, MemoryProjection, RateCard, Sandbox, SandboxProvider,
    SandboxShape, SandboxSpec,
};
use company_os_run_capability::{issue, verifying_key_from_signing_key, GrantRequest, SignedGrant};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub const HOST_SIGNING_KEY: [u8; 32] = *b"host-run-capability-signing-key!";
pub const OTHER_SIGNING_KEY: [u8; 32] = *b"some-other-host-signing-key-1234";

pub const SHAPE: SandboxShape = SandboxShape {
    vcpus: 2,
    memory_mib: 2048,
};

pub struct Run {
    pub company_id: Uuid,
    pub run_id: Uuid,
    pub memory: MemoryProjection,
}

impl Run {
    pub fn new() -> Self {
        let company_id = Uuid::new_v4();
        let run_id = Uuid::new_v4();
        let memory = MemoryProjection::new(
            company_id,
            run_id,
            vec![MemoryEntry {
                id: "mem-1".into(),
                scope: "shared".into(),
                content: "Invoices over 5k need two approvers".into(),
                provenance: "company_memory:mem-1".into(),
            }],
        );
        Self {
            company_id,
            run_id,
            memory,
        }
    }

    /// What the host asks a provider for: this run's memory and the host
    /// verifying key, no egress.
    pub fn spec(&self) -> SandboxSpec {
        SandboxSpec {
            company_id: self.company_id,
            run_id: self.run_id,
            shape: SHAPE,
            memory: self.memory.clone(),
            verifying_key: verifying_key_from_signing_key(&HOST_SIGNING_KEY)
                .expect("verifying key"),
            max_lifetime: Duration::from_secs(300),
            egress_allow: Vec::new(),
        }
    }

    pub fn provision(&self) -> Box<dyn Sandbox> {
        let provider = LocalProcessProvider::new(
            env!("CARGO_BIN_EXE_company-os-remote-execd"),
            RateCard::E2B_2026_09,
        );
        provider
            .provision(&self.spec())
            .expect("local sandbox should boot")
    }

    /// A grant for this run, signed by `key`, covering `workspace`.
    pub fn grant(&self, key: &[u8; 32], run_id: Uuid, workspace: &str) -> SignedGrant {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_secs() as i64;
        issue(
            key,
            GrantRequest {
                company_id: self.company_id,
                run_id,
                task_id: None,
                principal: "agent:remote-lane-test".into(),
                role: "worker".into(),
                provider: "test".into(),
                model: "test".into(),
                workspace_roots: vec![workspace.into()],
                policy_version: None,
                guardrail_contract_digest: None,
                allow_subagents: false,
                budget_monthly_cents: None,
                issued_at_unix: now,
                expires_at_unix: now + 600,
            },
        )
        .expect("grant should issue")
    }
}
