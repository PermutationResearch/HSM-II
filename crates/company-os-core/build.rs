fn main() {
    // `sqlx::migrate!` embeds the repository migration set at compile time.
    // Cargo does not otherwise know that adding a SQL file must rebuild this
    // crate, which can leave a freshly built migrator with stale migrations.
    println!("cargo:rerun-if-changed=../../migrations");
}
