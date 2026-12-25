//! Safe read-only local file preview service for User UI Markdown links
//! (`file://...`, absolute paths, `~/...`, or relative paths resolved against `base_dir`).
//!
//! Exposed ONLY as a User UI Tauri command (never over MCP):
//! - Normalizes `file://` URLs (`file:///...` and `file://localhost/...`), percent-encoding,
//!   and `#L10-L25` line anchors.
//! - Resolves relative paths strictly within `base_dir`, rejecting missing `base_dir`,
//!   `..` traversal escapes, and symlink escapes outside `base_dir`.
//! - Rejects directories, missing files, binary files (NUL byte in first 4KB), and
//!   sensitive credential filenames.
//! - Caps payload size to 512 KB with clean UTF-8 boundary truncation.

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

const MAX_PREVIEW_BYTES: usize = 512 * 1024;
const BINARY_SNIFF_BYTES: usize = 4096;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalFilePreview {
    pub path: String,
    pub file_name: String,
    pub language: String,
    pub is_markdown: bool,
    pub content: String,
    pub truncated: bool,
    pub size_bytes: u64,
    pub line_start: Option<usize>,
    pub line_end: Option<usize>,
}

/// Internal parsed result including whether the path was resolved relative to a base directory.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedFileRef {
    path: PathBuf,
    base_dir_root: Option<PathBuf>,
    line_start: Option<usize>,
    line_end: Option<usize>,
}

/// Parses a `file://...` URL, absolute path, `~/...` path, or relative path (when `base_dir`
/// is supplied), stripping optional `#L10-L25` line anchors.
pub fn parse_local_file_reference(
    raw: &str,
    base_dir: Option<&str>,
) -> Result<(PathBuf, Option<usize>, Option<usize>)> {
    let parsed = parse_local_file_reference_inner(raw, base_dir)?;
    Ok((parsed.path, parsed.line_start, parsed.line_end))
}

fn parse_local_file_reference_inner(raw: &str, base_dir: Option<&str>) -> Result<ParsedFileRef> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("文件路径不能为空"));
    }

    let (without_anchor, anchor) = match trimmed.split_once('#') {
        Some((p, a)) => (p, Some(a)),
        None => (trimmed, None),
    };

    let (line_start, line_end) = parse_line_anchor(anchor);

    let (stripped, is_file_url) = if let Some(rest) = strip_file_scheme(without_anchor) {
        // Handle `file://localhost/path` and `file:///path`
        let normalized = if let Some(after_local) = rest
            .strip_prefix("localhost/")
            .or_else(|| rest.strip_prefix("LOCALHOST/"))
        {
            format!("/{}", after_local)
        } else {
            rest.to_string()
        };
        (normalized, true)
    } else {
        (without_anchor.to_string(), false)
    };

    let decoded = percent_decode_path(&stripped);
    if decoded.is_empty() {
        return Err(anyhow!("文件路径不能为空"));
    }

    // Reject non-file URL schemes (e.g. http:, https:, mailto:)
    if !is_file_url && has_non_drive_scheme(&decoded) {
        return Err(anyhow!("不支持预览非本地文件链接: {}", decoded));
    }

    if let Some(rest) = decoded.strip_prefix("~/") {
        let home = dirs::home_dir().ok_or_else(|| anyhow!("无法解析用户主目录"))?;
        let path = normalize_lexical(&home.join(rest));
        return Ok(ParsedFileRef {
            path,
            base_dir_root: None,
            line_start,
            line_end,
        });
    }

    let candidate = PathBuf::from(&decoded);
    if candidate.is_absolute() {
        return Ok(ParsedFileRef {
            path: normalize_lexical(&candidate),
            base_dir_root: None,
            line_start,
            line_end,
        });
    }

    // Relative path: must resolve strictly within `base_dir`
    let base_raw = base_dir
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("仅支持预览本地绝对路径或工作区相对路径文件: {}", decoded))?;

    let base_expanded = if let Some(rest) = base_raw.strip_prefix("~/") {
        dirs::home_dir()
            .ok_or_else(|| anyhow!("无法解析用户主目录"))?
            .join(rest)
    } else {
        PathBuf::from(base_raw)
    };

    if !base_expanded.is_absolute() {
        return Err(anyhow!("基础工作目录必须为绝对路径: {}", base_raw));
    }

    let base_norm = normalize_lexical(&base_expanded);
    let resolved = resolve_relative_within_base(&base_norm, &candidate)?;

    Ok(ParsedFileRef {
        path: resolved,
        base_dir_root: Some(base_norm),
        line_start,
        line_end,
    })
}

fn strip_file_scheme(input: &str) -> Option<&str> {
    let prefix = input.get(..7)?;
    if prefix.eq_ignore_ascii_case("file://") {
        input.get(7..)
    } else {
        None
    }
}

fn has_non_drive_scheme(input: &str) -> bool {
    if let Some((scheme, _)) = input.split_once(':') {
        if scheme.len() >= 2
            && scheme.as_bytes()[0].is_ascii_alphabetic()
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
        {
            return true;
        }
    }
    false
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Resolves a relative path inside `base_dir`, rejecting any `..` component that escapes above `base_dir`.
fn resolve_relative_within_base(base_dir: &Path, rel: &Path) -> Result<PathBuf> {
    let mut rel_parts: Vec<&std::ffi::OsStr> = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(part) => rel_parts.push(part),
            Component::ParentDir => {
                if rel_parts.pop().is_none() {
                    return Err(anyhow!(
                        "安全限制：相对路径不能越界访问工作目录之外的文件: {}",
                        rel.display()
                    ));
                }
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(anyhow!("无效的相对路径: {}", rel.display()));
            }
        }
    }

    let mut resolved = base_dir.to_path_buf();
    for part in rel_parts {
        resolved.push(part);
    }
    Ok(resolved)
}

fn parse_line_anchor(anchor: Option<&str>) -> (Option<usize>, Option<usize>) {
    let Some(a) = anchor.map(str::trim).filter(|s| !s.is_empty()) else {
        return (None, None);
    };
    let clean = a
        .strip_prefix('L')
        .or_else(|| a.strip_prefix('l'))
        .unwrap_or(a);
    if let Some((s, e)) = clean.split_once('-') {
        let start = s.trim().parse::<usize>().ok().filter(|&n| n > 0);
        let e_clean = e
            .trim()
            .strip_prefix('L')
            .or_else(|| e.trim().strip_prefix('l'))
            .unwrap_or(e.trim());
        let end = e_clean.parse::<usize>().ok().filter(|&n| n > 0);
        return match (start, end) {
            (Some(st), Some(en)) if en < st => (Some(st), Some(st)),
            pair => pair,
        };
    }
    (clean.parse::<usize>().ok().filter(|&n| n > 0), None)
}

fn percent_decode_path(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(crate) fn is_blocked_sensitive_path(path: &Path) -> bool {
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if matches!(
        file_name.as_str(),
        ".env"
            | "id_rsa"
            | "id_ed25519"
            | "id_ecdsa"
            | "mcp_config.json"
            | "credentials.json"
            | ".netrc"
            | ".npmrc"
            | ".git-credentials"
            | ".claude.json"
    ) {
        return true;
    }
    if file_name.starts_with(".env.")
        || file_name.ends_with(".pem")
        || file_name.ends_with(".key")
        || file_name.ends_with(".p12")
    {
        return true;
    }

    let comps: Vec<String> = path
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase())
        .collect();

    if comps
        .iter()
        .any(|c| matches!(c.as_str(), ".ssh" | ".aws" | ".gnupg" | ".kube" | ".docker"))
    {
        return true;
    }

    // Block ~/.codex/auth.json
    if comps
        .windows(2)
        .any(|w| w[0] == ".codex" && w[1] == "auth.json")
    {
        return true;
    }

    // Block ~/.agent-teams/master-workspace (and everything inside it)
    if comps
        .windows(2)
        .any(|w| w[0] == ".agent-teams" && w[1] == "master-workspace")
    {
        return true;
    }
    let master_ws = crate::models::data_dir().join("master-workspace");
    if path == master_ws || path.starts_with(&master_ws) {
        return true;
    }

    let full_lower = path.to_string_lossy().to_ascii_lowercase();
    full_lower.contains("/.ssh/") || full_lower.contains("\\.ssh\\")
}

fn detect_language(path: &Path) -> (&'static str, bool) {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "md" | "markdown" | "mdx" => ("markdown", true),
        "rs" => ("rust", false),
        "ts" | "tsx" | "mts" | "cts" => ("typescript", false),
        "js" | "jsx" | "mjs" | "cjs" => ("javascript", false),
        "json" | "jsonl" | "jsonc" => ("json", false),
        "toml" | "yaml" | "yml" => ("yaml", false),
        "py" => ("python", false),
        "go" => ("go", false),
        "sh" | "zsh" | "bash" => ("bash", false),
        "sql" => ("sql", false),
        "css" | "scss" | "less" => ("css", false),
        "html" | "htm" | "xml" | "svg" => ("xml", false),
        "diff" | "patch" => ("diff", false),
        _ => ("text", false),
    }
}

/// Trims a trailing incomplete UTF-8 multi-byte sequence caused by raw byte truncation.
fn trim_incomplete_utf8_tail(buf: &mut Vec<u8>) {
    if buf.is_empty() {
        return;
    }
    let len = buf.len();
    let lookback_start = len.saturating_sub(4);
    for pos in (lookback_start..len).rev() {
        let b = buf[pos];
        if (b & 0xC0) != 0x80 {
            let expected_len = if b < 0x80 {
                1
            } else if (b & 0xE0) == 0xC0 {
                2
            } else if (b & 0xF0) == 0xE0 {
                3
            } else if (b & 0xF8) == 0xF0 {
                4
            } else {
                return;
            };
            if pos + expected_len > len {
                buf.truncate(pos);
            }
            return;
        }
    }
}

/// Reads a bounded UTF-8 preview of a local file referenced in UI Markdown.
/// Note: UI commands MUST call `read_authorized_local_file_preview` (via
/// `Orchestrator::read_authorized_file_preview`) so absolute/`~/`/`file://` paths
/// are checked against `validate_authorized_path`.
pub fn read_local_file_preview(
    raw_ref: &str,
    base_dir: Option<&str>,
) -> Result<LocalFilePreview> {
    read_local_file_preview_with_authorizer(raw_ref, base_dir, |p| {
        std::fs::canonicalize(p).map_err(|_| anyhow!("文件不存在或无法解析规范路径: {}", p.display()))
    })
}

/// Reads a bounded UTF-8 preview of a local file after passing through an authorization
/// callback (e.g. `Orchestrator::validate_authorized_path`) that returns the canonical path.
pub fn read_authorized_local_file_preview<F>(
    raw_ref: &str,
    base_dir: Option<&str>,
    authorize: F,
) -> Result<LocalFilePreview>
where
    F: FnOnce(&Path) -> Result<PathBuf>,
{
    read_local_file_preview_with_authorizer(raw_ref, base_dir, authorize)
}

fn read_local_file_preview_with_authorizer<F>(
    raw_ref: &str,
    base_dir: Option<&str>,
    authorize: F,
) -> Result<LocalFilePreview>
where
    F: FnOnce(&Path) -> Result<PathBuf>,
{
    let parsed = parse_local_file_reference_inner(raw_ref, base_dir)?;
    if is_blocked_sensitive_path(&parsed.path) {
        return Err(anyhow!("出于安全保护，不支持直接预览敏感凭证文件"));
    }

    // Fail-closed canonicalization & authorization check
    let canon_path = authorize(&parsed.path)?;
    if is_blocked_sensitive_path(&canon_path) {
        return Err(anyhow!("出于安全保护，不支持直接预览敏感凭证文件"));
    }
    if let Some(base_root) = &parsed.base_dir_root {
        let canon_base = std::fs::canonicalize(base_root)
            .map_err(|_| anyhow!("基础工作目录不存在或无法解析: {}", base_root.display()))?;
        if !canon_path.starts_with(&canon_base) {
            return Err(anyhow!(
                "安全限制：符号链接目标超出工作目录范围: {}",
                parsed.path.display()
            ));
        }
    }

    // Open the canonicalized path directly and inspect its handle metadata
    let mut file = File::open(&canon_path)
        .map_err(|_| anyhow!("文件不存在或无法读取: {}", canon_path.display()))?;
    let meta = file
        .metadata()
        .map_err(|_| anyhow!("无法读取文件元数据: {}", canon_path.display()))?;
    if !meta.is_file() {
        return Err(anyhow!("目标不是可预览的普通文件: {}", canon_path.display()));
    }

    let size_bytes = meta.len();
    let mut buf = Vec::with_capacity((size_bytes as usize).min(MAX_PREVIEW_BYTES + 1));
    file.by_ref()
        .take((MAX_PREVIEW_BYTES + 1) as u64)
        .read_to_end(&mut buf)?;

    let truncated = buf.len() > MAX_PREVIEW_BYTES;
    if truncated {
        buf.truncate(MAX_PREVIEW_BYTES);
        trim_incomplete_utf8_tail(&mut buf);
    }

    // Binary guard (NUL byte in first 4KB)
    let sample_len = buf.len().min(BINARY_SNIFF_BYTES);
    if buf[..sample_len].contains(&0) {
        return Err(anyhow!("二进制文件暂不支持文本预览，请点击在 IDE 中打开"));
    }

    let content = String::from_utf8_lossy(&buf).into_owned();
    let file_name = canon_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file")
        .to_string();
    let (lang, is_markdown) = detect_language(&canon_path);

    Ok(LocalFilePreview {
        path: canon_path.to_string_lossy().into_owned(),
        file_name,
        language: lang.to_string(),
        is_markdown,
        content,
        truncated,
        size_bytes,
        line_start: parsed.line_start,
        line_end: parsed.line_end,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn test_parse_local_file_reference_with_anchors_and_encoding() {
        let (p, s, e) =
            parse_local_file_reference("file:///tmp/my%20doc.md#L10-L25", None).unwrap();
        assert_eq!(p, PathBuf::from("/tmp/my doc.md"));
        assert_eq!(s, Some(10));
        assert_eq!(e, Some(25));

        let (p_local, s_local, e_local) =
            parse_local_file_reference("file://localhost/tmp/hello%20world.rs#L7", None).unwrap();
        assert_eq!(p_local, PathBuf::from("/tmp/hello world.rs"));
        assert_eq!(s_local, Some(7));
        assert_eq!(e_local, None);

        let (p2, s2, e2) = parse_local_file_reference("/tmp/foo.rs#L42", None).unwrap();
        assert_eq!(p2, PathBuf::from("/tmp/foo.rs"));
        assert_eq!(s2, Some(42));
        assert_eq!(e2, None);

        // Relative path rejected without base_dir
        assert!(parse_local_file_reference("relative/path.md", None).is_err());
    }

    #[test]
    fn test_relative_path_resolution_and_traversal_rejection() {
        let base = "/tmp/agent-teams-ws";
        let (resolved, s, e) =
            parse_local_file_reference("docs/ARCHITECTURE.md#L5-L18", Some(base)).unwrap();
        assert_eq!(resolved, PathBuf::from("/tmp/agent-teams-ws/docs/ARCHITECTURE.md"));
        assert_eq!(s, Some(5));
        assert_eq!(e, Some(18));

        let (nested, _, _) =
            parse_local_file_reference("./src/../docs/guide.md", Some(base)).unwrap();
        assert_eq!(nested, PathBuf::from("/tmp/agent-teams-ws/docs/guide.md"));

        // Escaping base_dir via `..` must be rejected
        assert!(parse_local_file_reference("../secret.txt", Some(base)).is_err());
        assert!(parse_local_file_reference("docs/../../etc/passwd", Some(base)).is_err());
    }

    #[test]
    fn test_read_local_file_preview_reads_markdown_and_blocks_sensitive() {
        let dir = std::env::temp_dir().join(format!("preview-dir-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let md_file = dir.join("audit report.md");
        std::fs::write(&md_file, "# Audit Report\n\nAll good.\n").unwrap();

        let encoded_url = format!(
            "file://{}/audit%20report.md#L1-L3",
            dir.display()
        );
        let preview = read_local_file_preview(&encoded_url, None).unwrap();
        assert!(preview.is_markdown);
        assert_eq!(preview.language, "markdown");
        assert_eq!(preview.file_name, "audit report.md");
        assert_eq!(preview.line_start, Some(1));
        assert_eq!(preview.line_end, Some(3));
        assert!(preview.content.contains("# Audit Report"));
        assert!(!preview.truncated);

        // Relative resolution against base_dir
        let rel_preview =
            read_local_file_preview("audit report.md", Some(&dir.to_string_lossy())).unwrap();
        assert_eq!(rel_preview.content, preview.content);

        // Directory rejection
        assert!(read_local_file_preview(&dir.to_string_lossy(), None).is_err());

        // Binary file rejection
        let bin_file = dir.join("sample.bin");
        std::fs::write(&bin_file, b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR").unwrap();
        let bin_err = read_local_file_preview(&bin_file.to_string_lossy(), None)
            .unwrap_err()
            .to_string();
        assert!(bin_err.contains("IDE"));

        // Clean UTF-8 truncation at 512 KB (using 3-byte Chinese characters)
        let big_file = dir.join("big.txt");
        let unit = "你好世界测试文本\n";
        let repeated = unit.repeat((MAX_PREVIEW_BYTES / unit.len()) + 10);
        std::fs::write(&big_file, &repeated).unwrap();
        let big_preview = read_local_file_preview(&big_file.to_string_lossy(), None).unwrap();
        assert!(big_preview.truncated);
        assert!(!big_preview.content.contains('\u{FFFD}'));
        assert!(big_preview.content.len() <= MAX_PREVIEW_BYTES);

        let _ = std::fs::remove_dir_all(&dir);

        // Sensitive credential files must be blocked
        for blocked in [
            "/Users/demo/.ssh/id_rsa",
            "/Users/demo/.ssh/id_ed25519",
            "/Users/demo/.ssh/id_ecdsa",
            "/Users/demo/.ssh/config",
            "/Users/demo/project/.env",
            "/Users/demo/project/.env.local",
            "/Users/demo/project/server.pem",
            "/Users/demo/project/private.key",
            "/Users/demo/project/cert.p12",
            "/Users/demo/.gemini/config/mcp_config.json",
            "/Users/demo/project/credentials.json",
            "/Users/demo/.netrc",
            "/Users/demo/.npmrc",
            "/Users/demo/.aws/credentials",
            "/Users/demo/.gnupg/secring.gpg",
            "/Users/demo/.kube/config",
            "/Users/demo/.docker/config.json",
            "/Users/demo/.git-credentials",
            "/Users/demo/.claude.json",
            "/Users/demo/.codex/auth.json",
            "/Users/demo/.agent-teams/master-workspace/notes.md",
        ] {
            assert!(
                read_local_file_preview(blocked, None).is_err(),
                "expected sensitive path to be blocked: {}",
                blocked
            );
        }
    }
}
