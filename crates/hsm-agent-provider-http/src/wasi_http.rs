use std::io::Write as _;

use wasi::{
    http::{
        outgoing_handler,
        types::{
            Fields, IncomingBody, IncomingResponse, Method, OutgoingBody, OutgoingRequest,
            RequestOptions, Scheme,
        },
    },
    io::streams::{InputStream, StreamError},
};

use crate::{
    HttpChunkFuture, HttpDispatchError, HttpDispatchFuture, HttpRequest, HttpResponse,
    StreamingHttpBody, StreamingHttpTransport,
};

const READ_CHUNK_BYTES: u64 = 64 * 1024;

/// WASI 0.2 `wasi:http/outgoing-handler` adapter.
///
/// DNS, sockets, TLS, redirects, pooling, and network policy belong to the
/// component host (for example Wasmtime). Provider framing, limits, evidence,
/// and recovery boundaries stay above this adapter.
#[derive(Clone, Copy, Debug, Default)]
pub struct WasiHttpTransport;

impl StreamingHttpTransport for WasiHttpTransport {
    fn dispatch(&self, request: HttpRequest) -> HttpDispatchFuture {
        Box::pin(async move { dispatch(request) })
    }
}

fn dispatch(request: HttpRequest) -> Result<HttpResponse, HttpDispatchError> {
    let endpoint = ParsedEndpoint::parse(&request.endpoint)?;
    let fields = Fields::from_list(
        &request
            .headers
            .iter()
            .map(|(name, value)| (name.clone(), value.as_bytes().to_vec()))
            .collect::<Vec<_>>(),
    )
    .map_err(|error| {
        HttpDispatchError::not_dispatched(format!("WASI HTTP rejected request headers: {error:?}"))
    })?;
    let outgoing = OutgoingRequest::new(fields);
    outgoing
        .set_method(&Method::Post)
        .map_err(|()| HttpDispatchError::not_dispatched("WASI HTTP rejected POST method"))?;
    outgoing
        .set_scheme(Some(&endpoint.scheme))
        .map_err(|()| HttpDispatchError::not_dispatched("WASI HTTP rejected endpoint scheme"))?;
    outgoing
        .set_authority(Some(&endpoint.authority))
        .map_err(|()| HttpDispatchError::not_dispatched("WASI HTTP rejected endpoint authority"))?;
    outgoing
        .set_path_with_query(Some(&endpoint.path_with_query))
        .map_err(|()| HttpDispatchError::not_dispatched("WASI HTTP rejected endpoint path"))?;

    let body = outgoing.body().map_err(|()| {
        HttpDispatchError::not_dispatched("WASI HTTP request body was already consumed")
    })?;
    let mut stream = body.write().map_err(|()| {
        HttpDispatchError::not_dispatched("WASI HTTP request body stream was unavailable")
    })?;
    let timeout_ns = request.timeout.as_nanos().min(u128::from(u64::MAX)) as u64;
    let options = RequestOptions::new();
    options
        .set_connect_timeout(Some(timeout_ns))
        .and_then(|()| options.set_first_byte_timeout(Some(timeout_ns)))
        .and_then(|()| options.set_between_bytes_timeout(Some(timeout_ns)))
        .map_err(|()| {
            HttpDispatchError::not_dispatched("WASI HTTP host does not support request timeouts")
        })?;

    // Once `handle` accepts the request, every later failure is ambiguous.
    let future = outgoing_handler::handle(outgoing, Some(options)).map_err(|error| {
        HttpDispatchError::not_dispatched(format!(
            "WASI HTTP host rejected outgoing request: {error:?}"
        ))
    })?;
    // Writing after `handle` lets the host drain request chunks with bounded
    // backpressure. Writing a multi-megabyte body first can deadlock against
    // the host's one-chunk buffer. The boundary is now crossed, so all body
    // failures are ambiguous.
    stream.write_all(&request.body).map_err(|error| {
        HttpDispatchError::ambiguous(format!(
            "WASI HTTP request body delivery is unknown: {error}"
        ))
    })?;
    stream.flush().map_err(|error| {
        HttpDispatchError::ambiguous(format!("WASI HTTP request body flush is unknown: {error}"))
    })?;
    drop(stream);
    OutgoingBody::finish(body, None).map_err(|error| {
        HttpDispatchError::ambiguous(format!(
            "WASI HTTP request body completion is unknown: {error:?}"
        ))
    })?;
    future.subscribe().block();
    let response = future
        .get()
        .ok_or_else(|| HttpDispatchError::ambiguous("WASI HTTP response was not ready"))?
        .map_err(|()| HttpDispatchError::ambiguous("WASI HTTP response was already consumed"))?
        .map_err(|error| {
            HttpDispatchError::ambiguous(format!("WASI HTTP outcome is unknown: {error:?}"))
        })?;
    response_parts(response)
}

fn response_parts(response: IncomingResponse) -> Result<HttpResponse, HttpDispatchError> {
    let status = response.status();
    let fields = response.headers();
    let headers = ["content-type", "content-length", "retry-after"]
        .into_iter()
        .filter_map(|name| {
            fields
                .get(name)
                .into_iter()
                .next()
                .and_then(|value| String::from_utf8(value).ok())
                .map(|value| (name.to_owned(), value))
        })
        .collect::<Vec<_>>();
    drop(fields);
    let content_length = headers
        .iter()
        .find(|(name, _)| name == "content-length")
        .and_then(|(_, value)| value.parse().ok());
    let body = response.consume().map_err(|()| {
        HttpDispatchError::ambiguous("WASI HTTP response body was already consumed")
    })?;
    let stream = body
        .stream()
        .map_err(|()| HttpDispatchError::ambiguous("WASI HTTP response stream was unavailable"))?;
    Ok(HttpResponse::new(
        status,
        content_length,
        headers,
        Box::new(WasiBody {
            stream,
            _body: body,
            _response: response,
        }),
    ))
}

struct WasiBody {
    // Child resources must be dropped before parents; declaration order is
    // deliberate and mirrors the WASI resource tree.
    stream: InputStream,
    _body: IncomingBody,
    _response: IncomingResponse,
}

impl StreamingHttpBody for WasiBody {
    fn next_chunk(&mut self) -> HttpChunkFuture<'_> {
        Box::pin(async move {
            match self.stream.blocking_read(READ_CHUNK_BYTES) {
                Ok(chunk) if chunk.is_empty() => Ok(None),
                Ok(chunk) => Ok(Some(chunk)),
                Err(StreamError::Closed) => Ok(None),
                Err(error) => Err(format!("WASI HTTP response body failed: {error:?}")),
            }
        })
    }
}

struct ParsedEndpoint {
    scheme: Scheme,
    authority: String,
    path_with_query: String,
}

impl ParsedEndpoint {
    fn parse(endpoint: &str) -> Result<Self, HttpDispatchError> {
        let (scheme, remainder) = endpoint
            .strip_prefix("https://")
            .map(|rest| (Scheme::Https, rest))
            .or_else(|| {
                endpoint
                    .strip_prefix("http://")
                    .map(|rest| (Scheme::Http, rest))
            })
            .ok_or_else(|| {
                HttpDispatchError::not_dispatched("WASI HTTP endpoint must use http:// or https://")
            })?;
        let (authority, path) = remainder
            .split_once('/')
            .map_or((remainder, ""), |(authority, path)| (authority, path));
        if authority.is_empty() || authority.contains('@') || authority.contains('#') {
            return Err(HttpDispatchError::not_dispatched(
                "WASI HTTP endpoint has an invalid authority",
            ));
        }
        let path_with_query = if path.is_empty() {
            "/".to_owned()
        } else {
            format!("/{path}")
        };
        Ok(Self {
            scheme,
            authority: authority.to_owned(),
            path_with_query,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_parser_separates_wasi_request_fields() {
        let endpoint = ParsedEndpoint::parse("https://provider.example/v1/chat?q=1").unwrap();
        assert!(matches!(endpoint.scheme, Scheme::Https));
        assert_eq!(endpoint.authority, "provider.example");
        assert_eq!(endpoint.path_with_query, "/v1/chat?q=1");
    }

    #[test]
    fn endpoint_parser_rejects_credentials() {
        let error = ParsedEndpoint::parse("https://secret@provider.example/v1").unwrap_err();
        assert_eq!(error.boundary, crate::HttpDispatchBoundary::NotDispatched);
    }
}
