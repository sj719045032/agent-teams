use crate::models::{data_dir, Attachment};
use anyhow::{anyhow, Result};
use base64::Engine;
use chrono::Utc;
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub const MAX_ATTACHMENT_BYTES: usize = 10 * 1024 * 1024; // 10 MB per image
pub const MAX_ATTACHMENTS_PER_MESSAGE: usize = 5;

pub fn attachments_dir() -> PathBuf {
    data_dir().join("attachments")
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

fn sanitize_filename(name: &str, ext: &str) -> String {
    let base = Path::new(name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("image");
    let cleaned: String = base
        .chars()
        .filter(|c| !c.is_control() && *c != '/' && *c != '\\')
        .take(80)
        .collect();
    if cleaned.trim().is_empty() {
        format!("image.{}", ext)
    } else {
        cleaned
    }
}

pub fn save_image_bytes(bytes: &[u8], file_name: Option<&str>) -> Result<Attachment> {
    if bytes.is_empty() {
        return Err(anyhow!("图片内容为空"));
    }
    if bytes.len() > MAX_ATTACHMENT_BYTES {
        return Err(anyhow!(
            "单张图片不能超过 {} MB",
            MAX_ATTACHMENT_BYTES / (1024 * 1024)
        ));
    }
    let (mime_type, ext) = detect_image_type(bytes)
        .ok_or_else(|| anyhow!("仅支持 PNG / JPEG / WebP / GIF 格式的图片"))?;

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

    let safe_name = sanitize_filename(file_name.unwrap_or("pasted-image"), ext);
    Ok(Attachment {
        id,
        file_name: safe_name,
        mime_type: mime_type.to_string(),
        storage_path: storage_path.to_string_lossy().to_string(),
        byte_size: bytes.len() as i64,
        created_at: Utc::now().timestamp_millis(),
    })
}

pub fn save_image_from_path(src_path: &str) -> Result<Attachment> {
    let p = Path::new(src_path.trim());
    if !p.exists() || !p.is_file() {
        return Err(anyhow!("图片文件不存在: {}", src_path));
    }
    let meta = std::fs::metadata(p)?;
    if meta.len() as usize > MAX_ATTACHMENT_BYTES {
        return Err(anyhow!(
            "单张图片不能超过 {} MB",
            MAX_ATTACHMENT_BYTES / (1024 * 1024)
        ));
    }
    let bytes = std::fs::read(p)?;
    let name = p.file_name().and_then(|s| s.to_str());
    save_image_bytes(&bytes, name)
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
    fn test_reject_invalid_and_oversized_images() {
        assert!(save_image_bytes(b"", Some("empty.png")).is_err());
        assert!(save_image_bytes(b"#!/bin/sh\nrm -rf /", Some("fake.png")).is_err());
    }
}
