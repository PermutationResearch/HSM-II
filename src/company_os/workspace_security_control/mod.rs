//! Desired Mac configuration and server receipts; no launcher or collector authority.

mod host_transport;
mod http;
mod projection;

pub(crate) use host_transport::host_mutation_path;

pub(crate) fn router() -> axum::Router<crate::console::ConsoleState> {
    http::router().merge(host_transport::router())
}
