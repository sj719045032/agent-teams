//! Single-source-of-truth Master UI directive extractor (`<ui_cards>` & `<next_actions>`).
//!
//! Enforces `AGENTS.md §1.3` ("Events != Prompts"):
//! - LLM output directives are extracted ONCE at the backend persistence boundary.
//! - Persisted `MasterMessage` records store clean Markdown `content` alongside first-class
//!   structured `ui_cards` and `next_actions` fields — never leaking XML directive tags into
//!   SQLite or forcing frontend components to re-parse historical strings.
//! - Live streaming events (`master-stream`) pass through `strip_streaming_directive_tail`
//!   so in-progress trailing directive tags are hidden cleanly without frontend string parsers.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

pub const REGISTERED_WIDGET_TYPES: &[&str] = &[
    "tasks",
    "projects",
    "repos",
    "sessions",
    "workflows",
    "backlog",
];
const SINGLETON_CARD_TYPES: &[&str] = &[
    "tasks",
    "projects",
    "repos",
    "sessions",
    "workflows",
    "backlog",
];
const MAX_NEXT_ACTIONS: usize = 4;

fn default_true() -> bool {
    true
}

/// First-class follow-up quick action button attached to a `MasterMessage`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NextActionChip {
    pub label: String,
    pub prompt: String,
    #[serde(default = "default_true")]
    pub send: bool,
}

/// Result of extracting structured UI directives from raw Master LLM output.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExtractedMasterDirectives {
    pub clean_text: String,
    pub ui_cards: Vec<Value>,
    pub next_actions: Vec<NextActionChip>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DirectiveTag {
    UiCards,
    NextActions,
}

impl DirectiveTag {
    fn open(self) -> &'static str {
        match self {
            DirectiveTag::UiCards => "<ui_cards>",
            DirectiveTag::NextActions => "<next_actions>",
        }
    }

    fn close(self) -> &'static str {
        match self {
            DirectiveTag::UiCards => "</ui_cards>",
            DirectiveTag::NextActions => "</next_actions>",
        }
    }
}

const ALL_TAGS: [DirectiveTag; 2] = [DirectiveTag::UiCards, DirectiveTag::NextActions];

#[derive(Debug, Clone, Copy)]
struct Span {
    start: usize,
    end: usize,
}

#[derive(Debug, Clone, Copy)]
struct DirectiveFenceSpan {
    start: usize,
    end: usize,
    inner_start: usize,
    inner_end: usize,
}

#[derive(Debug, Clone)]
struct DirectiveMatch {
    tag: DirectiveTag,
    start: usize,
    end: usize,
    body: String,
}

#[derive(Debug, Default)]
struct CodeScanResult {
    protected_spans: Vec<Span>,
    directive_fences: Vec<DirectiveFenceSpan>,
    unclosed_directive_fence_start: Option<usize>,
}

fn is_inside_spans(pos: usize, spans: &[Span]) -> bool {
    for s in spans {
        if pos < s.start {
            return false;
        }
        if pos >= s.start && pos < s.end {
            return true;
        }
    }
    false
}

fn canonical_widget_type(raw: &str) -> Option<&'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.eq_ignore_ascii_case("workflow") {
        return Some("workflows");
    }
    REGISTERED_WIDGET_TYPES
        .iter()
        .copied()
        .find(|&registered| registered.eq_ignore_ascii_case(trimmed))
}

fn is_widget_type_prefix(lower: &str) -> bool {
    REGISTERED_WIDGET_TYPES
        .iter()
        .any(|registered| registered.starts_with(lower))
}

fn parse_top_level_card_shorthand(trimmed: &str) -> Option<&'static str> {
    let trimmed = trimmed.trim();
    if let Some(card_type) = canonical_widget_type(trimmed) {
        return Some(card_type);
    }
    if trimmed.starts_with('"') {
        if let Ok(s) = serde_json::from_str::<String>(trimmed) {
            return canonical_widget_type(&s);
        }
    }
    None
}

/// Checks whether a trimmed directive payload looks like a real `<ui_cards>` / `<next_actions>`
/// payload (JSON `[...]` / `{...}`, empty, or top-level registered card type shorthand for
/// `<ui_cards>`) rather than prose mentions like `禁止在 <next_actions> 中引导...`.
fn looks_like_directive_body(tag: DirectiveTag, trimmed_body: &str) -> bool {
    if trimmed_body.is_empty() || trimmed_body.starts_with('[') || trimmed_body.starts_with('{') {
        return true;
    }
    matches!(tag, DirectiveTag::UiCards) && parse_top_level_card_shorthand(trimmed_body).is_some()
}

/// Streaming variant of `looks_like_directive_body` that also matches in-progress prefixes of
/// top-level `<ui_cards>` shorthand payloads (e.g. `"ta`, `"tasks"</ui_c`, `tas`, `tasks</ui_c`)
/// so live streaming never flickers raw directive text before `</ui_cards>` completes.
fn looks_like_streaming_directive_body(tag: DirectiveTag, trimmed_body: &str) -> bool {
    if looks_like_directive_body(tag, trimmed_body) {
        return true;
    }
    if !matches!(tag, DirectiveTag::UiCards) {
        return false;
    }

    if let Some(after_open_quote) = trimmed_body.strip_prefix('"') {
        if let Some(end_quote) = after_open_quote.find('"') {
            let inner = &after_open_quote[..end_quote];
            let rest = after_open_quote[end_quote + 1..].trim_start();
            return canonical_widget_type(inner).is_some()
                && (rest.is_empty()
                    || DirectiveTag::UiCards
                        .close()
                        .starts_with(&rest.to_ascii_lowercase()));
        }
        let inner = after_open_quote.trim_start();
        if inner.is_empty() {
            return true;
        }
        if inner.ends_with(char::is_whitespace) {
            return canonical_widget_type(inner).is_some();
        }
        let lower = inner.to_ascii_lowercase();
        return !lower.contains(char::is_whitespace) && is_widget_type_prefix(&lower);
    }

    if let Some(lt_pos) = trimmed_body.find('<') {
        let before = &trimmed_body[..lt_pos];
        let from_lt = &trimmed_body[lt_pos..];
        return canonical_widget_type(before).is_some()
            && DirectiveTag::UiCards
                .close()
                .starts_with(&from_lt.to_ascii_lowercase());
    }

    let lower = trimmed_body.to_ascii_lowercase();
    !lower.contains(char::is_whitespace) && is_widget_type_prefix(&lower)
}

fn looks_like_streaming_directive_prefix_inner(trimmed: &str, min_partial_open_len: usize) -> bool {
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    for tag in ALL_TAGS {
        let open = tag.open();
        if let Some(lower_after_open) = lower.strip_prefix(open) {
            let after_open = &trimmed[open.len()..];
            if let Some(close_rel) = lower_after_open.find(tag.close()) {
                let body = after_open[..close_rel].trim();
                if !looks_like_directive_body(tag, body) {
                    return false;
                }
                let after_close = after_open[close_rel + tag.close().len()..].trim();
                return after_close.is_empty()
                    || after_close.bytes().all(|b| b == b'`' || b == b'~')
                    || looks_like_streaming_directive_prefix_inner(after_close, 1);
            }
            let rest = after_open.trim_start();
            return looks_like_streaming_directive_body(tag, rest);
        }
        if lower.len() < open.len() && open.starts_with(&lower) {
            return lower.len() >= min_partial_open_len;
        }
    }
    false
}

/// Checks whether an unclosed text tail looks like an in-progress streaming directive
/// rather than regular code or prose.
fn looks_like_streaming_directive_prefix(trimmed: &str) -> bool {
    // Require at least `<ui_` or `<next_` at the start of an unclosed fence so normal
    // HTML/JSX fences starting with `<` aren't prematurely hidden.
    looks_like_streaming_directive_prefix_inner(trimmed, 4)
}

/// Matches closed `<ui_cards>...</ui_cards>` and `<next_actions>...</next_actions>` blocks
/// in `text`, skipping any byte offset covered by `protected_spans`.
///
/// NOTE: ASCII `<ui_cards>` / `<next_actions>` tag matching works safely on ASCII-lowercased
/// UTF-8 slices because `to_ascii_lowercase` preserves exact byte indices for all UTF-8 codepoints!
fn find_directive_blocks(text: &str, protected_spans: &[Span]) -> Vec<DirectiveMatch> {
    let mut matches = Vec::new();
    let lower = text.to_ascii_lowercase();
    let mut cursor = 0usize;

    while cursor < text.len() {
        let mut best: Option<(DirectiveTag, usize)> = None;

        for tag in ALL_TAGS {
            let open_tok = tag.open();
            let mut search_from = cursor;
            while search_from < text.len() {
                let Some(rel) = lower[search_from..].find(open_tok) else {
                    break;
                };
                let idx = search_from + rel;
                if is_inside_spans(idx, protected_spans) {
                    search_from = idx + open_tok.len();
                    continue;
                }
                if best.is_none_or(|(_, best_start)| idx < best_start) {
                    best = Some((tag, idx));
                }
                break;
            }
        }

        let Some((tag, best_start)) = best else {
            break;
        };

        let open_tok = tag.open();
        let close_tok = tag.close();
        let open_end = best_start + open_tok.len();

        let mut close_start = None;
        let mut close_search = open_end;
        while close_search < text.len() {
            let Some(rel) = lower[close_search..].find(close_tok) else {
                break;
            };
            let idx = close_search + rel;
            if !is_inside_spans(idx, protected_spans) {
                close_start = Some(idx);
                break;
            }
            close_search = idx + close_tok.len();
        }

        let Some(c_start) = close_start else {
            cursor = open_end;
            continue;
        };

        let raw_body = &text[open_end..c_start];
        let trimmed_body = raw_body.trim();

        if !looks_like_directive_body(tag, trimmed_body) {
            cursor = open_end;
            continue;
        }

        // If the candidate fails JSON parsing AND contains another opening `<tag>` inside,
        // an unclosed prose example preceded a real directive — skip the outer tag.
        if !trimmed_body.is_empty() {
            if let Some(nested_rel) = lower[open_end..c_start].find(open_tok) {
                let _ = nested_rel;
                if serde_json::from_str::<Value>(trimmed_body).is_err() {
                    cursor = open_end;
                    continue;
                }
            }
        }

        let close_end = c_start + close_tok.len();
        matches.push(DirectiveMatch {
            tag,
            start: best_start,
            end: close_end,
            body: trimmed_body.to_string(),
        });
        cursor = close_end;
    }

    matches
}

fn is_directive_only_fence_interior(interior: &str) -> bool {
    let blocks = find_directive_blocks(interior, &[]);
    if blocks.is_empty() {
        return false;
    }
    let mut pos = 0usize;
    for b in &blocks {
        if !interior[pos..b.start].trim().is_empty() {
            return false;
        }
        pos = b.end;
    }
    interior[pos..].trim().is_empty()
}

fn is_closing_fence_line(line: &str, fence_ch: u8, min_len: usize) -> bool {
    let clean = line.strip_suffix('\r').unwrap_or(line);
    let bytes = clean.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && i < 3 && bytes[i] == b' ' {
        i += 1;
    }
    let run_start = i;
    while i < bytes.len() && bytes[i] == fence_ch {
        i += 1;
    }
    let run_len = i - run_start;
    if run_len < min_len {
        return false;
    }
    bytes[i..].iter().all(|&b| b == b' ' || b == b'\t')
}

/// Scans Markdown fenced code blocks (` ``` ` / ` ~~~ `) and inline code spans (`` `...` ``)
/// in a single O(N) pass so directive parsing never corrupts code snippets or inline backticked
/// mentions like `` `<next_actions>` ``.
fn scan_markdown_code_regions(text: &str) -> CodeScanResult {
    let mut out = CodeScanResult::default();
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        let at_line_start = i == 0 || bytes[i - 1] == b'\n';

        // 1. Fenced code block at line start (up to 3 leading spaces)
        if at_line_start {
            let mut lead = i;
            while lead < len && lead - i < 3 && bytes[lead] == b' ' {
                lead += 1;
            }
            if lead < len && (bytes[lead] == b'`' || bytes[lead] == b'~') {
                let fence_ch = bytes[lead];
                let mut fence_end = lead;
                while fence_end < len && bytes[fence_end] == fence_ch {
                    fence_end += 1;
                }
                let fence_len = fence_end - lead;
                if fence_len >= 3 {
                    let nl = bytes[fence_end..]
                        .iter()
                        .position(|&b| b == b'\n')
                        .map(|p| fence_end + p);
                    let info_str = match nl {
                        Some(p) => &text[fence_end..p],
                        None => &text[fence_end..],
                    };
                    let valid_opening = fence_ch == b'~' || !info_str.contains('`');
                    if valid_opening {
                        let inner_start = nl.map_or(len, |p| p + 1);
                        let mut scan_line = inner_start;
                        let mut close_line_end = None;
                        let mut inner_end = len;

                        while scan_line < len {
                            let next_nl = bytes[scan_line..]
                                .iter()
                                .position(|&b| b == b'\n')
                                .map(|p| scan_line + p);
                            let line_end = next_nl.unwrap_or(len);
                            let line = &text[scan_line..line_end];
                            if is_closing_fence_line(line, fence_ch, fence_len) {
                                inner_end = scan_line;
                                close_line_end = Some(line_end);
                                break;
                            }
                            match next_nl {
                                Some(p) => scan_line = p + 1,
                                None => break,
                            }
                        }

                        if let Some(close_end) = close_line_end {
                            let interior = &text[inner_start..inner_end];
                            if is_directive_only_fence_interior(interior) {
                                out.directive_fences.push(DirectiveFenceSpan {
                                    start: i,
                                    end: close_end,
                                    inner_start,
                                    inner_end,
                                });
                            } else {
                                out.protected_spans.push(Span {
                                    start: i,
                                    end: close_end,
                                });
                            }
                            i = close_end;
                            continue;
                        } else {
                            // Unclosed fence at end of streaming text
                            let interior = text[inner_start..].trim();
                            if looks_like_streaming_directive_prefix(interior) {
                                out.unclosed_directive_fence_start = Some(i);
                            } else {
                                out.protected_spans.push(Span { start: i, end: len });
                            }
                            break;
                        }
                    }
                }
            }
        }

        // 2. Inline code span (`...` / ``...``)
        if bytes[i] == b'`' {
            let start = i;
            let mut end_open = i;
            while end_open < len && bytes[end_open] == b'`' {
                end_open += 1;
            }
            let tick_len = end_open - start;
            let mut j = end_open;
            let mut closed_end = None;

            while j < len {
                if bytes[j] == b'\n' {
                    let mut p = j + 1;
                    while p < len && matches!(bytes[p], b' ' | b'\t' | b'\r') {
                        p += 1;
                    }
                    if p < len && bytes[p] == b'\n' {
                        break;
                    }
                    j += 1;
                    continue;
                }
                if bytes[j] == b'`' {
                    let run_start = j;
                    while j < len && bytes[j] == b'`' {
                        j += 1;
                    }
                    if j - run_start == tick_len {
                        closed_end = Some(j);
                        break;
                    }
                    continue;
                }
                j += 1;
            }

            if let Some(end) = closed_end {
                out.protected_spans.push(Span { start, end });
                i = end;
                continue;
            }
            i = end_open;
            continue;
        }

        // Advance cleanly to next byte (ASCII checks above only trigger on single-byte ASCII chars)
        i += 1;
    }

    out
}

fn normalize_card_value(item: Value) -> Option<Value> {
    match item {
        Value::Object(_) => Some(item),
        Value::String(s) => {
            canonical_widget_type(&s).map(|card_type| serde_json::json!({ "type": card_type }))
        }
        _ => None,
    }
}

fn push_card_dedup(cards: &mut Vec<Value>, mut card: Value) {
    let Some(card_type) = card
        .get("type")
        .and_then(|v| v.as_str())
        .and_then(canonical_widget_type)
    else {
        return;
    };
    if let Some(obj) = card.as_object_mut() {
        obj.insert("type".to_string(), Value::String(card_type.to_string()));
    } else {
        return;
    }
    if SINGLETON_CARD_TYPES.contains(&card_type) {
        if let Some(pos) = cards.iter().position(|c| {
            c.get("type")
                .and_then(|v| v.as_str())
                .and_then(canonical_widget_type)
                == Some(card_type)
        }) {
            cards[pos] = card;
            return;
        }
    }
    cards.push(card);
}

fn parse_cards_payload(body: &str, out: &mut Vec<Value>) {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return;
    }
    if let Some(card_type) = parse_top_level_card_shorthand(trimmed) {
        push_card_dedup(out, serde_json::json!({ "type": card_type }));
        return;
    }
    let Ok(parsed) = serde_json::from_str::<Value>(trimmed) else {
        return;
    };
    match parsed {
        Value::Array(arr) => {
            for item in arr {
                if let Some(card) = normalize_card_value(item) {
                    push_card_dedup(out, card);
                }
            }
        }
        Value::Object(_) => {
            push_card_dedup(out, parsed);
        }
        _ => {}
    }
}

fn parse_actions_payload(body: &str, out: &mut Vec<NextActionChip>) {
    if body.is_empty() {
        return;
    }
    let Ok(parsed) = serde_json::from_str::<Value>(body) else {
        return;
    };
    let Some(arr) = parsed.as_array() else {
        return;
    };
    let mut parsed_actions = Vec::new();
    for item in arr {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let label = obj
            .get("label")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("");
        let prompt = obj
            .get("prompt")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("");
        if label.is_empty() || prompt.is_empty() {
            continue;
        }
        let send = obj.get("send").and_then(|v| v.as_bool()).unwrap_or(true);
        parsed_actions.push(NextActionChip {
            label: label.to_string(),
            prompt: prompt.to_string(),
            send,
        });
        if parsed_actions.len() >= MAX_NEXT_ACTIONS {
            break;
        }
    }
    if !parsed_actions.is_empty() {
        *out = parsed_actions;
    }
}

fn remove_spans(text: &str, spans: &[Span]) -> String {
    if spans.is_empty() {
        return text.to_string();
    }
    let mut sorted: Vec<Span> = spans.to_vec();
    sorted.sort_by_key(|s| s.start);

    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for s in sorted {
        let start = s.start.max(cursor).min(text.len());
        let end = s.end.max(start).min(text.len());
        if start > cursor {
            out.push_str(&text[cursor..start]);
        }
        cursor = end;
    }
    if cursor < text.len() {
        out.push_str(&text[cursor..]);
    }
    out
}

fn truncate_trailing_unclosed_directive(text: &str, streaming: bool) -> String {
    let scan = scan_markdown_code_regions(text);
    let mut cut_at = text.len();

    if let Some(fence_start) = scan.unclosed_directive_fence_start {
        cut_at = cut_at.min(fence_start);
    }

    let lower = text.to_ascii_lowercase();
    for tag in ALL_TAGS {
        let open_tok = tag.open();
        let mut search_end = cut_at;
        while search_end > 0 {
            let Some(idx) = lower[..search_end].rfind(open_tok) else {
                break;
            };
            if is_inside_spans(idx, &scan.protected_spans) {
                search_end = idx;
                continue;
            }
            let after_open = text[idx + open_tok.len()..cut_at].trim_start();
            let matches_body = if streaming {
                looks_like_streaming_directive_body(tag, after_open)
            } else {
                looks_like_directive_body(tag, after_open.trim_end())
            };
            if matches_body {
                cut_at = cut_at.min(idx);
            }
            break;
        }

        // During live streaming, also hide partial open-tag prefixes right at EOF
        // (e.g. `<`, `<u`, `<ui_`, `<n`, `<next_ac`), while preserving inline backticked mentions.
        if streaming {
            let mut tail_start = cut_at.saturating_sub(open_tok.len());
            while tail_start > 0 && !lower.is_char_boundary(tail_start) {
                tail_start -= 1;
            }
            if let Some(rel_lt) = lower[tail_start..cut_at].rfind('<') {
                let lt_idx = tail_start + rel_lt;
                let preceded_by_backtick = lt_idx > 0 && text.as_bytes()[lt_idx - 1] == b'`';
                if !is_inside_spans(lt_idx, &scan.protected_spans) && !preceded_by_backtick {
                    let fragment = &lower[lt_idx..cut_at];
                    if !fragment.is_empty()
                        && fragment.len() < open_tok.len()
                        && open_tok.starts_with(fragment)
                    {
                        cut_at = cut_at.min(lt_idx);
                    }
                }
            }
        }
    }

    text[..cut_at].trim_end().to_string()
}

fn extract_master_directives_inner(raw: &str, streaming: bool) -> ExtractedMasterDirectives {
    if raw.is_empty() {
        return ExtractedMasterDirectives::default();
    }

    let scan = scan_markdown_code_regions(raw);
    let mut ui_cards: Vec<Value> = Vec::new();
    let mut next_actions: Vec<NextActionChip> = Vec::new();
    let mut removal_spans: Vec<Span> = Vec::new();

    // Also treat directive-only fences (closed or trailing unclosed) as protected during
    // top-level search so they are processed cleanly once without leaving dangling opening fences.
    let mut top_protected = scan.protected_spans.clone();
    for f in &scan.directive_fences {
        top_protected.push(Span {
            start: f.start,
            end: f.end,
        });
    }
    if let Some(unclosed_start) = scan.unclosed_directive_fence_start {
        top_protected.push(Span {
            start: unclosed_start,
            end: raw.len(),
        });
    }
    top_protected.sort_by_key(|s| s.start);

    // Collect directive events in chronological source order so later blocks win naturally
    let mut events: Vec<(usize, DirectiveTag, String)> = Vec::new();

    for f in &scan.directive_fences {
        let interior = &raw[f.inner_start..f.inner_end];
        for m in find_directive_blocks(interior, &[]) {
            events.push((f.inner_start + m.start, m.tag, m.body));
        }
        removal_spans.push(Span {
            start: f.start,
            end: f.end,
        });
    }

    if let Some(unclosed_start) = scan.unclosed_directive_fence_start {
        let tail = &raw[unclosed_start..];
        for m in find_directive_blocks(tail, &[]) {
            events.push((unclosed_start + m.start, m.tag, m.body));
        }
        removal_spans.push(Span {
            start: unclosed_start,
            end: raw.len(),
        });
    }

    for m in find_directive_blocks(raw, &top_protected) {
        events.push((m.start, m.tag, m.body));
        removal_spans.push(Span {
            start: m.start,
            end: m.end,
        });
    }

    events.sort_by_key(|(pos, _, _)| *pos);
    for (_, tag, body) in events {
        match tag {
            DirectiveTag::UiCards => parse_cards_payload(&body, &mut ui_cards),
            DirectiveTag::NextActions => parse_actions_payload(&body, &mut next_actions),
        }
    }

    let stripped = remove_spans(raw, &removal_spans);
    let clean_text = truncate_trailing_unclosed_directive(&stripped, streaming);

    ExtractedMasterDirectives {
        clean_text,
        ui_cards,
        next_actions,
    }
}

/// Extracts structured `<ui_cards>` and `<next_actions>` directives ONCE at the backend
/// persistence boundary and returns clean Markdown text + structured payloads.
pub fn extract_master_directives(raw: &str) -> ExtractedMasterDirectives {
    extract_master_directives_inner(raw, false)
}

/// Strips complete or partial streaming `<ui_cards>` / `<next_actions>` blocks from live
/// Master streaming chunks before emitting `master-stream` to GUI shells.
pub fn strip_streaming_directive_tail(raw: &str) -> String {
    extract_master_directives_inner(raw, true).clean_text
}

/// Merges backend-recorded structured UI cards (e.g. `repos` from `scan_local_repos`) into
/// LLM-declared structured cards without duplicating any card type.
pub fn merge_structured_ui_cards(mut base: Vec<Value>, auto_cards: Vec<Value>) -> Vec<Value> {
    if auto_cards.is_empty() {
        return base;
    }
    let existing_types: HashSet<String> = base
        .iter()
        .filter_map(|c| c.get("type").and_then(|v| v.as_str()).map(str::trim))
        .filter(|s| !s.is_empty())
        .map(|s| canonical_widget_type(s).unwrap_or(s).to_string())
        .collect();

    for card in auto_cards {
        let Some(raw_type) = card
            .get("type")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let card_type = canonical_widget_type(raw_type).unwrap_or(raw_type);
        if !existing_types.contains(card_type) {
            base.push(card);
        }
    }
    base
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_extracts_cards_and_actions_cleanly() {
        let raw = "当前共有 2 个活跃任务。\n<ui_cards>[{\"type\":\"tasks\",\"filter\":\"active\"}]</ui_cards>\n<next_actions>[{\"label\":\"归档已完成\",\"prompt\":\"归档全部已完成任务\",\"send\":true}]</next_actions>";
        let res = extract_master_directives(raw);
        assert_eq!(res.clean_text, "当前共有 2 个活跃任务。");
        assert_eq!(res.ui_cards.len(), 1);
        assert_eq!(res.ui_cards[0]["type"], "tasks");
        assert_eq!(res.next_actions.len(), 1);
        assert_eq!(res.next_actions[0].label, "归档已完成");
        assert!(res.next_actions[0].send);
    }

    #[test]
    fn test_preserves_backticked_and_prose_tag_mentions() {
        let raw = "已在规则中补充：禁止在 `<next_actions>` 中引导新建 worktree，也禁止在 <next_actions> 中输出 UUID。\n\n结果已验证通过。\n<next_actions>[{\"label\":\"查看进展\",\"prompt\":\"查看当前任务进展\",\"send\":true}]</next_actions>";
        let res = extract_master_directives(raw);
        assert!(res.clean_text.contains("`<next_actions>`"));
        assert!(res.clean_text.contains("禁止在 <next_actions> 中输出 UUID"));
        assert!(res.clean_text.contains("结果已验证通过。"));
        assert_eq!(res.next_actions.len(), 1);
        assert_eq!(res.next_actions[0].label, "查看进展");
    }

    #[test]
    fn test_preserves_regular_code_fence_and_unwraps_directive_only_fence() {
        let raw = "示例：\n```xml\n<next_actions>[{\"label\":\"示例\",\"prompt\":\"示例\",\"send\":false}]</next_actions>\n```\n说明结束。\n```json\n<next_actions>[{\"label\":\"真实动作\",\"prompt\":\"执行真实动作\",\"send\":true}]</next_actions>\n```";
        let res = extract_master_directives(raw);
        // Note: first fence contains ONLY a directive so it's unwrapped, while code with extra lines stays protected
        assert_eq!(res.next_actions.len(), 1);
        assert_eq!(res.next_actions[0].label, "真实动作");

        let code_example = "实现代码：\n```ts\nconst tag = \"<next_actions>[]</next_actions>\";\nconsole.log(tag);\n```\n完成。";
        let res2 = extract_master_directives(code_example);
        assert!(res2.clean_text.contains("const tag = \"<next_actions>[]</next_actions>\";"));
        assert!(res2.next_actions.is_empty());
    }

    #[test]
    fn test_streaming_tail_hides_unclosed_directive_without_truncating_backticked_mention() {
        let partial_real = "分析完成。\n<next_actions>[{\"label\":\"继续\"";
        assert_eq!(strip_streaming_directive_tail(partial_real), "分析完成。");

        let partial_open = "分析完成。\n<next_ac";
        assert_eq!(strip_streaming_directive_tail(partial_open), "分析完成。");

        let backticked_only = "禁止在 `<next_actions>` 中引导新建 worktree，当前已完成验证。";
        assert_eq!(
            strip_streaming_directive_tail(backticked_only),
            backticked_only
        );
    }

    #[test]
    fn test_merge_structured_ui_cards_skips_duplicates() {
        let merged = merge_structured_ui_cards(
            vec![json!({ "type": "tasks", "filter": "active" })],
            vec![
                json!({ "type": "tasks", "filter": "all" }),
                json!({ "type": "repos", "root": "~/work", "repos": [] }),
            ],
        );
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0]["filter"], "active");
        assert_eq!(merged[1]["type"], "repos");
    }

    #[test]
    fn test_filters_unregistered_card_types() {
        let raw = "说明。\n<ui_cards>[{\"type\":\"settings\"},{\"type\":\"projects\"}]</ui_cards>";
        let res = extract_master_directives(raw);
        assert_eq!(res.clean_text, "说明。");
        assert_eq!(res.ui_cards.len(), 1);
        assert_eq!(res.ui_cards[0]["type"], "projects");
    }

    #[test]
    fn test_extracts_workflows_widget_as_singleton_card() {
        let raw = "端到端流水线已启动。\n<ui_cards>[{\"type\":\"workflows\",\"projectId\":\"p1\"},{\"type\":\"workflows\",\"projectId\":\"p2\"}]</ui_cards>";
        let res = extract_master_directives(raw);
        assert_eq!(res.clean_text, "端到端流水线已启动。");
        assert_eq!(res.ui_cards.len(), 1);
        assert_eq!(res.ui_cards[0]["type"], "workflows");
        assert_eq!(res.ui_cards[0]["projectId"], "p2");
    }

    #[test]
    fn test_multibyte_utf8_cjk_char_boundary_safety() {
        // Regression for UTF-8 char-boundary panic when `cut_at - open_tok.len()` lands inside
        // a 3-byte CJK character like '汇' during streaming tail scanning or migration backfill.
        let cjk_msg = "已派发后台任务《查看最新提交diff》，完成后会自动回调汇报。\n\n";
        let res = extract_master_directives(cjk_msg);
        assert_eq!(res.clean_text, "已派发后台任务《查看最新提交diff》，完成后会自动回调汇报。");
        assert!(res.ui_cards.is_empty());
        assert!(res.next_actions.is_empty());

        // Exercise every single character prefix in streaming mode to guarantee zero panics
        let stream_sample = "已完成回调汇报。<next_actions>[{\"label\":\"继续\",\"prompt\":\"继续\",\"send\":true}]</next_actions>";
        for (idx, _) in stream_sample.char_indices() {
            let prefix = &stream_sample[..idx];
            let _ = strip_streaming_directive_tail(prefix);
        }
        assert_eq!(
            strip_streaming_directive_tail("已完成回调汇报。<"),
            "已完成回调汇报。"
        );
        assert_eq!(
            strip_streaming_directive_tail("已完成回调汇报。<next_ac"),
            "已完成回调汇报。"
        );
        assert_eq!(
            strip_streaming_directive_tail("禁止在 `<next_"),
            "禁止在 `<next_"
        );
        assert_eq!(
            strip_streaming_directive_tail("耗时 < 100ms"),
            "耗时 < 100ms"
        );
    }

    #[test]
    fn test_extracts_string_array_shorthand_cards() {
        let single = "当前有 2 个活跃任务。\n<ui_cards>[\"tasks\"]</ui_cards>";
        let res = extract_master_directives(single);
        assert_eq!(res.clean_text, "当前有 2 个活跃任务。");
        assert_eq!(res.ui_cards, vec![json!({ "type": "tasks" })]);

        let all_registered = "概览。\n<ui_cards>[\"tasks\",\"projects\",\"repos\",\"sessions\",\"workflows\",\"backlog\"]</ui_cards>";
        let res_all = extract_master_directives(all_registered);
        assert_eq!(res_all.clean_text, "概览。");
        assert_eq!(
            res_all.ui_cards,
            vec![
                json!({ "type": "tasks" }),
                json!({ "type": "projects" }),
                json!({ "type": "repos" }),
                json!({ "type": "sessions" }),
                json!({ "type": "workflows" }),
                json!({ "type": "backlog" }),
            ]
        );

        // Trims whitespace, normalizes case & `workflow` alias, ignores unknown/non-string entries
        let noisy = "概览。\n<ui_cards>[\" tasks \", \"WORKFLOW\", \"settings\", 42, null, \"projects\"]</ui_cards>";
        let res_noisy = extract_master_directives(noisy);
        assert_eq!(res_noisy.clean_text, "概览。");
        assert_eq!(
            res_noisy.ui_cards,
            vec![
                json!({ "type": "tasks" }),
                json!({ "type": "workflows" }),
                json!({ "type": "projects" }),
            ]
        );
    }

    #[test]
    fn test_extracts_mixed_string_and_object_array_with_singleton_dedup() {
        let mixed = "状态总览。\n<ui_cards>[\"tasks\", {\"type\":\"projects\"}, {\"type\":\"tasks\",\"filter\":\"active\"}, \"backlog\", \"backlog\"]</ui_cards>";
        let res = extract_master_directives(mixed);
        assert_eq!(res.clean_text, "状态总览。");
        assert_eq!(
            res.ui_cards,
            vec![
                json!({ "type": "tasks", "filter": "active" }),
                json!({ "type": "projects" }),
                json!({ "type": "backlog" }),
            ]
        );

        // Existing object-array format continues to work unchanged
        let objects_only = "任务列表。\n<ui_cards>[{\"type\":\"tasks\",\"filter\":\"all\"},{\"type\":\"repos\",\"root\":\"~/work\"}]</ui_cards>";
        let res_obj = extract_master_directives(objects_only);
        assert_eq!(res_obj.clean_text, "任务列表。");
        assert_eq!(
            res_obj.ui_cards,
            vec![
                json!({ "type": "tasks", "filter": "all" }),
                json!({ "type": "repos", "root": "~/work" }),
            ]
        );

        // Single object payload continues to work unchanged
        let single_obj = "单个对象。\n<ui_cards>{\"type\":\"backlog\"}</ui_cards>";
        let res_single_obj = extract_master_directives(single_obj);
        assert_eq!(res_single_obj.clean_text, "单个对象。");
        assert_eq!(res_single_obj.ui_cards, vec![json!({ "type": "backlog" })]);

        // Object card `type` normalization preserves extra fields & deduplicates aliases
        let alias_obj = "流水线。\n<ui_cards>[{\"type\":\" WORKFLOW \",\"projectId\":\"p1\"}]</ui_cards>";
        let res_alias = extract_master_directives(alias_obj);
        assert_eq!(res_alias.clean_text, "流水线。");
        assert_eq!(
            res_alias.ui_cards,
            vec![json!({ "type": "workflows", "projectId": "p1" })]
        );

        // `merge_structured_ui_cards` deduplicates across case and `workflow`/`workflows` aliases
        let merged = merge_structured_ui_cards(
            vec![
                json!({ "type": "workflow", "projectId": "p1" }),
                json!({ "type": " TASKS " }),
            ],
            vec![
                json!({ "type": "workflows", "projectId": "p2" }),
                json!({ "type": "tasks", "filter": "all" }),
                json!({ "type": "backlog" }),
            ],
        );
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0]["projectId"], "p1");
        assert_eq!(merged[2]["type"], "backlog");
    }

    #[test]
    fn test_extracts_top_level_card_type_shorthand_and_preserves_prose() {
        // Top-level JSON string shorthand
        let quoted = "当前任务。\n<ui_cards>\"tasks\"</ui_cards>";
        let res_quoted = extract_master_directives(quoted);
        assert_eq!(res_quoted.clean_text, "当前任务。");
        assert_eq!(res_quoted.ui_cards, vec![json!({ "type": "tasks" })]);

        // Bare top-level registered card type shorthand
        let bare = "当前待办。\n<ui_cards>backlog</ui_cards>";
        let res_bare = extract_master_directives(bare);
        assert_eq!(res_bare.clean_text, "当前待办。");
        assert_eq!(res_bare.ui_cards, vec![json!({ "type": "backlog" })]);

        // Non-card prose / unknown bare tags are NOT stripped silently
        let prose_unknown = "示例：<ui_cards>unknown</ui_cards> 与 <ui_cards>\"settings\"</ui_cards> 不会被当作有效卡片。";
        let res_prose = extract_master_directives(prose_unknown);
        assert_eq!(res_prose.clean_text, prose_unknown);
        assert!(res_prose.ui_cards.is_empty());

        let prose_next = "示例：<next_actions>tasks</next_actions> 保持原样。";
        let res_next = extract_master_directives(prose_next);
        assert_eq!(res_next.clean_text, prose_next);
        assert!(res_next.next_actions.is_empty());

        // Streaming tail hides every prefix of string-array, quoted, and bare shorthands cleanly
        for sample in [
            "完成。\n<ui_cards>[\"tasks\"]</ui_cards>",
            "完成。\n<ui_cards>\"tasks\"</ui_cards>",
            "完成。\n<ui_cards>tasks</ui_cards>",
        ] {
            for (idx, _) in sample.char_indices() {
                let prefix = &sample[..idx];
                if prefix.len() >= "完成。".len() {
                    assert_eq!(
                        strip_streaming_directive_tail(prefix),
                        "完成。",
                        "unexpected streaming flicker for prefix: {prefix:?}"
                    );
                }
            }
        }

        // Fenced top-level shorthands (and multi-directive fences) never flicker once `<ui_` arrives
        for fenced in [
            "完成。\n```\n<ui_cards>tasks</ui_cards>\n```",
            "完成。\n```\n<ui_cards>\"tasks\"</ui_cards>\n```",
            "完成。\n```\n<ui_cards>tasks</ui_cards>\n<next_actions>[{\"label\":\"继续\",\"prompt\":\"继续\",\"send\":true}]</next_actions>\n```",
        ] {
            let hide_from = fenced.find("<ui_").unwrap() + 4;
            for (idx, _) in fenced.char_indices() {
                if idx >= hide_from {
                    let prefix = &fenced[..idx];
                    assert_eq!(
                        strip_streaming_directive_tail(prefix),
                        "完成。",
                        "unexpected fenced streaming flicker for prefix: {prefix:?}"
                    );
                }
            }
            assert_eq!(strip_streaming_directive_tail(fenced), "完成。");
        }

        // Unclosed trailing directive fence at final persistence still extracts complete cards cleanly
        let unclosed_fenced = "完成。\n```\n<ui_cards>tasks</ui_cards>";
        let res_unclosed = extract_master_directives(unclosed_fenced);
        assert_eq!(res_unclosed.clean_text, "完成。");
        assert_eq!(res_unclosed.ui_cards, vec![json!({ "type": "tasks" })]);

        // Unclosed code fence containing regular code after `<ui_cards>` stays protected
        let fenced_code = "示例：\n```ts\n<ui_cards>tasks</ui_cards>\nconsole.log(1);";
        assert_eq!(strip_streaming_directive_tail(fenced_code), fenced_code);

        // Prose after `<ui_cards>` in streaming mode is NOT truncated
        let prose_stream = "In <ui_cards> tag we render cards";
        assert_eq!(strip_streaming_directive_tail(prose_stream), prose_stream);
    }
}
