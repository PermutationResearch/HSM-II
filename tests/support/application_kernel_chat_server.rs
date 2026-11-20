//! Private handoff shared by the application acceptance test and its server example.

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ChildServer {
    pub(crate) database_url: String,
    pub(crate) home: std::path::PathBuf,
    pub(crate) ready_path: std::path::PathBuf,
}
