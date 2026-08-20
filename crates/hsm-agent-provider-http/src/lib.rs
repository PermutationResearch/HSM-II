//! Native HTTP adapters behind the provider-neutral `Model` seam.
//!
//! One deep HTTP module owns limits, redirects, credentials, journaling, and
//! boundary-outcome classification. Small codecs own provider wire formats.
//! Retry and reconciliation remain in `hsm-agent-transport`; CLIs and product
//! hosts own configuration and durable journal implementations.

mod anthropic;
mod generic;
mod local;
mod openai;

pub use anthropic::{AnthropicConfig, AnthropicModel};
pub use generic::{
    GenericHttpConfig, GenericHttpModel, HttpCodec, HttpResponseMode, ProviderAcceptedEvidence,
    ProviderDispatchJournal, ProviderFinishEvidence, ProviderIntentEvidence, ProviderStreamEvent,
    DEFAULT_MAX_ERROR_PREVIEW_BYTES, DEFAULT_MAX_REQUEST_BODY_BYTES,
    DEFAULT_MAX_RESPONSE_BODY_BYTES,
};
pub use local::{LocalHttpConfig, LocalHttpModel};
pub use openai::{OpenAiCompatibleConfig, OpenAiCompatibleModel};

use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll},
};

use hsm_agent_transport::{tower::Service, ChatResponse, ProviderAttempt, TransportError};

/// Closed set of built-in HTTP adapters for hosts that select providers at
/// runtime. Custom codecs use [`GenericHttpModel`] directly.
#[derive(Clone)]
pub enum HttpModel {
    OpenAiCompatible(OpenAiCompatibleModel),
    Anthropic(AnthropicModel),
    Local(LocalHttpModel),
}

impl Service<ProviderAttempt> for HttpModel {
    type Response = ChatResponse;
    type Error = TransportError;
    type Future = Pin<Box<dyn Future<Output = Result<ChatResponse, TransportError>> + Send>>;

    fn poll_ready(&mut self, context: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        match self {
            Self::OpenAiCompatible(model) => model.poll_ready(context),
            Self::Anthropic(model) => model.poll_ready(context),
            Self::Local(model) => model.poll_ready(context),
        }
    }

    fn call(&mut self, attempt: ProviderAttempt) -> Self::Future {
        match self {
            Self::OpenAiCompatible(model) => model.call(attempt),
            Self::Anthropic(model) => model.call(attempt),
            Self::Local(model) => model.call(attempt),
        }
    }
}
