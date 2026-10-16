//! Focused compilation and HTTP lifecycle of the actual outside-agent route modules.
#![allow(dead_code)]
mod console {
    #[derive(Clone)]
    pub struct ConsoleState {
        pub company_db: Option<sqlx::PgPool>,
    }
}
mod company_os;
