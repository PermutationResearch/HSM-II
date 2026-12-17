//! Optional PyO3 bridge for Python-only tools and optimizers.
//!
//! Default Company OS does not initialize Python. Enable the `python-ffi` feature
//! only for deployments that intentionally embed Python in-process.

#[cfg(feature = "python-ffi")]
pub fn python_ffi_status_json() -> serde_json::Value {
    pyo3::Python::attach(|py| {
        let version = py.version().to_string();
        serde_json::json!({
            "enabled": true,
            "provider": "pyo3",
            "python_version": version,
            "mode": "embedded",
        })
    })
}

#[cfg(not(feature = "python-ffi"))]
pub fn python_ffi_status_json() -> serde_json::Value {
    serde_json::json!({
        "enabled": false,
        "provider": "pyo3",
        "mode": "feature_gated",
        "enable_with": "cargo build --features python-ffi",
    })
}
