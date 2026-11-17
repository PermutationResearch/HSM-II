//! Private API process for the real-provider application acceptance test.
#[path = "../tests/support/application_kernel_chat_server.rs"]
mod application_kernel_chat_server;

use application_kernel_chat_server::ChildServer;
use hyper_stigmergy::console::{console_router, ConsoleState};
use serde_json::json;
use sqlx::postgres::PgPoolOptions;
use tokio::net::TcpListener;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::env::var("HSM_APPLICATION_CHILD_SERVER_MODE").as_deref(),
        Ok("1"),
        "helper requires private parent handoff"
    );
    let path =
        std::env::var_os("HSM_APPLICATION_CHILD_SERVER_FILE").expect("private server handoff");
    let metadata = std::fs::symlink_metadata(&path).unwrap();
    assert!(
        metadata.is_file()
            && !metadata.file_type().is_symlink()
            && metadata.len() <= 64 * 1024
            && metadata.permissions().mode() & 0o077 == 0,
        "invalid private server handoff"
    );
    let config: ChildServer = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let database = reqwest::Url::parse(&config.database_url).unwrap();
    assert!(
        matches!(database.host_str(), Some("127.0.0.1" | "localhost")),
        "child database must be isolated loopback PostgreSQL"
    );
    let pool = PgPoolOptions::new()
        .max_connections(8)
        .connect(&config.database_url)
        .await
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::env::set_var("HSM_COMPANY_API_BASE", &base);
    let router = console_router(ConsoleState::new(config.home, Some(pool)));
    std::fs::write(
        config.ready_path,
        json!({"base":base,"pid":std::process::id()}).to_string(),
    )
    .unwrap();
    axum::serve(listener, router).await.unwrap();
}
