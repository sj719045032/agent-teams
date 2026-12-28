use crate::models::{data_dir, Attachment};
use anyhow::{anyhow, Result};
use base64::Engine;
use chrono::Utc;
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub const MAX_ATTACHMENT_BYTES: usize = 20 * 1024 * 1024; // 20 MB per attachment
pub const MAX_ATTACHMENTS_PER_MESSAGE: usize = 5;

pub fn attachments_dir() -> PathBuf {
    data_dir().join("attachments")
}

/// Returns true when the MIME type represents an image rendered as thumbnail / vision block.
pub fn is_image_mime(mime: &str) -> bool {
    mime.trim().to_ascii_lowercase().starts_with("image/")
}

/// Detect image MIME type and canonical extension strictly from file magic bytes.
pub fn detect_image_type(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.len() >= 8 && bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some(("image/png", "png"));
    }
    if bytes.len() >= 3 && bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(("image/jpeg", "jpg"));
    }
    if bytes.len() >= 6 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        return Some(("image/gif", "gif"));
    }
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        return Some(("image/webp", "webp"));
    }
    None
}

fn is_blocked_executable_ext(ext: &str) -> bool {
    matches!(
        ext,
        "exe"
            | "dll"
            | "so"
            | "dylib"
            | "app"
            | "dmg"
            | "pkg"
            | "msi"
            | "bat"
            | "cmd"
            | "com"
            | "scr"
            | "bin"
    )
}

fn lookup_text_or_code_mime(ext: &str) -> Option<&'static str> {
    match ext {
        "md" | "markdown" => Some("text/markdown"),
        "txt" | "text" | "log" | "out" => Some("text/plain"),
        "json" | "jsonl" | "ndjson" => Some("application/json"),
        "yaml" | "yml" => Some("text/yaml"),
        "toml" => Some("application/toml"),
        "csv" => Some("text/csv"),
        "tsv" => Some("text/tab-separated-values"),
        "xml" | "plist" | "svg" => Some("application/xml"),
        "html" | "htm" => Some("text/html"),
        "css" | "scss" | "less" => Some("text/css"),
        "sql" => Some("application/sql"),
        "diff" | "patch" => Some("text/x-diff"),
        "ini" | "conf" | "cfg" | "env" | "properties" => Some("text/plain"),
        "rs" | "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "py" | "go" | "java" | "kt"
        | "kts" | "swift" | "c" | "cc" | "cpp" | "cxx" | "h" | "hpp" | "cs" | "rb" | "php"
        | "lua" | "r" | "sh" | "bash" | "zsh" | "fish" | "graphql" | "gql" | "proto" | "vue"
        | "svelte" | "tex" | "rtf" => Some("text/plain"),
        _ => None,
    }
}

fn lookup_archive_or_office_mime(ext: &str) -> Option<&'static str> {
    match ext {
        "docx" => {
            Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document")
        }
        "xlsx" => Some("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
        "pptx" => {
            Some("application/vnd.openxmlformats-officedocument.presentationml.presentation")
        }
        "odt" => Some("application/vnd.oasis.opendocument.text"),
        "ods" => Some("application/vnd.oasis.opendocument.spreadsheet"),
        "zip" => Some("application/zip"),
        _ => None,
    }
}

fn extension_lower(name: Option<&str>) -> Option<String> {
    let raw = name?.trim();
    let ext = Path::new(raw).extension()?.to_str()?;
    let lower = ext.trim().to_ascii_lowercase();
    if lower.is_empty() {
        None
    } else {
        Some(lower)
    }
}

/// Fast path check used by drag-and-drop classification to decide if a dropped non-image
/// regular file is an allowed document/code/log/archive attachment.
pub fn is_supported_dropped_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        let low = ext.to_ascii_lowercase();
        if is_blocked_executable_ext(&low) {
            return false;
        }
        if low == "pdf"
            || lookup_text_or_code_mime(&low).is_some()
            || lookup_archive_or_office_mime(&low).is_some()
        {
            return true;
        }
        return false;
    }
    // Allow extensionless common text files (README, Makefile, Dockerfile, LICENSE, etc.)
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        let low = name.to_ascii_lowercase();
        if matches!(
            low.as_str(),
            "readme" | "license" | "makefile" | "dockerfile" | "justfile" | "procfile"
        ) {
            return true;
        }
    }
    false
}

/// Detects canonical `(mime_type, ext)` for any supported attachment (images, PDFs, Office/ZIP
/// documents, and UTF-8 text/code/log/config files), rejecting executables and corrupt binaries.
pub fn detect_attachment_type(bytes: &[u8], file_name: Option<&str>) -> Result<(&'static str, String)> {
    // 1. Magic-byte verified images always win (handles clipboard paste with generic filename)
    if let Some((mime, ext)) = detect_image_type(bytes) {
        return Ok((mime, ext.to_string()));
    }

    let ext = extension_lower(file_name);
    if let Some(ref e) = ext {
        if is_blocked_executable_ext(e) {
            return Err(anyhow!("出于安全保护，不支持上传可执行文件 (.{})", e));
        }
    }

    // 2. PDF magic bytes
    if bytes.starts_with(b"%PDF-") {
        return Ok(("application/pdf", "pdf".to_string()));
    }

    // 3. ZIP / Office OpenXML container magic (`PK\x03\x04`)
    if bytes.len() >= 4 && &bytes[..4] == b"PK\x03\x04" {
        if let Some(ref e) = ext {
            if let Some(mime) = lookup_archive_or_office_mime(e) {
                return Ok((mime, e.clone()));
            }
        }
    }

    // 4. Text / code / log / config files (strictly reject NUL-stuffed binary payloads)
    let is_clean_utf8 = !bytes.contains(&0) && std::str::from_utf8(bytes).is_ok();
    if let Some(ref e) = ext {
        if let Some(mime) = lookup_text_or_code_mime(e) {
            if !is_clean_utf8 {
                return Err(anyhow!(
                    "文件 .{} 包含二进制或非 UTF-8 内容，无法作为文本附件上传",
                    e
                ));
            }
            return Ok((mime, e.clone()));
        }
        // Reject fake image extension with non-image bytes
        if matches!(e.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp") {
            return Err(anyhow!("图片内容无效或已损坏（.{}）", e));
        }
    } else if is_clean_utf8 {
        return Ok(("text/plain", "txt".to_string()));
    }

    Err(anyhow!(
        "不支持该文件格式，支持图片（PNG/JPEG/WebP/GIF）、PDF、Office 文档（DOCX/XLSX/PPTX）及常见文本/日志/代码文件"
    ))
}

fn sanitize_filename(name: &str, ext: &str) -> String {
    let base = Path::new(name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("attachment");
    let cleaned: String = base
        .chars()
        .filter(|c| !c.is_control() && *c != '/' && *c != '\\')
        .take(80)
        .collect();
    if cleaned.trim().is_empty() {
        format!("attachment.{}", ext)
    } else {
        cleaned
    }
}

pub fn save_attachment_bytes(bytes: &[u8], file_name: Option<&str>) -> Result<Attachment> {
    if bytes.is_empty() {
        return Err(anyhow!("文件内容为空"));
    }
    if bytes.len() > MAX_ATTACHMENT_BYTES {
        return Err(anyhow!(
            "单个附件不能超过 {} MB",
            MAX_ATTACHMENT_BYTES / (1024 * 1024)
        ));
    }
    let (mime_type, ext) = detect_attachment_type(bytes, file_name)?;

    let dir = attachments_dir();
    std::fs::create_dir_all(&dir)?;

    let id = format!("att_{}", Uuid::new_v4().simple());
    let storage_path = dir.join(format!("{}.{}", id, ext));
    std::fs::write(&storage_path, bytes)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&storage_path, std::fs::Permissions::from_mode(0o600));
    }

    let default_name = if is_image_mime(mime_type) {
        "pasted-image"
    } else {
        "attachment"
    };
    let safe_name = sanitize_filename(file_name.unwrap_or(default_name), &ext);
    Ok(Attachment {
        id,
        file_name: safe_name,
        mime_type: mime_type.to_string(),
        storage_path: storage_path.to_string_lossy().to_string(),
        byte_size: bytes.len() as i64,
        created_at: Utc::now().timestamp_millis(),
    })
}

pub fn save_attachment_from_path(src_path: &str) -> Result<Attachment> {
    let p = Path::new(src_path.trim());
    if !p.exists() || !p.is_file() {
        return Err(anyhow!("文件不存在: {}", src_path));
    }
    let meta = std::fs::metadata(p)?;
    if meta.len() as usize > MAX_ATTACHMENT_BYTES {
        return Err(anyhow!(
            "单个附件不能超过 {} MB",
            MAX_ATTACHMENT_BYTES / (1024 * 1024)
        ));
    }
    let bytes = std::fs::read(p)?;
    let name = p.file_name().and_then(|s| s.to_str());
    save_attachment_bytes(&bytes, name)
}

/// Backward-compatible alias delegating to `save_attachment_bytes`.
pub fn save_image_bytes(bytes: &[u8], file_name: Option<&str>) -> Result<Attachment> {
    save_attachment_bytes(bytes, file_name)
}

/// Backward-compatible alias delegating to `save_attachment_from_path`.
pub fn save_image_from_path(src_path: &str) -> Result<Attachment> {
    save_attachment_from_path(src_path)
}

/// Returns true when the attachment's MIME type is a UTF-8 text/code/config document that can
/// be safely previewed inline for Master context.
pub fn is_inline_text_mime(mime: &str) -> bool {
    let m = mime.trim().to_ascii_lowercase();
    m.starts_with("text/")
        || matches!(
            m.as_str(),
            "application/json" | "application/toml" | "application/xml" | "application/sql"
        )
}

/// Extracts a bounded UTF-8 preview snippet from a text/code attachment for Master prompt
/// context (returns `None` for images, PDFs, Office binaries, or unreadable files).
pub fn extract_text_preview(att: &Attachment, max_chars: usize) -> Option<String> {
    if !is_inline_text_mime(&att.mime_type) {
        return None;
    }
    let bytes = std::fs::read(&att.storage_path).ok()?;
    if bytes.contains(&0) {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let total_chars = trimmed.chars().count();
    if total_chars <= max_chars {
        Some(trimmed.to_string())
    } else {
        let prefix: String = trimmed.chars().take(max_chars).collect();
        Some(format!(
            "{}\n...[已截断，完整内容共 {} 字符，可直接读取文件查看全文]",
            prefix, total_chars
        ))
    }
}

/// Copies a non-image attachment into `<workspace>/.attachments/` (`0o600`) so sandboxed
/// Master CLIs (`agy --sandbox`, `claude`, `codex`) can directly inspect PDFs, Office docs,
/// or large files inside their own workspace directory.
pub fn stage_file_into_workspace(att: &Attachment, workspace: &Path) -> Result<PathBuf> {
    let dest_dir = workspace.join(".attachments");
    std::fs::create_dir_all(&dest_dir)?;
    let safe_base: String = att
        .file_name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    let file_part = if safe_base.trim_matches('.').is_empty() {
        format!("{}.bin", att.id)
    } else {
        format!("{}_{}", att.id, safe_base)
    };
    let dest = dest_dir.join(file_part);
    std::fs::copy(&att.storage_path, &dest)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o600));
    }
    Ok(dest)
}

pub fn read_attachment_base64(att: &Attachment) -> Result<String> {
    let bytes = std::fs::read(&att.storage_path)?;
    Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
}

pub fn read_attachment_data_url(att: &Attachment) -> Result<String> {
    let b64 = read_attachment_base64(att)?;
    Ok(format!("data:{};base64,{}", att.mime_type, b64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_detect_image_magic_bytes() {
        let png = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00];
        assert_eq!(detect_image_type(&png), Some(("image/png", "png")));

        let jpg = [0xFF, 0xD8, 0xFF, 0xE0];
        assert_eq!(detect_image_type(&jpg), Some(("image/jpeg", "jpg")));

        let gif = b"GIF89a...";
        assert_eq!(detect_image_type(gif), Some(("image/gif", "gif")));

        let webp = b"RIFF\x24\x00\x00\x00WEBP";
        assert_eq!(detect_image_type(webp), Some(("image/webp", "webp")));

        assert_eq!(detect_image_type(b"<html>not an image</html>"), None);
        assert_eq!(detect_image_type(b""), None);
    }

    #[test]
    fn test_detect_general_file_types_and_reject_unsafe_payloads() {
        // PDF magic bytes
        let (mime, ext) = detect_attachment_type(b"%PDF-1.7\n...", Some("spec.pdf")).unwrap();
        assert_eq!(mime, "application/pdf");
        assert_eq!(ext, "pdf");

        // Office DOCX ZIP magic
        let (mime, ext) =
            detect_attachment_type(b"PK\x03\x04dummy", Some("prd.docx")).unwrap();
        assert!(mime.contains("wordprocessingml"));
        assert_eq!(ext, "docx");

        // Markdown & JSON text
        let (mime, ext) = detect_attachment_type(b"# Title\nhello", Some("notes.md")).unwrap();
        assert_eq!(mime, "text/markdown");
        assert_eq!(ext, "md");

        let (mime, ext) =
            detect_attachment_type(b"{\"ok\":true}", Some("config.json")).unwrap();
        assert_eq!(mime, "application/json");
        assert_eq!(ext, "json");

        // Reject executables, fake images, and NUL-stuffed binary disguised as .txt
        assert!(detect_attachment_type(b"MZ...", Some("evil.exe")).is_err());
        assert!(detect_attachment_type(b"#!/bin/sh\nrm -rf /", Some("fake.png")).is_err());
        assert!(detect_attachment_type(b"abc\0def", Some("fake.txt")).is_err());
        assert!(save_attachment_bytes(b"", Some("empty.md")).is_err());
    }
}
