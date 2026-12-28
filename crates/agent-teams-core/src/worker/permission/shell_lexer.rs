//! Quote-aware fail-closed shell lexer & safe redirection boundary.
//!
//! Splits shell commands into command segments across `|`, `||`, `&&`, `;`, `\n`
//! while rejecting any unsafe syntax (command/process substitution, subshells,
//! backgrounding, unclosed quotes, NUL bytes, arbitrary redirections, dangling ops).

pub(super) const MAX_SHELL_SEGMENTS: usize = 24;

fn is_shell_boundary(ch: Option<char>) -> bool {
    ch.map_or(true, |c| {
        matches!(c, ' ' | '\t' | '\n' | '\r' | '|' | ';' | '&' | '#')
    })
}

/// Checks if `chars[pos..]` starts with an optional horizontal-whitespace + `/dev/null`
/// followed by a shell token boundary, returning the new index after `/dev/null`.
fn consume_dev_null_target(chars: &[char], mut pos: usize) -> Option<usize> {
    while pos < chars.len() && matches!(chars[pos], ' ' | '\t') {
        pos += 1;
    }
    const TARGET: [char; 9] = ['/', 'd', 'e', 'v', '/', 'n', 'u', 'l', 'l'];
    if pos + TARGET.len() > chars.len() {
        return None;
    }
    if chars[pos..pos + TARGET.len()] == TARGET
        && is_shell_boundary(chars.get(pos + TARGET.len()).copied())
    {
        Some(pos + TARGET.len())
    } else {
        None
    }
}

/// Quote-aware shell command tokenizer splitting on unquoted pipeline/compound operators
/// (`|`, `||`, `&&`, `;`, `\n`) while supporting safe `\\\n` line continuations,
/// multi-line quoted arguments, `#` comments, and strictly harmless `/dev/null` or
/// stdout/stderr fd redirections (`>/dev/null`, `1>/dev/null`, `2>/dev/null`, `&>/dev/null`,
/// `</dev/null`, `0</dev/null`, `2>&1`, `1>&2`, `>&2`).
///
/// Returns `None` (fail-closed) on ANY unsafe shell syntax:
/// NUL bytes, unclosed quotes, command substitution (`` ` `` / `$(`),
/// process substitution (`<(` / `>(`), subshell grouping (`(` / `)`), backgrounding (`&`),
/// dangling operators, or any other redirection (`>` / `<` / `>>` / `<<`).
pub(super) fn split_safe_shell_segments(cmd: &str) -> Option<Vec<Vec<String>>> {
    if cmd.trim().is_empty() || cmd.bytes().any(|b| b == 0) {
        return None;
    }

    let chars: Vec<char> = cmd.chars().collect();
    let len = chars.len();
    let mut i = 0usize;
    let mut segments: Vec<Vec<String>> = Vec::new();
    let mut current_tokens: Vec<String> = Vec::new();
    let mut current_tok = String::new();
    let mut tok_started = false;
    // True right after `|`, `||`, `&&` so trailing dangling operators fail closed
    let mut expecting_rhs = false;

    let flush_token = |tok: &mut String, started: &mut bool, tokens: &mut Vec<String>| {
        if *started {
            tokens.push(std::mem::take(tok));
            *started = false;
        }
    };

    while i < len {
        let ch = chars[i];
        match ch {
            ' ' | '\t' => {
                flush_token(&mut current_tok, &mut tok_started, &mut current_tokens);
                i += 1;
            }
            '\r' | '\n' => {
                flush_token(&mut current_tok, &mut tok_started, &mut current_tokens);
                if !current_tokens.is_empty() {
                    segments.push(std::mem::take(&mut current_tokens));
                    expecting_rhs = false;
                    if segments.len() > MAX_SHELL_SEGMENTS {
                        return None;
                    }
                }
                i += 1;
            }
            '#' if !tok_started => {
                // Comment outside quotes at token boundary: skip through end of line
                while i < len && chars[i] != '\n' {
                    i += 1;
                }
            }
            '\'' => {
                tok_started = true;
                expecting_rhs = false;
                i += 1;
                let mut closed = false;
                while i < len {
                    if chars[i] == '\'' {
                        closed = true;
                        i += 1;
                        break;
                    }
                    current_tok.push(chars[i]);
                    i += 1;
                }
                if !closed {
                    return None;
                }
            }
            '"' => {
                tok_started = true;
                expecting_rhs = false;
                i += 1;
                let mut closed = false;
                while i < len {
                    let c = chars[i];
                    if c == '"' {
                        closed = true;
                        i += 1;
                        break;
                    }
                    if c == '`' {
                        return None;
                    }
                    if c == '$' && i + 1 < len && chars[i + 1] == '(' {
                        return None;
                    }
                    if c == '\\' {
                        if i + 1 >= len {
                            return None;
                        }
                        let next = chars[i + 1];
                        if next == '\n' {
                            i += 2;
                            continue;
                        }
                        if next == '\r' && i + 2 < len && chars[i + 2] == '\n' {
                            i += 3;
                            continue;
                        }
                        if matches!(next, '"' | '\\' | '$' | '`') {
                            current_tok.push(next);
                        } else {
                            current_tok.push('\\');
                            current_tok.push(next);
                        }
                        i += 2;
                        continue;
                    }
                    current_tok.push(c);
                    i += 1;
                }
                if !closed {
                    return None;
                }
            }
            '\\' => {
                if i + 1 >= len {
                    return None;
                }
                if chars[i + 1] == '\n' {
                    // POSIX line continuation
                    i += 2;
                    continue;
                }
                if chars[i + 1] == '\r' && i + 2 < len && chars[i + 2] == '\n' {
                    i += 3;
                    continue;
                }
                tok_started = true;
                expecting_rhs = false;
                current_tok.push(chars[i + 1]);
                i += 2;
            }
            '`' | '(' | ')' => return None,
            '$' if i + 1 < len && chars[i + 1] == '(' => return None,
            '|' => {
                flush_token(&mut current_tok, &mut tok_started, &mut current_tokens);
                if current_tokens.is_empty() {
                    return None;
                }
                segments.push(std::mem::take(&mut current_tokens));
                if segments.len() > MAX_SHELL_SEGMENTS {
                    return None;
                }
                expecting_rhs = true;
                if i + 1 < len && chars[i + 1] == '|' {
                    i += 2;
                } else {
                    i += 1;
                }
            }
            ';' => {
                flush_token(&mut current_tok, &mut tok_started, &mut current_tokens);
                if current_tokens.is_empty() {
                    return None;
                }
                segments.push(std::mem::take(&mut current_tokens));
                if segments.len() > MAX_SHELL_SEGMENTS {
                    return None;
                }
                expecting_rhs = false;
                i += 1;
            }
            '&' => {
                if i + 1 < len && chars[i + 1] == '&' {
                    flush_token(&mut current_tok, &mut tok_started, &mut current_tokens);
                    if current_tokens.is_empty() {
                        return None;
                    }
                    segments.push(std::mem::take(&mut current_tokens));
                    if segments.len() > MAX_SHELL_SEGMENTS {
                        return None;
                    }
                    expecting_rhs = true;
                    i += 2;
                } else if i + 1 < len && chars[i + 1] == '>' {
                    // Allow ONLY `&>/dev/null` (or `&> /dev/null`)
                    flush_token(&mut current_tok, &mut tok_started, &mut current_tokens);
                    let Some(next_i) = consume_dev_null_target(&chars, i + 2) else {
                        return None;
                    };
                    i = next_i;
                } else {
                    // Single `&` (backgrounding) is forbidden
                    return None;
                }
            }
            '>' => {
                // Reject `>>` or `>(` immediately
                if i + 1 < len && matches!(chars[i + 1], '>' | '(') {
                    return None;
                }
                // Check optional leading fd digit (`1` or `2`) when it is the entire current token
                let fd: Option<char> = if tok_started && current_tok == "2" {
                    Some('2')
                } else if tok_started && current_tok == "1" {
                    Some('1')
                } else {
                    flush_token(&mut current_tok, &mut tok_started, &mut current_tokens);
                    None
                };

                // Case 1: fd merge `2>&1`, `1>&2`, or `>&2`
                if i + 2 < len
                    && chars[i + 1] == '&'
                    && matches!(chars[i + 2], '1' | '2')
                    && is_shell_boundary(chars.get(i + 3).copied())
                {
                    let target_fd = chars[i + 2];
                    let valid_merge = matches!(
                        (fd, target_fd),
                        (Some('2'), '1') | (Some('1'), '2') | (None, '2')
                    );
                    if valid_merge {
                        current_tok.clear();
                        tok_started = false;
                        i += 3;
                        continue;
                    }
                }

                // Case 2: discard output to `/dev/null` (`>/dev/null`, `1>/dev/null`, `2>/dev/null`)
                if let Some(next_i) = consume_dev_null_target(&chars, i + 1) {
                    current_tok.clear();
                    tok_started = false;
                    i = next_i;
                    continue;
                }

                return None;
            }
            '<' => {
                // Reject `<<` / `<<<` / `<(` immediately
                if i + 1 < len && matches!(chars[i + 1], '<' | '(') {
                    return None;
                }
                // Allow ONLY `</dev/null` or `0</dev/null` (harmless empty stdin)
                if tok_started && current_tok == "0" {
                    // fd 0 prefix
                } else {
                    flush_token(&mut current_tok, &mut tok_started, &mut current_tokens);
                }
                if let Some(next_i) = consume_dev_null_target(&chars, i + 1) {
                    current_tok.clear();
                    tok_started = false;
                    i = next_i;
                    continue;
                }
                return None;
            }
            _ => {
                tok_started = true;
                expecting_rhs = false;
                current_tok.push(ch);
                i += 1;
            }
        }
    }

    flush_token(&mut current_tok, &mut tok_started, &mut current_tokens);
    if expecting_rhs {
        return None;
    }
    if !current_tokens.is_empty() {
        segments.push(current_tokens);
    }

    if segments.is_empty() || segments.len() > MAX_SHELL_SEGMENTS {
        return None;
    }
    Some(segments)
}

pub(super) fn is_safe_env_assignment(tok: &str) -> bool {
    let Some((key, val)) = tok.split_once('=') else {
        return false;
    };
    match key {
        "LC_ALL" | "LANG" | "NO_COLOR" | "CLICOLOR" | "FORCE_COLOR" | "GIT_PAGER" | "PAGER"
        | "TERM" | "TZ" | "COLUMNS" | "LINES" => true,
        "GIT_OPTIONAL_LOCKS" => val == "0",
        _ => false,
    }
}

pub(super) fn resolve_safe_command_name(raw: &str) -> Option<&str> {
    if raw.is_empty() {
        return None;
    }
    if !raw.contains('/') {
        return Some(raw);
    }
    for prefix in [
        "/usr/bin/",
        "/bin/",
        "/usr/local/bin/",
        "/opt/homebrew/bin/",
    ] {
        if let Some(name) = raw.strip_prefix(prefix) {
            if !name.is_empty() && !name.contains('/') {
                return Some(name);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_shell_lexer_continuations_multiline_quotes_comments_and_harmless_redirects() {
        let segs = split_safe_shell_segments("echo first \\\n  && echo second").unwrap();
        assert_eq!(segs, vec![vec!["echo", "first"], vec!["echo", "second"]]);

        let piped = split_safe_shell_segments("git log --oneline |\n  grep perm # comment").unwrap();
        assert_eq!(
            piped,
            vec![vec!["git", "log", "--oneline"], vec!["grep", "perm"]]
        );

        let multiline_q =
            split_safe_shell_segments("sqlite3 -readonly app.db \"\n  SELECT 1;\n\"").unwrap();
        assert_eq!(multiline_q.len(), 1);
        assert_eq!(multiline_q[0][0], "sqlite3");

        for ok in [
            "rg foo src/ 2>/dev/null",
            "rg foo src/ 2> /dev/null",
            "command -v rg >/dev/null 2>&1",
            "command -v agy &>/dev/null",
            "git log </dev/null",
            "echo hi 1>&2",
            "echo hi >&2",
        ] {
            assert!(split_safe_shell_segments(ok).is_some(), "expected ok: {}", ok);
        }
    }

    #[test]
    fn test_shell_lexer_fails_closed_on_unsafe_syntax() {
        for bad in [
            "",
            "   ",
            "ls > out.txt",
            "ls >> out.txt",
            "ls >>/dev/null",
            "ls >/dev/null2",
            "ls &>/tmp/out",
            "echo hi 1>/tmp/x",
            "cat < /etc/passwd",
            "cat << EOF",
            "cat <<< hi",
            "echo $(whoami)",
            "echo `id`",
            "grep \"$(id)\" Cargo.toml",
            "(ls)",
            "ls &",
            "git status |",
            "git status &&",
            "echo 'unclosed",
            "echo \"unclosed",
        ] {
            assert!(
                split_safe_shell_segments(bad).is_none(),
                "expected lexer to fail-closed on: {}",
                bad
            );
        }
    }

    #[test]
    fn test_resolve_safe_command_name_and_env_allowlist() {
        assert_eq!(resolve_safe_command_name("git"), Some("git"));
        assert_eq!(resolve_safe_command_name("/usr/bin/git"), Some("git"));
        assert_eq!(resolve_safe_command_name("/bin/zsh"), Some("zsh"));
        assert_eq!(resolve_safe_command_name("/opt/homebrew/bin/rg"), Some("rg"));
        assert_eq!(resolve_safe_command_name("./ls"), None);
        assert_eq!(resolve_safe_command_name("/tmp/git"), None);

        assert!(is_safe_env_assignment("LC_ALL=C"));
        assert!(is_safe_env_assignment("GIT_OPTIONAL_LOCKS=0"));
        assert!(!is_safe_env_assignment("GIT_OPTIONAL_LOCKS=1"));
        assert!(!is_safe_env_assignment("LD_PRELOAD=/tmp/evil.so"));
    }
}
