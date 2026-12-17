//! Canonical document parsers for Company OS memory ingest and workspace preview:
//! - [OfficeMD](https://github.com/ThomAub/officemd) — DOCX/XLSX/PPTX/CSV → markdown (required for office uploads)
//! - [LiteParse](https://github.com/run-llama/liteparse) — PDF/images (`lit parse`; required for images; preferred for PDF)
//!
//! PDF `auto` mode tries LiteParse first, then falls back to Poppler/Tesseract in `pdf_text.rs`.
//! Disable a parser only with `HSM_OFFICEMD_ENABLED=0` or `HSM_LITEPARSE_ENABLED=0`.

use serde::Serialize;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use super::env_flags;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ParseEngine {
    LegacyPdf,
    Liteparse,
    Officemd,
    PlainText,
}

#[derive(Debug, Clone, Serialize)]
pub struct DocumentParseResult {
    pub text: String,
    pub engine: ParseEngine,
    pub extension: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ParserStatus {
    pub officemd: ParserSlotStatus,
    pub liteparse: ParserSlotStatus,
    pub pdf_backend: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ParserSlotStatus {
    pub enabled: bool,
    pub available: bool,
    pub bin: String,
}

pub fn parser_status() -> ParserStatus {
    ParserStatus {
        officemd: ParserSlotStatus {
            enabled: officemd_enabled(),
            available: officemd_available(),
            bin: officemd_bin(),
        },
        liteparse: ParserSlotStatus {
            enabled: liteparse_enabled(),
            available: liteparse_available(),
            bin: liteparse_bin(),
        },
        pdf_backend: std::env::var("HSM_PDF_PARSE_BACKEND").unwrap_or_else(|_| "auto".to_string()),
    }
}

pub fn officemd_enabled() -> bool {
    !env_flags::env_falsy("HSM_OFFICEMD_ENABLED", true)
}

pub fn liteparse_enabled() -> bool {
    !env_flags::env_falsy("HSM_LITEPARSE_ENABLED", true)
}

pub fn officemd_bin() -> String {
    env_bin("HSM_OFFICEMD_BIN", "officemd")
}

pub fn liteparse_bin() -> String {
    env_bin("HSM_LITEPARSE_BIN", "lit")
}

fn env_bin(key: &str, default: &str) -> String {
    std::env::var(key)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| default.to_string())
}

pub fn officemd_on_path() -> bool {
    command_ok(&officemd_bin(), &["--version"])
        || command_ok(&officemd_bin(), &["markdown", "--help"])
}

pub fn liteparse_on_path() -> bool {
    let primary = liteparse_bin();
    if command_ok(&primary, &["--version"]) || command_ok(&primary, &["parse", "--help"]) {
        return true;
    }
    if primary != "lit" {
        return false;
    }
    command_ok("liteparse", &["--version"]) || command_ok("liteparse", &["parse", "--help"])
}

pub fn officemd_available() -> bool {
    officemd_enabled() && officemd_on_path()
}

pub fn liteparse_available() -> bool {
    liteparse_enabled() && liteparse_on_path()
}

fn command_ok(bin: &str, args: &[&str]) -> bool {
    Command::new(bin)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn is_officemd_extension(ext: &str) -> bool {
    matches!(
        ext,
        "docx"
            | "doc"
            | "docm"
            | "dotx"
            | "xlsx"
            | "xls"
            | "xlsm"
            | "xlsb"
            | "pptx"
            | "ppt"
            | "pptm"
            | "csv"
            | "tsv"
            | "odt"
            | "ods"
            | "odp"
            | "rtf"
    )
}

pub fn is_liteparse_extension(ext: &str) -> bool {
    matches!(
        ext,
        "pdf" | "jpg" | "jpeg" | "png" | "gif" | "bmp" | "tiff" | "tif" | "webp"
    )
}

/// Extract text from file bytes using the best available parser for `extension`.
pub fn extract_document_bytes(
    bytes: &[u8],
    extension: &str,
) -> Result<DocumentParseResult, String> {
    let ext = extension
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase();
    if bytes.is_empty() {
        return Err("empty file".into());
    }
    if is_officemd_extension(&ext) {
        return extract_officemd(bytes, &ext);
    }
    if ext == "pdf" {
        return extract_pdf(bytes);
    }
    if is_liteparse_extension(&ext) && ext != "pdf" {
        return extract_liteparse(bytes, &ext);
    }
    Err(format!(
        "no document parser for .{ext} (see docs/company-os/document-parsing.md)"
    ))
}

/// Parse a file on disk (used by workspace preview).
pub fn extract_document_path(path: &Path) -> Result<DocumentParseResult, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let bytes = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    extract_document_bytes(&bytes, &ext)
}

pub fn extract_officemd(bytes: &[u8], extension: &str) -> Result<DocumentParseResult, String> {
    if !officemd_enabled() {
        return Err(officemd_install_hint(
            "office parsing disabled (HSM_OFFICEMD_ENABLED=0)",
        ));
    }
    if !officemd_on_path() {
        return Err(officemd_install_hint(
            "officemd is required for office documents but was not found on PATH",
        ));
    }
    let suffix = format!(".{extension}");
    let text = with_temp_input(bytes, &suffix, |input| {
        let mut cmd = Command::new(officemd_bin());
        cmd.arg("markdown");
        cmd.arg("--format").arg(officemd_format_flag(extension));
        cmd.arg(input);
        run_capture(&mut cmd)
    })?;
    if text.trim().is_empty() {
        return Err("officemd returned empty markdown".into());
    }
    Ok(DocumentParseResult {
        text,
        engine: ParseEngine::Officemd,
        extension: extension.to_string(),
    })
}

pub fn extract_liteparse(bytes: &[u8], extension: &str) -> Result<DocumentParseResult, String> {
    if !liteparse_enabled() {
        return Err(liteparse_install_hint(
            "liteparse disabled (HSM_LITEPARSE_ENABLED=0)",
        ));
    }
    if !liteparse_on_path() {
        return Err(liteparse_install_hint(
            "lit/liteparse is required for this format but was not found on PATH",
        ));
    }
    let suffix = format!(".{extension}");
    let max_pages = liteparse_max_pages();
    let text = with_temp_input(bytes, &suffix, |input| {
        let mut cmd = Command::new(liteparse_bin());
        cmd.arg("parse");
        cmd.arg(input);
        cmd.arg("--format").arg("text");
        cmd.arg("--max-pages").arg(max_pages.to_string());
        cmd.arg("-q");
        if env_flags::env_falsy("HSM_LITEPARSE_OCR", true) {
            cmd.arg("--no-ocr");
        }
        run_capture(&mut cmd)
    })?;
    if text.trim().is_empty() {
        return Err("liteparse returned empty text".into());
    }
    Ok(DocumentParseResult {
        text,
        engine: ParseEngine::Liteparse,
        extension: extension.to_string(),
    })
}

pub fn extract_pdf(bytes: &[u8]) -> Result<DocumentParseResult, String> {
    let backend = std::env::var("HSM_PDF_PARSE_BACKEND")
        .unwrap_or_else(|_| "auto".to_string())
        .trim()
        .to_ascii_lowercase();

    match backend.as_str() {
        "legacy" => extract_pdf_legacy(bytes),
        "liteparse" => extract_liteparse(bytes, "pdf"),
        _ => {
            if liteparse_enabled() && liteparse_on_path() {
                match extract_liteparse(bytes, "pdf") {
                    Ok(r) => return Ok(r),
                    Err(e) => {
                        tracing::warn!(target: "company_os", "liteparse PDF failed, falling back to legacy: {e}");
                    }
                }
            }
            extract_pdf_legacy(bytes)
        }
    }
}

fn extract_pdf_legacy(bytes: &[u8]) -> Result<DocumentParseResult, String> {
    let text = super::pdf_text::extract_pdf_text(bytes)?;
    Ok(DocumentParseResult {
        text,
        engine: ParseEngine::LegacyPdf,
        extension: "pdf".to_string(),
    })
}

fn officemd_format_flag(extension: &str) -> &'static str {
    match extension {
        "xlsx" | "xls" | "xlsm" | "xlsb" | "ods" => "xlsx",
        "pptx" | "ppt" | "pptm" | "odp" => "pptx",
        "csv" | "tsv" => "csv",
        _ => "docx",
    }
}

fn liteparse_max_pages() -> u32 {
    std::env::var("HSM_LITEPARSE_MAX_PAGES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(120)
        .clamp(1, 1000)
}

fn with_temp_input<F>(bytes: &[u8], suffix: &str, f: F) -> Result<String, String>
where
    F: FnOnce(&Path) -> Result<String, String>,
{
    let mut file = tempfile::Builder::new()
        .prefix("hsm-doc-parse-")
        .suffix(suffix)
        .tempfile()
        .map_err(|e| e.to_string())?;
    let path = file.path().to_path_buf();
    file.write_all(bytes).map_err(|e| e.to_string())?;
    file.as_file_mut().sync_all().ok();
    f(&path)
}

fn parser_timeout() -> Duration {
    let secs = std::env::var("HSM_DOCUMENT_PARSER_TIMEOUT_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(60)
        .clamp(5, 600);
    Duration::from_secs(secs)
}

fn run_capture(cmd: &mut Command) -> Result<String, String> {
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn {}: {e}", cmd.get_program().to_string_lossy()))?;
    let timeout = parser_timeout();
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                let output = child
                    .wait_with_output()
                    .map_err(|e| format!("wait {}: {e}", cmd.get_program().to_string_lossy()))?;
                return decode_output(output);
            }
            Ok(None) if started.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "{} timed out after {}s",
                    cmd.get_program().to_string_lossy(),
                    timeout.as_secs()
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => {
                return Err(format!("wait {}: {e}", cmd.get_program().to_string_lossy()));
            }
        }
    }
}

fn decode_output(output: Output) -> Result<String, String> {
    const MAX_PARSER_OUTPUT_BYTES: usize = 8 * 1024 * 1024;
    if output.stdout.len() > MAX_PARSER_OUTPUT_BYTES
        || output.stderr.len() > MAX_PARSER_OUTPUT_BYTES
    {
        return Err(format!(
            "parser output too large (max {MAX_PARSER_OUTPUT_BYTES} bytes)"
        ));
    }
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(format!(
            "exit {}: {}{}",
            output.status,
            stderr.trim(),
            if stdout.trim().is_empty() {
                String::new()
            } else {
                format!(" | stdout: {}", stdout.trim())
            }
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn officemd_install_hint(detail: &str) -> String {
    format!(
        "{detail}. Install OfficeMD: `brew tap thomaub/officemd git@github.com:ThomAub/officemd.git && brew install thomaub/officemd/officemd_cli` \
         or `uv tool install officemd` — https://github.com/ThomAub/officemd"
    )
}

fn liteparse_install_hint(detail: &str) -> String {
    format!(
        "{detail}. Install LiteParse: `pip install liteparse` or `cargo install liteparse` (CLI: `lit`) — \
         https://github.com/run-llama/liteparse"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_routing() {
        assert!(is_officemd_extension("docx"));
        assert!(is_officemd_extension("pptx"));
        assert!(is_liteparse_extension("pdf"));
        assert!(!is_officemd_extension("pdf"));
    }

    #[test]
    fn officemd_format_flags() {
        assert_eq!(officemd_format_flag("pptx"), "pptx");
        assert_eq!(officemd_format_flag("csv"), "csv");
    }
}
