fn main() {
    // `sqlx::migrate!` embeds the repository migration set at compile time.
    println!("cargo:rerun-if-changed=../../migrations");
    println!("cargo:rerun-if-env-changed=HSM_VERIFIED_MIGRATION_MANIFEST");
    // Only the release-image verifier supplies this input. Embed it into the
    // binary so runtime provenance never depends on mutable runtime files or
    // the now-absent compile-time checkout. Ordinary dev builds retain Git checks.
    let manifest = match std::env::var("HSM_VERIFIED_MIGRATION_MANIFEST") {
        Ok(path) => {
            println!("cargo:rerun-if-changed={path}");
            std::fs::read(path).expect("verified migration manifest must be readable")
        }
        Err(_) => Vec::new(),
    };
    println!("cargo:rerun-if-changed=../../migration_profiles/legacy493");
    println!("cargo:rerun-if-env-changed=HSM_VERIFIED_LEGACY493_MANIFEST");
    let legacy = match std::env::var("HSM_VERIFIED_LEGACY493_MANIFEST") {
        Ok(path) => {
            println!("cargo:rerun-if-changed={path}");
            std::fs::read(path).expect("verified legacy profile manifest must be readable")
        }
        Err(_) => Vec::new(),
    };
    let output = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(output.join("migration-release-manifest"), manifest).unwrap();
    std::fs::write(output.join("migration-release-legacy493-manifest"), legacy).unwrap();
}
