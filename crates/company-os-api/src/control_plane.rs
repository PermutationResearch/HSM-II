//! Dependency-light public facade for the Company OS control-plane protocol.
//!
//! Concrete HTTP, database, and product composition remains in the server;
//! clients and adapters can depend on this module for the stable v2 wire types.

pub use hsm_api_contract::control_plane::*;

#[cfg(test)]
mod tests {
    use super::{
        CommandEnvelope, ControlCommand, ControlQuery, QueryEnvelope, CONTROL_PROTOCOL_SCHEMA,
    };
    use uuid::Uuid;

    #[test]
    fn reexported_v2_query_envelope_validates() {
        let envelope = QueryEnvelope {
            schema: CONTROL_PROTOCOL_SCHEMA.into(),
            request_id: Uuid::new_v4(),
            company_id: Uuid::new_v4(),
            query: ControlQuery::GetReadyWork { limit: 1 },
        };

        assert_eq!(CONTROL_PROTOCOL_SCHEMA, "company_os.control.v2");
        assert_eq!(envelope.validate(), Ok(()));
    }

    #[test]
    fn reexported_v2_command_envelope_validates() {
        let envelope = CommandEnvelope {
            schema: CONTROL_PROTOCOL_SCHEMA.into(),
            command_id: Uuid::new_v4(),
            company_id: Uuid::new_v4(),
            work_id: Uuid::new_v4(),
            run_id: None,
            idempotency_key: "control-v2-contract-test".into(),
            offer_token: "opaque-server-offer".into(),
            command: ControlCommand::ClaimWork {
                selection_decision_id: None,
            },
        };

        assert_eq!(envelope.validate(), Ok(()));
    }
}
