#[path = "../tests/extension_policy_live.rs"]
mod live;

#[tokio::main]
async fn main() {
    let case = std::env::args()
        .nth(1)
        .expect("usage: extension_policy_live <policy live case|all>");
    let database_url =
        std::env::var("DATABASE_URL").expect("DATABASE_URL must name the disposable test database");
    let pool = sqlx::PgPool::connect(&database_url).await.unwrap();
    live::run_live_case(&pool, &case).await;
}
