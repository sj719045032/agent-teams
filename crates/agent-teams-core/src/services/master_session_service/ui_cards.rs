//! Turn-scoped UI card deduplication and merging (e.g. multi-root `repos` cards).

use std::collections::{HashMap, HashSet};

fn normalize_repo_path_key(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed == "/" {
        "/".to_string()
    } else {
        trimmed.trim_end_matches('/').to_string()
    }
}

fn merge_repos_card(existing: &mut serde_json::Value, incoming: &serde_json::Value) {
    let mut roots: Vec<String> = Vec::new();
    let mut seen_roots: HashSet<String> = HashSet::new();
    for raw_root in [
        existing.get("root").and_then(|v| v.as_str()),
        incoming.get("root").and_then(|v| v.as_str()),
    ]
    .into_iter()
    .flatten()
    {
        for part in raw_root.split(',') {
            let cleaned = part.trim();
            if !cleaned.is_empty() && seen_roots.insert(cleaned.to_string()) {
                roots.push(cleaned.to_string());
            }
        }
    }

    let mut merged_repos: Vec<serde_json::Value> = Vec::new();
    let mut index_by_path: HashMap<String, usize> = HashMap::new();

    for source_arr in [
        existing.get("repos").and_then(|v| v.as_array()),
        incoming.get("repos").and_then(|v| v.as_array()),
    ]
    .into_iter()
    .flatten()
    {
        for item in source_arr {
            if let Some(path_str) = item.get("path").and_then(|v| v.as_str()) {
                let key = normalize_repo_path_key(path_str);
                if key.is_empty() {
                    continue;
                }
                if let Some(&idx) = index_by_path.get(&key) {
                    merged_repos[idx] = item.clone();
                } else {
                    index_by_path.insert(key, merged_repos.len());
                    merged_repos.push(item.clone());
                }
            } else {
                merged_repos.push(item.clone());
            }
        }
    }

    if let Some(obj) = existing.as_object_mut() {
        if !roots.is_empty() {
            obj.insert(
                "root".to_string(),
                serde_json::Value::String(roots.join(", ")),
            );
        }
        obj.insert("repos".to_string(), serde_json::Value::Array(merged_repos));
    }
}

pub(crate) fn record_ui_card_into(cards: &mut Vec<serde_json::Value>, card: serde_json::Value) {
    let card_type = match card.get("type").and_then(|v| v.as_str()) {
        Some(t) if !t.trim().is_empty() => t.trim(),
        _ => return,
    };

    let is_singleton = matches!(card_type, "tasks" | "projects" | "settings");
    if is_singleton {
        if let Some(pos) = cards
            .iter()
            .position(|c| c.get("type").and_then(|v| v.as_str()) == Some(card_type))
        {
            cards[pos] = card;
            return;
        }
    } else if card_type == "repos" {
        if let Some(pos) = cards
            .iter()
            .position(|c| c.get("type").and_then(|v| v.as_str()) == Some("repos"))
        {
            merge_repos_card(&mut cards[pos], &card);
            return;
        }
    } else if card_type == "diff" {
        let pid = card.get("projectId").and_then(|v| v.as_str());
        let tid = card.get("taskId").and_then(|v| v.as_str());
        let scope = card.get("scope").and_then(|v| v.as_str());
        let cref = card.get("commitRef").and_then(|v| v.as_str());
        if let Some(pos) = cards.iter().position(|c| {
            c.get("type").and_then(|v| v.as_str()) == Some("diff")
                && c.get("projectId").and_then(|v| v.as_str()) == pid
                && c.get("taskId").and_then(|v| v.as_str()) == tid
                && c.get("scope").and_then(|v| v.as_str()) == scope
                && c.get("commitRef").and_then(|v| v.as_str()) == cref
        }) {
            cards[pos] = card;
            return;
        }
    } else if card_type == "git_log" {
        let pid = card.get("projectId").and_then(|v| v.as_str());
        if let Some(pos) = cards.iter().position(|c| {
            c.get("type").and_then(|v| v.as_str()) == Some("git_log")
                && c.get("projectId").and_then(|v| v.as_str()) == pid
        }) {
            cards[pos] = card;
            return;
        }
    }
    cards.push(card);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_record_ui_card_into_merges_multiple_repos_cards_without_losing_items() {
        let mut cards = Vec::new();
        record_ui_card_into(
            &mut cards,
            json!({
                "type": "repos",
                "root": "~/dir-a",
                "repos": [
                    { "name": "alpha", "path": "/Users/dev/dir-a/alpha", "branch": "main", "already_registered": false },
                    { "name": "shared", "path": "/Users/dev/shared/", "branch": "dev", "already_registered": false }
                ]
            }),
        );
        record_ui_card_into(
            &mut cards,
            json!({
                "type": "repos",
                "root": "~/dir-b",
                "repos": [
                    { "name": "shared", "path": "/Users/dev/shared", "branch": "main", "already_registered": true },
                    { "name": "beta", "path": "/Users/dev/dir-b/beta", "branch": "main", "already_registered": false }
                ]
            }),
        );
        record_ui_card_into(
            &mut cards,
            json!({
                "type": "repos",
                "root": "~/dir-a",
                "repos": [
                    { "name": "gamma", "path": "/Users/dev/dir-a/gamma", "branch": "feat", "already_registered": false }
                ]
            }),
        );

        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0]["type"], "repos");
        assert_eq!(cards[0]["root"], "~/dir-a, ~/dir-b");

        let repos = cards[0]["repos"].as_array().unwrap();
        assert_eq!(repos.len(), 4);
        assert_eq!(repos[0]["path"], "/Users/dev/dir-a/alpha");
        assert_eq!(repos[1]["path"], "/Users/dev/shared");
        assert_eq!(repos[1]["branch"], "main");
        assert_eq!(repos[1]["already_registered"], true);
        assert_eq!(repos[2]["path"], "/Users/dev/dir-b/beta");
        assert_eq!(repos[3]["path"], "/Users/dev/dir-a/gamma");
    }
}
