//! ACP server mode: session lifecycle and method admission.
//!
//! Bead: `hsm-acp-server-mode-4we`.
//!
//! ACP is the third editor-facing surface, alongside the A2A adapter and the
//! OpenAI-compatible API: a persistent JSON-RPC protocol so an IDE can embed
//! HSM-II without a per-editor extension. This module is the pure decision
//! layer — the session state machine and the method admission table. No
//! transport, no JSON-RPC framing, no agent handle, so the rules below are
//! testable without a socket or a reference client.
//!
//! # The clause this module exists to enforce
//!
//! The acceptance says capability checks must be "identical to Console-
//! originated runs (no privileged side door)". A new protocol surface is
//! exactly where a side door appears, and it appears by omission rather than by
//! intent: a method gets added, nobody writes down which scope it needs, and it
//! ships reachable by anyone who can open a socket.
//!
//! So scope is not optional here. [`AcpMethod::required_scope`] is total — every
//! method answers — and the only methods permitted to answer [`AcpScope::None`]
//! are the two that carry no authority at all: the handshake and the shutdown.
//! A test enumerates every variant and asserts that, so adding a method without
//! deciding its scope fails the build's tests rather than shipping.
//!
//! # Why the state machine is separate from the scope table
//!
//! They refuse different things and conflating them produces a confusing error.
//! State answers "is this method meaningful right now" — prompting before
//! initialization is a protocol error, not an authority problem. Scope answers
//! "may this caller do it at all". A caller that gets `NotInitialized` should
//! not be told it lacks permission, and a caller lacking permission should not
//! be told to initialize first and try again.
//!
//! State is therefore checked first: it is a property of the connection, not of
//! the caller, and answering it does not require consulting the caller's
//! authority at all.
//!
//! # Concurrency
//!
//! "Graceful concurrent-session handling" is read here as: sessions are
//! independent and bounded. Each carries its own state and its own governance
//! scope, and a connection admits at most [`MAX_CONCURRENT_SESSIONS`] of them,
//! refusing further ones with a distinct reason rather than degrading. An editor
//! that leaks sessions gets a clear refusal instead of unbounded server state.

use serde::{Deserialize, Serialize};

/// Sessions one ACP connection may hold open at once.
///
/// An editor legitimately wants several — a chat, an inline completion, a
/// background review — but not hundreds. The bound is what makes a leaking
/// client a refused request rather than unbounded server state.
pub const MAX_CONCURRENT_SESSIONS: usize = 16;

/// Governance scope an ACP method requires.
///
/// The slugs are the canonical Company OS scope strings. They are duplicated
/// here rather than imported because `work_package_governance` lives in the
/// binary crate and this core cannot depend on it; the wiring slice must pin
/// these against `work_package_governance::SCOPE_*` so the two cannot drift.
/// That pin does not exist yet and is recorded as remaining work rather than
/// claimed here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcpScope {
    /// No authority required. Reserved for the handshake and shutdown, which
    /// read and write nothing.
    None,
    /// `company_os:tasks` — creating or advancing agent work.
    Tasks,
    /// `company_os:tools` — dispatching governed tools.
    Tools,
    /// `company_os:workspace_files` — reading or writing workspace content.
    WorkspaceFiles,
}

impl AcpScope {
    /// The canonical Company OS scope string, or `None` when the method carries
    /// no authority.
    pub fn slug(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Tasks => Some("company_os:tasks"),
            Self::Tools => Some("company_os:tools"),
            Self::WorkspaceFiles => Some("company_os:workspace_files"),
        }
    }
}

/// The ACP methods this surface admits.
///
/// A closed set, so the scope table can be proven total. A method the server
/// does not know is refused by [`AcpRefusal::UnknownMethod`] at the transport
/// edge rather than defaulting into this enum.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcpMethod {
    /// Protocol handshake. Carries no authority: it negotiates versions and
    /// capabilities and touches no company state.
    Initialize,
    /// Opens a session. Requires task authority because a session is the thing
    /// that will go on to run agent work.
    NewSession,
    /// Sends a turn to the agent.
    Prompt,
    /// Cancels the in-flight turn. Same authority as prompting: cancelling
    /// someone else's work is a mutation of their run.
    Cancel,
    /// Reads workspace content the session has in scope.
    ReadResource,
    /// Writes workspace content.
    WriteResource,
    /// Dispatches a governed tool.
    CallTool,
    /// Closes a session. Carries no authority: a caller may always hang up.
    Shutdown,
}

impl AcpMethod {
    /// Every method answers. Total by construction, and a test enumerates the
    /// variants to keep it that way.
    pub fn required_scope(self) -> AcpScope {
        match self {
            Self::Initialize | Self::Shutdown => AcpScope::None,
            Self::NewSession | Self::Prompt | Self::Cancel => AcpScope::Tasks,
            Self::ReadResource | Self::WriteResource => AcpScope::WorkspaceFiles,
            Self::CallTool => AcpScope::Tools,
        }
    }

    /// Stable token for receipts and conformance reporting.
    pub fn slug(self) -> &'static str {
        match self {
            Self::Initialize => "initialize",
            Self::NewSession => "new_session",
            Self::Prompt => "prompt",
            Self::Cancel => "cancel",
            Self::ReadResource => "read_resource",
            Self::WriteResource => "write_resource",
            Self::CallTool => "call_tool",
            Self::Shutdown => "shutdown",
        }
    }

    /// Every variant, so the scope table can be proven total in a test and a
    /// conformance report can enumerate the surface.
    pub fn all() -> [AcpMethod; 8] {
        [
            Self::Initialize,
            Self::NewSession,
            Self::Prompt,
            Self::Cancel,
            Self::ReadResource,
            Self::WriteResource,
            Self::CallTool,
            Self::Shutdown,
        ]
    }
}

/// Lifecycle of one ACP connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcpConnectionState {
    /// Before the handshake. Only `initialize` is meaningful.
    Uninitialized,
    /// Handshake complete. Sessions may be opened.
    Ready,
    /// Shut down. Nothing further is admitted, including another shutdown.
    Closed,
}

/// Why a request was not admitted.
///
/// Protocol faults and authority faults are separate variants because a caller
/// that used the protocol wrongly and a caller that lacks permission need
/// different corrections, and telling one the other's story sends it down the
/// wrong path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "refusal")]
pub enum AcpRefusal {
    /// The connection has not completed its handshake.
    NotInitialized,
    /// The connection is closed.
    ConnectionClosed,
    /// `initialize` arrived on an already-initialized connection.
    AlreadyInitialized,
    /// The method names a session this connection does not hold.
    UnknownSession,
    /// The method requires a session and none was named.
    SessionRequired,
    /// The connection already holds the maximum number of sessions.
    TooManySessions { limit: usize },
    /// The transport received a method this surface does not define.
    UnknownMethod,
}

/// An admitted request, carrying the scope the caller must be shown to hold.
///
/// Admission is NOT authorization: this type says "the protocol permits this,
/// and here is the scope to check". The authority check happens in the wiring
/// layer against the same principal machinery Console runs use, which is what
/// makes the surfaces identical.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcpAdmitted {
    pub method: AcpMethod,
    pub required_scope: AcpScope,
}

/// What the server knows when it admits a request.
#[derive(Clone, Copy, Debug)]
pub struct AcpConnection {
    pub state: AcpConnectionState,
    /// How many sessions this connection currently holds.
    pub open_sessions: usize,
}

impl AcpConnection {
    pub fn new() -> Self {
        Self {
            state: AcpConnectionState::Uninitialized,
            open_sessions: 0,
        }
    }
}

impl Default for AcpConnection {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether a method needs to name an existing session.
fn requires_session(method: AcpMethod) -> bool {
    matches!(
        method,
        AcpMethod::Prompt
            | AcpMethod::Cancel
            | AcpMethod::ReadResource
            | AcpMethod::WriteResource
            | AcpMethod::CallTool
    )
}

/// Admits a request against the connection's protocol state.
///
/// `session_is_known` is the caller's answer to "does this connection hold the
/// session this request names" — passed in rather than looked up, so this stays
/// a pure function of stated facts. `None` means the request named no session.
///
/// Returns the scope the caller must be shown to hold; it does NOT decide
/// whether they hold it.
pub fn admit(
    connection: &AcpConnection,
    method: AcpMethod,
    session_is_known: Option<bool>,
) -> Result<AcpAdmitted, AcpRefusal> {
    // Connection state first: it is a property of the connection rather than of
    // the caller, and answering it needs no authority lookup.
    match connection.state {
        AcpConnectionState::Closed => return Err(AcpRefusal::ConnectionClosed),
        AcpConnectionState::Uninitialized if method != AcpMethod::Initialize => {
            return Err(AcpRefusal::NotInitialized)
        }
        AcpConnectionState::Ready if method == AcpMethod::Initialize => {
            return Err(AcpRefusal::AlreadyInitialized)
        }
        _ => {}
    }

    if method == AcpMethod::NewSession && connection.open_sessions >= MAX_CONCURRENT_SESSIONS {
        return Err(AcpRefusal::TooManySessions {
            limit: MAX_CONCURRENT_SESSIONS,
        });
    }

    if requires_session(method) {
        match session_is_known {
            None => return Err(AcpRefusal::SessionRequired),
            Some(false) => return Err(AcpRefusal::UnknownSession),
            Some(true) => {}
        }
    }

    Ok(AcpAdmitted {
        method,
        required_scope: method.required_scope(),
    })
}

/// The connection state after a method is successfully handled.
///
/// Separate from [`admit`] because admission happens before the work and this
/// happens after: a prompt that is admitted and then fails must not advance the
/// connection as though it succeeded.
pub fn advance(state: AcpConnectionState, method: AcpMethod) -> AcpConnectionState {
    match (state, method) {
        (AcpConnectionState::Uninitialized, AcpMethod::Initialize) => AcpConnectionState::Ready,
        (_, AcpMethod::Shutdown) => AcpConnectionState::Closed,
        (current, _) => current,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready() -> AcpConnection {
        AcpConnection {
            state: AcpConnectionState::Ready,
            open_sessions: 0,
        }
    }

    #[test]
    fn every_method_declares_a_scope_and_only_the_authority_free_two_declare_none() {
        // This is the "no privileged side door" guard. A method added without
        // deciding its scope either fails to compile (the match is exhaustive)
        // or fails here (it silently answered None).
        for method in AcpMethod::all() {
            let scope = method.required_scope();
            let authority_free = matches!(method, AcpMethod::Initialize | AcpMethod::Shutdown);
            assert_eq!(
                scope == AcpScope::None,
                authority_free,
                "{} must {} require authority",
                method.slug(),
                if authority_free { "not" } else { "" }
            );
        }
    }

    #[test]
    fn scope_slugs_are_the_canonical_company_os_strings() {
        // If these drift from work_package_governance::SCOPE_*, ACP would check
        // a scope nobody grants. The cross-crate pin is the wiring slice's job;
        // this at least fixes the expected values in one readable place.
        assert_eq!(AcpScope::Tasks.slug(), Some("company_os:tasks"));
        assert_eq!(AcpScope::Tools.slug(), Some("company_os:tools"));
        assert_eq!(
            AcpScope::WorkspaceFiles.slug(),
            Some("company_os:workspace_files")
        );
        assert_eq!(AcpScope::None.slug(), None);
    }

    #[test]
    fn nothing_but_initialize_is_admitted_before_the_handshake() {
        let connection = AcpConnection::new();
        for method in AcpMethod::all() {
            let outcome = admit(&connection, method, Some(true));
            if method == AcpMethod::Initialize {
                assert!(outcome.is_ok(), "initialize must be admitted");
            } else {
                assert_eq!(
                    outcome.unwrap_err(),
                    AcpRefusal::NotInitialized,
                    "{}",
                    method.slug()
                );
            }
        }
    }

    #[test]
    fn a_second_initialize_is_a_protocol_error_not_a_silent_reset() {
        // Re-initializing would discard sessions the caller still believes in.
        assert_eq!(
            admit(&ready(), AcpMethod::Initialize, None).unwrap_err(),
            AcpRefusal::AlreadyInitialized
        );
    }

    #[test]
    fn a_closed_connection_admits_nothing_including_another_shutdown() {
        let connection = AcpConnection {
            state: AcpConnectionState::Closed,
            open_sessions: 0,
        };
        for method in AcpMethod::all() {
            assert_eq!(
                admit(&connection, method, Some(true)).unwrap_err(),
                AcpRefusal::ConnectionClosed,
                "{}",
                method.slug()
            );
        }
    }

    #[test]
    fn session_bearing_methods_refuse_a_missing_or_unknown_session() {
        for method in AcpMethod::all()
            .into_iter()
            .filter(|m| requires_session(*m))
        {
            assert_eq!(
                admit(&ready(), method, None).unwrap_err(),
                AcpRefusal::SessionRequired,
                "{}",
                method.slug()
            );
            assert_eq!(
                admit(&ready(), method, Some(false)).unwrap_err(),
                AcpRefusal::UnknownSession,
                "{}",
                method.slug()
            );
        }
    }

    #[test]
    fn session_free_methods_do_not_require_one() {
        for method in [AcpMethod::NewSession, AcpMethod::Shutdown] {
            assert!(admit(&ready(), method, None).is_ok(), "{}", method.slug());
        }
    }

    #[test]
    fn concurrent_sessions_are_bounded_with_a_distinct_reason() {
        let at_limit = AcpConnection {
            state: AcpConnectionState::Ready,
            open_sessions: MAX_CONCURRENT_SESSIONS,
        };
        assert_eq!(
            admit(&at_limit, AcpMethod::NewSession, None).unwrap_err(),
            AcpRefusal::TooManySessions {
                limit: MAX_CONCURRENT_SESSIONS
            }
        );
        // The bound is on opening sessions, not on using the ones already open:
        // an editor at the limit must still be able to drive and close them.
        assert!(admit(&at_limit, AcpMethod::Prompt, Some(true)).is_ok());
        assert!(admit(&at_limit, AcpMethod::Shutdown, None).is_ok());
        let one_below = AcpConnection {
            open_sessions: MAX_CONCURRENT_SESSIONS - 1,
            ..at_limit
        };
        assert!(admit(&one_below, AcpMethod::NewSession, None).is_ok());
    }

    #[test]
    fn admission_reports_the_scope_rather_than_deciding_authority() {
        let admitted = admit(&ready(), AcpMethod::CallTool, Some(true)).unwrap();
        assert_eq!(admitted.required_scope, AcpScope::Tools);
        // Admission says nothing about whether the caller holds it — that check
        // belongs to the same principal machinery Console runs use.
        assert_eq!(admitted.method, AcpMethod::CallTool);
    }

    #[test]
    fn the_lifecycle_advances_only_on_handshake_and_shutdown() {
        assert_eq!(
            advance(AcpConnectionState::Uninitialized, AcpMethod::Initialize),
            AcpConnectionState::Ready
        );
        assert_eq!(
            advance(AcpConnectionState::Ready, AcpMethod::Shutdown),
            AcpConnectionState::Closed
        );
        // Ordinary work does not move the connection: a prompt that is admitted
        // and then fails must not leave the connection somewhere new.
        for method in [
            AcpMethod::Prompt,
            AcpMethod::CallTool,
            AcpMethod::NewSession,
        ] {
            assert_eq!(
                advance(AcpConnectionState::Ready, method),
                AcpConnectionState::Ready,
                "{}",
                method.slug()
            );
        }
    }

    #[test]
    fn refusals_round_trip_for_conformance_reporting() {
        for refusal in [
            AcpRefusal::NotInitialized,
            AcpRefusal::ConnectionClosed,
            AcpRefusal::AlreadyInitialized,
            AcpRefusal::UnknownSession,
            AcpRefusal::SessionRequired,
            AcpRefusal::TooManySessions { limit: 16 },
            AcpRefusal::UnknownMethod,
        ] {
            let encoded = serde_json::to_string(&refusal).unwrap();
            let decoded: AcpRefusal = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, refusal, "{encoded}");
        }
    }
}
