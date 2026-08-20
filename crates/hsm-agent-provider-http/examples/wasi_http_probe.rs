#[cfg(all(target_arch = "wasm32", target_os = "wasi", feature = "wasi-http"))]
fn main() {
    use std::time::Duration;

    use hsm_agent_provider_http::{HttpRequest, StreamingHttpTransport, WasiHttpTransport};

    let endpoint = std::env::args().nth(1).expect("endpoint argument");
    let request_body = format!(
        r#"{{"prompt":"wasi-http","padding":"{}"}}"#,
        "x".repeat(1_200_000)
    );
    let response = futures_executor::block_on(WasiHttpTransport.dispatch(HttpRequest {
        endpoint,
        timeout: Duration::from_secs(2),
        headers: vec![
            ("content-type".into(), "application/json".into()),
            ("x-hsm-wasi-proof".into(), "live".into()),
        ],
        body: request_body.into_bytes(),
    }))
    .expect("WASI HTTP dispatch");
    assert_eq!(response.status, 200);
    let body = futures_executor::block_on(async move {
        let mut response = response;
        let mut body = Vec::new();
        while let Some(chunk) = response.next_chunk().await.expect("response chunk") {
            body.extend_from_slice(&chunk);
        }
        body
    });
    println!("{}", String::from_utf8(body).expect("UTF-8 response"));
}

#[cfg(not(all(target_arch = "wasm32", target_os = "wasi", feature = "wasi-http")))]
fn main() {
    panic!("wasi_http_probe requires wasm32-wasip2 and --features wasi-http");
}
