//! Attachments - Image and document handling

use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt;

const MAX_ATTACHMENT_BYTES: u64 = 16 * 1024 * 1024;

/// Attachment type
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum AttachmentType {
    Image,
    Document,
    Code,
    Data,
}

/// File attachment
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Attachment {
    pub name: String,
    pub mime_type: String,
    pub attachment_type: AttachmentType,
    pub data: Vec<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_content: Option<String>,
}

/// Sniff an image mime type from magic bytes. Falls back to `image/png` for
/// unrecognized data (matching the previous unconditional default).
fn sniff_image_mime(data: &[u8]) -> &'static str {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if data.starts_with(b"\xFF\xD8\xFF") {
        "image/jpeg"
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        "image/gif"
    } else if data.len() >= 12 && data.starts_with(b"RIFF") && matches!(&data[8..12], b"WEBP") {
        "image/webp"
    } else {
        "image/png"
    }
}

impl Attachment {
    /// Create image attachment from bytes.
    ///
    /// The mime type is sniffed from the leading magic bytes so JPEG/GIF/WebP data
    /// isn't mislabelled as PNG; unrecognized data falls back to `image/png` (the
    /// prior, unconditional default).
    pub fn image(name: impl Into<String>, data: Vec<u8>) -> Self {
        let mime_type = sniff_image_mime(&data).to_string();
        Self {
            name: name.into(),
            mime_type,
            attachment_type: AttachmentType::Image,
            data,
            text_content: None,
        }
    }

    /// Create document attachment
    pub fn document(name: impl Into<String>, mime_type: impl Into<String>, data: Vec<u8>) -> Self {
        Self {
            name: name.into(),
            mime_type: mime_type.into(),
            attachment_type: AttachmentType::Document,
            data,
            text_content: None,
        }
    }

    /// Create code attachment
    pub fn code(name: impl Into<String>, content: impl Into<String>) -> Self {
        let content = content.into();
        Self {
            name: name.into(),
            mime_type: "text/plain".to_string(),
            attachment_type: AttachmentType::Code,
            data: content.clone().into_bytes(),
            text_content: Some(content),
        }
    }

    /// Create from file path
    pub async fn from_path(path: impl AsRef<std::path::Path>) -> Result<Self, std::io::Error> {
        let path = path.as_ref();
        let metadata = tokio::fs::symlink_metadata(path).await?;
        if metadata.file_type().is_symlink() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "refusing to read symlinked attachment",
            ));
        }
        if !metadata.is_file() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "attachment path must be a regular file",
            ));
        }
        if metadata.len() > MAX_ATTACHMENT_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("attachment exceeds {MAX_ATTACHMENT_BYTES} bytes"),
            ));
        }

        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("unknown")
            .to_string();

        // The symlink_metadata check above and this open are separate path lookups
        // (check-then-open race); pass O_NOFOLLOW so a symlink swapped in between the
        // two calls fails the open instead of being silently followed, matching the
        // pattern used elsewhere in this codebase (e.g. harness/approval.rs, vcs_broker).
        #[cfg(unix)]
        let file = tokio::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)
            .await?;
        #[cfg(not(unix))]
        let file = tokio::fs::File::open(path).await?;
        let mut data = Vec::with_capacity(metadata.len() as usize);
        file.take(MAX_ATTACHMENT_BYTES.saturating_add(1))
            .read_to_end(&mut data)
            .await?;
        if data.len() as u64 > MAX_ATTACHMENT_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("attachment exceeds {MAX_ATTACHMENT_BYTES} bytes"),
            ));
        }

        let mime_type = match path.extension() {
            Some(ext) => match ext.to_str() {
                Some("png") => "image/png",
                Some("jpg") | Some("jpeg") => "image/jpeg",
                Some("gif") => "image/gif",
                Some("webp") => "image/webp",
                Some("pdf") => "application/pdf",
                Some("txt") => "text/plain",
                Some("md") => "text/markdown",
                Some("rs") => "text/rust",
                Some("js") => "text/javascript",
                Some("py") => "text/python",
                _ => "application/octet-stream",
            },
            None => "application/octet-stream",
        }
        .to_string();

        let attachment_type = if mime_type.starts_with("image/") {
            AttachmentType::Image
        } else if mime_type.starts_with("text/")
            || path
                .extension()
                .map(|e| e == "rs" || e == "js" || e == "py")
                .unwrap_or(false)
        {
            AttachmentType::Code
        } else {
            AttachmentType::Document
        };

        let text_content = if attachment_type == AttachmentType::Code || mime_type == "text/plain" {
            std::str::from_utf8(&data).ok().map(ToOwned::to_owned)
        } else {
            None
        };

        Ok(Self {
            name,
            mime_type,
            attachment_type,
            data,
            text_content,
        })
    }

    /// Get size in bytes
    pub fn size(&self) -> usize {
        self.data.len()
    }

    /// Format for LLM context
    pub fn to_context_string(&self) -> String {
        match &self.text_content {
            Some(text) => format!("```{}\n{}\n```", self.name, text),
            None => format!("[Attachment: {} ({} bytes)]", self.name, self.size()),
        }
    }
}

/// Attachment builder
pub struct AttachmentBuilder {
    name: String,
    mime_type: String,
    attachment_type: AttachmentType,
    data: Vec<u8>,
    text_content: Option<String>,
}

impl AttachmentBuilder {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            mime_type: "application/octet-stream".to_string(),
            attachment_type: AttachmentType::Data,
            data: Vec::new(),
            text_content: None,
        }
    }

    pub fn mime_type(mut self, mime: impl Into<String>) -> Self {
        self.mime_type = mime.into();
        self
    }

    pub fn attachment_type(mut self, att_type: AttachmentType) -> Self {
        self.attachment_type = att_type;
        self
    }

    pub fn data(mut self, data: Vec<u8>) -> Self {
        self.data = data;
        self
    }

    pub fn text_content(mut self, text: impl Into<String>) -> Self {
        self.text_content = Some(text.into());
        self
    }

    pub fn build(self) -> Attachment {
        Attachment {
            name: self.name,
            mime_type: self.mime_type,
            attachment_type: self.attachment_type,
            data: self.data,
            text_content: self.text_content,
        }
    }
}
