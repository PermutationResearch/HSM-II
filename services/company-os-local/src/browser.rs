use anyhow::{ensure, Result};

/// Import an HTML export through the system WebKit text importer. No URLs,
/// cookies, browser sessions or executable page content enter this interface.
pub fn read_html(html: &str) -> Result<String> {
    ensure!(html.len() <= 48 * 1024, "HTML export exceeds 48 KiB");
    let document = format!(
        r#"<meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'">{html}"#
    );
    let rendered = crate::sandbox::render(&document)?;
    let text = rendered.trim().to_owned();
    ensure!(!text.is_empty(), "No readable text in HTML export");
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_oversized_exports() {
        assert!(read_html(&"x".repeat(48 * 1024 + 1)).is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn imports_visible_text_without_script_or_external_resources() {
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let text = read_html(&format!(
            r#"<h1>Atelier &amp; Café</h1><script>document.write('script ran')</script>
            <span hidden>internal</span><div style="display:none">secret</div>
            <img src="http://{address}/request"><p>Collected</p>"#
        ))
        .unwrap();
        assert!(
            text.contains("Atelier & Café") && text.contains("Collected"),
            "{text}"
        );
        assert!(
            !text.contains("script ran") && !text.contains("internal") && !text.contains("secret")
        );
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}
