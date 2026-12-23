//! Best-effort PDF text extraction for memory ingest (NotebookLM-style sources).
//!
//! Pipeline: `pdftotext` → stream scan → **OCR** (`pdftoppm` + `tesseract`) for scanned pages.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// How text was recovered from a PDF.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PdfExtractMethod {
    Native,
    StreamFallback,
    Ocr,
}

#[derive(Debug, Clone)]
pub struct PdfExtractResult {
    pub text: String,
    pub method: PdfExtractMethod,
    pub page_count: Option<u32>,
}

/// Extract plain text from PDF bytes (native → stream → OCR).
pub fn extract_pdf_text(bytes: &[u8]) -> Result<String, String> {
    extract_pdf_text_detailed(bytes).map(|r| r.text)
}

pub fn extract_pdf_text_detailed(bytes: &[u8]) -> Result<PdfExtractResult, String> {
    if bytes.is_empty() {
        return Err("empty pdf".into());
    }

    let min_native = min_native_chars();

    if let Ok(text) = extract_with_pdftotext(bytes) {
        let trimmed = normalize_pdf_text(&text);
        if trimmed.chars().count() >= min_native {
            return Ok(PdfExtractResult {
                text: trimmed,
                method: PdfExtractMethod::Native,
                page_count: None,
            });
        }
    } else {
        // If Poppler successfully read a page but found too little text, try
        // OCR. Compressed images can contain incidental BT/ET byte sequences.
        let fallback = extract_pdf_streams_fallback(bytes);
        if fallback.chars().count() >= min_native {
            return Ok(PdfExtractResult {
                text: fallback,
                method: PdfExtractMethod::StreamFallback,
                page_count: None,
            });
        }
    }

    if !ocr_enabled() {
        return Err(ocr_install_hint(
            "native extraction returned too little text and OCR is disabled (HSM_PDF_OCR=0)",
        ));
    }

    match extract_with_ocr(bytes) {
        Ok((text, pages)) if text.chars().count() >= min_native.saturating_sub(20) => {
            Ok(PdfExtractResult {
                text,
                method: PdfExtractMethod::Ocr,
                page_count: Some(pages),
            })
        }
        Ok((text, pages)) if !text.trim().is_empty() => Ok(PdfExtractResult {
            text,
            method: PdfExtractMethod::Ocr,
            page_count: Some(pages),
        }),
        Ok(_) => Err(ocr_install_hint(
            "OCR ran but recovered almost no text (blank scan or missing language pack)",
        )),
        Err(e) => Err(ocr_install_hint(&e)),
    }
}

fn ocr_install_hint(detail: &str) -> String {
    format!(
        "{detail}. For scanned PDFs install Poppler + Tesseract: \
         `brew install poppler tesseract` (or set HSM_PDF_OCR=0 and pass extracted_text)"
    )
}

fn env_bool(key: &str, default: bool) -> bool {
    match std::env::var(key)
        .ok()
        .map(|s| s.trim().to_ascii_lowercase())
    {
        Some(v) if matches!(v.as_str(), "0" | "false" | "no" | "off") => false,
        Some(v) if matches!(v.as_str(), "1" | "true" | "yes" | "on") => true,
        Some(_) => default,
        None => default,
    }
}

fn ocr_enabled() -> bool {
    env_bool("HSM_PDF_OCR", true)
}

fn min_native_chars() -> usize {
    std::env::var("HSM_PDF_OCR_MIN_NATIVE_CHARS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(80)
}

fn max_ocr_pages() -> u32 {
    std::env::var("HSM_PDF_OCR_MAX_PAGES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(30)
        .clamp(1, 120)
}

fn ocr_lang() -> String {
    std::env::var("HSM_PDF_OCR_LANG")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "eng".to_string())
}

fn normalize_pdf_text(text: &str) -> String {
    text.lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

fn extract_with_pdftotext(bytes: &[u8]) -> Result<String, String> {
    let cmd = std::env::var("HSM_PDF_EXTRACT_CMD").unwrap_or_else(|_| "pdftotext".to_string());
    let mut child = Command::new(&cmd)
        .args(["-layout", "-enc", "UTF-8", "-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn {cmd}: {e}"))?;
    {
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "pdftotext stdin".to_string())?;
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    let mut stdin = stdin;
                    stdin.write_all(bytes)?;
                    Ok::<(), std::io::Error>(())
                })
                .join()
                .map_err(|_| "pdftotext stdin thread panicked".to_string())?
                .map_err(|e| format!("pdftotext write: {e}"))?;
            Ok::<(), String>(())
        })?;
    }
    let out = wait_with_timeout(child, Duration::from_secs(45))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("pdftotext exit {:?}: {}", out.status.code(), err));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Render PDF pages to PNG with `pdftoppm`, then OCR each page with `tesseract`.
fn extract_with_ocr(bytes: &[u8]) -> Result<(String, u32), String> {
    let scratch = tempfile::Builder::new()
        .prefix("hsm-pdf-ocr-")
        .tempdir()
        .map_err(|e| e.to_string())?;
    let scratch_dir = scratch.path().to_path_buf();
    let pdf_path = scratch.path().join("input.pdf");
    let prefix = scratch.path().join("page");
    std::fs::write(&pdf_path, bytes).map_err(|e| format!("temp pdf write: {e}"))?;
    let pp_cmd =
        std::env::var("HSM_PDF_OCR_PDFTOPPM_CMD").unwrap_or_else(|_| "pdftoppm".to_string());
    let max_pages = max_ocr_pages();
    let child = Command::new(&pp_cmd)
        .args([
            "-png",
            "-r",
            "200",
            "-f",
            "1",
            "-l",
            &max_pages.to_string(),
            pdf_path.to_str().ok_or("pdf path")?,
            prefix.to_str().ok_or("prefix path")?,
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn {pp_cmd}: {e}"))?;
    let out = wait_with_timeout_named(child, Duration::from_secs(45), &pp_cmd)?;
    if !out.status.success() {
        return Err(format!("{pp_cmd} failed (is poppler installed?)"));
    }

    let mut images = list_page_images(&scratch_dir)?;
    if images.is_empty() {
        return Err(format!("{pp_cmd} produced no page images"));
    }
    images.sort();

    let tess_cmd = std::env::var("HSM_PDF_OCR_CMD").unwrap_or_else(|_| "tesseract".to_string());
    let lang = ocr_lang();
    let mut parts = Vec::new();
    for (i, img) in images.iter().enumerate() {
        if i as u32 >= max_pages {
            break;
        }
        let page_text = ocr_image(&tess_cmd, img, &lang)?;
        let cleaned = normalize_pdf_text(&page_text);
        if !cleaned.is_empty() {
            parts.push(cleaned);
        }
    }
    if parts.is_empty() {
        return Err("tesseract returned no text across pages".into());
    }
    Ok((parts.join("\n\n"), parts.len() as u32))
}

fn list_page_images(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("png") {
            out.push(path);
        }
    }
    Ok(out)
}

fn ocr_image(tess_cmd: &str, image: &Path, lang: &str) -> Result<String, String> {
    let child = Command::new(tess_cmd)
        .arg(image)
        .arg("stdout")
        .args(["-l", lang, "--psm", "3"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn {tess_cmd}: {e}"))?;
    let out = wait_with_timeout_named(child, Duration::from_secs(45), tess_cmd)?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "tesseract exit {:?}: {}",
            out.status.code(),
            err.trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn wait_with_timeout(
    child: std::process::Child,
    timeout: Duration,
) -> Result<std::process::Output, String> {
    wait_with_timeout_named(child, timeout, "pdftotext")
}

fn wait_with_timeout_named(
    mut child: std::process::Child,
    timeout: Duration,
    label: &str,
) -> Result<std::process::Output, String> {
    #[cfg(unix)]
    {
        use std::thread;
        use std::time::Instant;
        let started = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(_)) => {
                    return child
                        .wait_with_output()
                        .map_err(|e| format!("{label} wait: {e}"));
                }
                Ok(None) => {
                    if started.elapsed() > timeout {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(format!("{label} timed out"));
                    }
                    thread::sleep(Duration::from_millis(50));
                }
                Err(e) => return Err(format!("{label} try_wait: {e}")),
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = timeout;
        child
            .wait_with_output()
            .map_err(|e| format!("{label} wait: {e}"))
    }
}

/// Naive extraction from literal strings in PDF object streams (no external deps).
fn extract_pdf_streams_fallback(bytes: &[u8]) -> String {
    let lossy = String::from_utf8_lossy(bytes);
    let mut out = Vec::new();
    // Parenthesized bytes also occur in image streams and metadata. Only
    // scan inside PDF text objects so those bytes cannot preempt OCR.
    let Ok(objects) = regex::Regex::new(r"(?s)\bBT\b(.*?)\bET\b") else {
        return String::new();
    };
    let Ok(literals) = regex::Regex::new(r"\(((?:\\.|[^\\)]){4,800})\)") else {
        return String::new();
    };
    for object in objects.captures_iter(&lossy) {
        if object[1].contains('\0') {
            continue;
        }
        for literal in literals.captures_iter(&object[1]) {
            let decoded = decode_pdf_paren_string(&literal[1]);
            if decoded.chars().filter(|c| c.is_alphanumeric()).count() >= 8 {
                out.push(decoded);
            }
        }
    }
    normalize_pdf_text(&out.join("\n"))
}

fn decode_pdf_paren_string(raw: &str) -> String {
    let mut s = String::new();
    let mut it = raw.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\\' {
            if let Some(&n) = it.peek() {
                it.next();
                match n {
                    'n' => s.push('\n'),
                    'r' => s.push('\r'),
                    't' => s.push('\t'),
                    '0'..='7' => {
                        let mut octal = String::from(n);
                        for _ in 0..2 {
                            if let Some(&d @ '0'..='7') = it.peek() {
                                octal.push(d);
                                it.next();
                            } else {
                                break;
                            }
                        }
                        if let Ok(value) = u8::from_str_radix(&octal, 8) {
                            s.push(value as char);
                        }
                    }
                    '(' | ')' | '\\' => s.push(n),
                    _ => {
                        s.push('\\');
                        s.push(n);
                    }
                }
            } else {
                s.push('\\');
            }
        } else {
            s.push(c);
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_paren_string_unescapes() {
        assert_eq!(decode_pdf_paren_string(r"Hello\012World"), "Hello\nWorld");
    }

    #[test]
    fn empty_pdf_errors() {
        assert!(extract_pdf_text(&[]).is_err());
    }

    #[test]
    fn stream_fallback_extracts_body_text_without_document_metadata() {
        let body = "This uncompressed text object contains enough readable characters to stand on its own without OCR.";
        let input = format!(
            "%PDF-1.4\n/Title (Internal metadata only)\nstream\nBT ({body}) Tj ET\nendstream"
        );
        let result = extract_pdf_text_detailed(input.as_bytes()).expect("literal text fallback");
        assert_eq!(result.method, PdfExtractMethod::StreamFallback);
        assert_eq!(result.text, body);
    }

    #[test]
    fn ocr_disabled_by_env() {
        // Never change the process environment underneath the parallel scanned-page test.
        if std::env::var("HSM_PDF_OCR").as_deref() != Ok("0") {
            let output = Command::new(std::env::current_exe().unwrap())
                .env("HSM_PDF_OCR", "0")
                .arg("::ocr_disabled_by_env")
                .output()
                .expect("run OCR-disabled test in isolation");
            let report = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && report.contains("1 passed"),
                "{report}"
            );
            return;
        }
        let err = extract_pdf_text(b"%PDF-1.4\n").unwrap_err();
        assert!(err.contains("HSM_PDF_OCR=0"));
    }

    /// Integration: real ICML template PDF in the repo (text-native, not scanned).
    #[test]
    fn extract_repo_icml_example_pdf() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/.claude/skills/hermes-main/research/research-paper-writing/templates/icml2026/example_paper.pdf"
        );
        let bytes = std::fs::read(path).expect("example_paper.pdf");
        let detail = extract_pdf_text_detailed(&bytes).expect("extract");
        assert!(
            detail.text.chars().count() >= 500,
            "expected substantial text, got {} chars via {:?}",
            detail.text.chars().count(),
            detail.method
        );
        let lower = detail.text.to_lowercase();
        assert!(
            lower.contains("abstract") || lower.contains("paper") || lower.contains("learning"),
            "preview: {}",
            detail.text.chars().take(200).collect::<String>()
        );
        eprintln!(
            "extract_repo_icml_example_pdf: method={:?} chars={} pages={:?}",
            detail.method,
            detail.text.chars().count(),
            detail.page_count
        );
    }

    /// Rasterize a real page and wrap its pixels in a PDF with no text layer.
    #[test]
    fn extract_scanned_page_via_ocr() {
        let icml = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/.claude/skills/hermes-main/research/research-paper-writing/templates/icml2026/example_paper.pdf"
        );
        let scratch = tempfile::tempdir().expect("create OCR fixture directory");
        let prefix = scratch.path().join("page");
        let png = prefix.with_extension("png");
        let scan_pdf = scratch.path().join("scan.pdf");
        let status = Command::new("pdftoppm")
            .args([
                "-png",
                "-singlefile",
                "-r",
                "150",
                "-f",
                "1",
                "-l",
                "1",
                icml,
            ])
            .arg(&prefix)
            .status()
            .expect("render ICML fixture with Poppler");
        assert!(status.success() && png.is_file(), "render failed: {status}");
        let status = Command::new("img2pdf")
            .arg(&png)
            .arg("--output")
            .arg(&scan_pdf)
            .status()
            .or_else(|err| match err.kind() {
                std::io::ErrorKind::NotFound => {
                    Command::new("convert").arg(&png).arg(&scan_pdf).status()
                }
                _ => Err(err),
            })
            .expect("create image-only fixture with img2pdf or ImageMagick");
        assert!(
            status.success(),
            "image-only PDF conversion failed: {status}"
        );
        let bytes = std::fs::read(&scan_pdf).expect("scan.pdf");
        let detail = extract_pdf_text_detailed(&bytes).expect("ocr extract");
        assert_eq!(detail.method, PdfExtractMethod::Ocr);
        assert!(
            detail.text.chars().count() >= 200,
            "ocr text too short: {}",
            detail.text.chars().count()
        );
        eprintln!(
            "extract_scanned_page_via_ocr: chars={} pages={:?} preview={}",
            detail.text.chars().count(),
            detail.page_count,
            detail.text.chars().take(120).collect::<String>()
        );
    }
}
