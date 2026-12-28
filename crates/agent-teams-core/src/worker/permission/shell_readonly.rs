//! Fail-closed read-only shell command classifier:
//! - Bounded recursive shell & execution wrapper unwrapping (`sh`/`bash`/`zsh`/`dash`, `timeout`, `time`, `nice`)
//! - Strict read-only validators for POSIX/text utilities (`find`, `sed`, `awk`, `xargs`, `uniq`, `tar`)
//! - Top-level dispatch delegating dev/ops CLIs to [`super::shell_cli`]

use super::shell_cli::classify_dev_cli_command;
use super::shell_lexer::{
    is_safe_env_assignment, resolve_safe_command_name, split_safe_shell_segments,
};

const MAX_SHELL_WRAPPER_DEPTH: usize = 3;

fn is_read_only_find_command(args: &[String]) -> bool {
    !args.iter().any(|a| {
        let lower = a.to_ascii_lowercase();
        lower == "-delete"
            || lower.starts_with("-exec")
            || lower.starts_with("-ok")
            || lower == "-fls"
            || lower.starts_with("-fprint")
    })
}

/// Validates a single inline `sed` script string is strictly read-only (zero file writes,
/// zero `e` shell command execution). Allows line-slice printing (`1,120p`, `10,+20p`,
/// `/pat/,+10p`, `/a/,/b/p`), filtering (`d`, `q`, `=`), and safe `s///` / `y///`
/// stdout transforms (forbidding `e`, `w`, `W` flags/commands).
fn is_read_only_sed_script(script: &str) -> bool {
    let chars: Vec<char> = script.chars().collect();
    let len = chars.len();
    let mut i = 0usize;
    let mut saw_cmd = false;

    let skip_ws = |pos: &mut usize| {
        while *pos < len && matches!(chars[*pos], ' ' | '\t') {
            *pos += 1;
        }
    };

    // Parses one sed address (`123`, `$`, `+20`, `~2`, `/regex/`) if present.
    let parse_addr = |pos: &mut usize| -> bool {
        skip_ws(pos);
        if *pos >= len {
            return false;
        }
        match chars[*pos] {
            '0'..='9' => {
                while *pos < len && chars[*pos].is_ascii_digit() {
                    *pos += 1;
                }
                true
            }
            '$' => {
                *pos += 1;
                true
            }
            '+' | '~' => {
                let start = *pos;
                *pos += 1;
                let digits_start = *pos;
                while *pos < len && chars[*pos].is_ascii_digit() {
                    *pos += 1;
                }
                if *pos == digits_start {
                    *pos = start;
                    false
                } else {
                    true
                }
            }
            '/' => {
                *pos += 1;
                while *pos < len {
                    if chars[*pos] == '\\' {
                        if *pos + 1 >= len {
                            return false;
                        }
                        *pos += 2;
                        continue;
                    }
                    if chars[*pos] == '/' {
                        *pos += 1;
                        while *pos < len && matches!(chars[*pos], 'I' | 'M') {
                            *pos += 1;
                        }
                        return true;
                    }
                    *pos += 1;
                }
                false
            }
            _ => false,
        }
    };

    while i < len {
        while i < len && matches!(chars[i], ' ' | '\t' | ';' | '\n' | '\r') {
            i += 1;
        }
        if i >= len {
            break;
        }

        if parse_addr(&mut i) {
            skip_ws(&mut i);
            if i < len && chars[i] == ',' {
                i += 1;
                if !parse_addr(&mut i) {
                    return false;
                }
            }
        }
        skip_ws(&mut i);
        if i < len && chars[i] == '!' {
            i += 1;
            skip_ws(&mut i);
        }
        if i >= len {
            return false;
        }

        let cmd = chars[i];
        i += 1;
        saw_cmd = true;

        match cmd {
            'p' | 'P' | 'd' | 'D' | '=' | 'n' | 'N' | 'l' | 'h' | 'H' | 'g' | 'G' | 'x' => {
                skip_ws(&mut i);
                if i < len && !matches!(chars[i], ';' | '\n' | '\r') {
                    return false;
                }
            }
            'q' | 'Q' => {
                skip_ws(&mut i);
                while i < len && chars[i].is_ascii_digit() {
                    i += 1;
                }
                skip_ws(&mut i);
                if i < len && !matches!(chars[i], ';' | '\n' | '\r') {
                    return false;
                }
            }
            's' | 'y' => {
                if i >= len || matches!(chars[i], '\n' | '\r' | '\\') {
                    return false;
                }
                let delim = chars[i];
                i += 1;
                for _ in 0..2 {
                    let mut closed = false;
                    while i < len {
                        if chars[i] == '\\' {
                            if i + 1 >= len {
                                return false;
                            }
                            i += 2;
                            continue;
                        }
                        if chars[i] == delim {
                            closed = true;
                            i += 1;
                            break;
                        }
                        i += 1;
                    }
                    if !closed {
                        return false;
                    }
                }
                if cmd == 's' {
                    while i < len && !matches!(chars[i], ';' | '\n' | '\r' | ' ' | '\t') {
                        if !matches!(chars[i], 'g' | 'i' | 'I' | 'p' | 'm' | 'M' | '0'..='9') {
                            return false;
                        }
                        i += 1;
                    }
                }
                skip_ws(&mut i);
                if i < len && !matches!(chars[i], ';' | '\n' | '\r') {
                    return false;
                }
            }
            _ => return false,
        }
    }

    saw_cmd
}

fn is_read_only_sed_command(args: &[String]) -> bool {
    if args.is_empty() {
        return false;
    }
    let mut scripts: Vec<&str> = Vec::new();
    let mut idx = 0usize;
    let mut after_double_dash = false;

    while idx < args.len() {
        let a = args[idx].as_str();
        if !after_double_dash && a == "--" {
            after_double_dash = true;
            idx += 1;
            continue;
        }
        if !after_double_dash && a.starts_with('-') && a.len() > 1 {
            match a {
                "-n" | "--quiet" | "--silent" | "-E" | "-r" | "--regexp-extended" | "-u"
                | "--unbuffered" | "-z" | "--null-data" => {
                    idx += 1;
                }
                "-e" | "--expression" => {
                    if idx + 1 >= args.len() {
                        return false;
                    }
                    scripts.push(args[idx + 1].as_str());
                    idx += 2;
                }
                s if s.starts_with("--expression=") => {
                    scripts.push(&s["--expression=".len()..]);
                    idx += 1;
                }
                s if !s.starts_with("--")
                    && s[1..]
                        .chars()
                        .all(|c| matches!(c, 'n' | 'E' | 'r' | 'u' | 'z')) =>
                {
                    idx += 1;
                }
                _ => return false,
            }
        } else {
            if scripts.is_empty() {
                scripts.push(a);
            }
            idx += 1;
        }
    }

    !scripts.is_empty() && scripts.into_iter().all(is_read_only_sed_script)
}

/// Validates an inline `awk` program is strictly read-only (zero file redirections,
/// zero pipes, zero `system`/`getline`/`@load`/`@include` execution).
fn is_read_only_awk_program(program: &str) -> bool {
    if program.trim().is_empty() {
        return false;
    }
    let chars: Vec<char> = program.chars().collect();
    let len = chars.len();
    let mut i = 0usize;
    let mut in_print_stmt = false;

    while i < len {
        let ch = chars[i];
        match ch {
            '"' => {
                i += 1;
                let mut closed = false;
                while i < len {
                    if chars[i] == '\\' {
                        i += 2;
                        continue;
                    }
                    if chars[i] == '"' {
                        closed = true;
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                if !closed {
                    return false;
                }
            }
            '#' => {
                while i < len && chars[i] != '\n' {
                    i += 1;
                }
                in_print_stmt = false;
            }
            ';' | '}' | '\n' => {
                in_print_stmt = false;
                i += 1;
            }
            '@' => return false,
            '|' => {
                if i + 1 < len && chars[i + 1] == '|' {
                    i += 2;
                } else {
                    return false;
                }
            }
            '>' => {
                if (i + 1 < len && chars[i + 1] == '>') || in_print_stmt {
                    return false;
                }
                i += 1;
            }
            c if c.is_ascii_alphabetic() || c == '_' => {
                let start = i;
                while i < len && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                    i += 1;
                }
                let word: String = chars[start..i].iter().collect();
                let lower = word.to_ascii_lowercase();
                if matches!(lower.as_str(), "system" | "getline" | "close") {
                    return false;
                }
                if matches!(lower.as_str(), "print" | "printf") {
                    in_print_stmt = true;
                }
            }
            _ => {
                i += 1;
            }
        }
    }

    true
}

fn is_read_only_awk_command(args: &[String]) -> bool {
    if args.is_empty() {
        return false;
    }
    let mut program: Option<&str> = None;
    let mut idx = 0usize;
    let mut after_double_dash = false;

    while idx < args.len() {
        let a = args[idx].as_str();
        if !after_double_dash && a == "--" {
            after_double_dash = true;
            idx += 1;
            continue;
        }
        if !after_double_dash && program.is_none() && a.starts_with('-') && a.len() > 1 {
            match a {
                "-F" | "-v" | "--field-separator" | "--assign" => {
                    if idx + 1 >= args.len() {
                        return false;
                    }
                    idx += 2;
                }
                s if (s.starts_with("-F") && s.len() > 2)
                    || (s.starts_with("-v") && s.len() > 2)
                    || s.starts_with("--field-separator=")
                    || s.starts_with("--assign=") =>
                {
                    idx += 1;
                }
                _ => return false,
            }
        } else {
            if program.is_none() {
                program = Some(a);
            }
            idx += 1;
        }
    }

    program.map(is_read_only_awk_program).unwrap_or(false)
}

fn is_read_only_xargs_command(args: &[String]) -> bool {
    let mut idx = 0usize;
    while idx < args.len() {
        let a = args[idx].as_str();
        if a == "--" {
            idx += 1;
            break;
        }
        if !a.starts_with('-') || a == "-" {
            break;
        }
        match a {
            "-0" | "--null" | "-r" | "--no-run-if-empty" | "-t" | "--verbose" | "-x"
            | "--exit" | "-l" => {
                idx += 1;
            }
            "-n" | "-L" | "-P" | "-s" | "-d" | "-I" | "-J" | "-E" | "--max-args"
            | "--max-lines" | "--max-procs" | "--max-chars" | "--delimiter" | "--replace"
            | "--eof" => {
                if idx + 1 >= args.len() {
                    return false;
                }
                idx += 2;
            }
            s if s.starts_with("-n")
                || s.starts_with("-L")
                || s.starts_with("-P")
                || s.starts_with("-s")
                || s.starts_with("-d")
                || s.starts_with("-I")
                || s.starts_with("-J")
                || s.starts_with("-E")
                || s.starts_with("--max-args=")
                || s.starts_with("--max-lines=")
                || s.starts_with("--max-procs=")
                || s.starts_with("--max-chars=")
                || s.starts_with("--delimiter=")
                || s.starts_with("--replace=")
                || s.starts_with("--eof=") =>
            {
                idx += 1;
            }
            _ => return false,
        }
    }

    let inner = &args[idx..];
    if inner.is_empty() {
        return true;
    }
    let Some(cmd) = resolve_safe_command_name(&inner[0]) else {
        return false;
    };
    let inner_args = &inner[1..];

    // Allow ONLY commands that have zero write/exec flags even if stdin supplies arbitrary arguments,
    // or `rg` when `--` explicitly terminates option parsing before xargs-appended file paths.
    match cmd {
        "cat" | "head" | "tail" | "wc" | "ls" | "stat" | "file" | "grep" | "egrep" | "fgrep"
        | "nl" | "md5" | "md5sum" | "shasum" | "sha256sum" | "sha1sum" | "sha512sum" | "cksum"
        | "dirname" | "basename" | "realpath" | "readlink" | "echo" | "printf" | "strings"
        | "du" | "bat" => true,
        "rg" => {
            inner_args.iter().any(|a| a == "--")
                && !inner_args
                    .iter()
                    .any(|a| a == "--pre" || a.starts_with("--pre="))
        }
        _ => false,
    }
}

/// Safely unwraps `sh`/`bash`/`zsh`/`dash` `-c` / `-lc` wrappers (used e.g. by Codex
/// `app-server` `/bin/zsh -lc '...'`) and recursively validates the inner script.
fn is_read_only_shell_wrapper(args: &[String], depth: usize) -> bool {
    if depth >= MAX_SHELL_WRAPPER_DEPTH || args.len() < 2 {
        return false;
    }
    let mut idx = 0usize;
    let mut saw_c = false;
    while idx < args.len() {
        let a = args[idx].as_str();
        if a == "-o" {
            if idx + 1 >= args.len() || args[idx + 1] != "pipefail" {
                return false;
            }
            idx += 2;
            continue;
        }
        if a.starts_with('-') && !a.starts_with("--") && a.len() > 1 {
            let flags = &a[1..];
            if !flags
                .chars()
                .all(|c| matches!(c, 'c' | 'l' | 'e' | 'u'))
            {
                return false;
            }
            if flags.contains('c') {
                saw_c = true;
                idx += 1;
                break;
            }
            idx += 1;
            continue;
        }
        return false;
    }
    if !saw_c || idx + 1 != args.len() {
        return false;
    }
    is_strictly_read_only_shell_command_depth(&args[idx], depth + 1)
}

fn is_read_only_uniq_command(args: &[String]) -> bool {
    let mut positional = 0usize;
    let mut idx = 0usize;
    let mut after_double_dash = false;
    while idx < args.len() {
        let a = args[idx].as_str();
        if !after_double_dash && a == "--" {
            after_double_dash = true;
            idx += 1;
            continue;
        }
        if !after_double_dash && a.starts_with('-') && a.len() > 1 {
            if matches!(
                a,
                "-f" | "-s" | "-w" | "--skip-fields" | "--skip-chars" | "--check-chars"
            ) {
                idx += 2;
            } else {
                idx += 1;
            }
        } else {
            positional += 1;
            idx += 1;
        }
    }
    positional <= 1
}

fn is_read_only_tar_command(args: &[String]) -> bool {
    let mut has_list = false;
    for a in args {
        match a.as_str() {
            "-t" | "--list" => has_list = true,
            "-x" | "--extract" | "--get" | "-c" | "--create" | "-r" | "--append" | "-u"
            | "--update" | "--delete" => return false,
            s if s.starts_with('-') && !s.starts_with("--") => {
                if s[1..]
                    .chars()
                    .any(|c| matches!(c, 'x' | 'c' | 'r' | 'u'))
                {
                    return false;
                }
                if s[1..].contains('t') {
                    has_list = true;
                }
            }
            _ => {}
        }
    }
    has_list
}

fn is_read_only_simple_command_depth(tokens: &[String], depth: usize) -> bool {
    let mut start = 0usize;
    while start < tokens.len() && is_safe_env_assignment(&tokens[start]) {
        start += 1;
    }
    let Some(cmd_raw) = tokens.get(start) else {
        return false;
    };
    let Some(cmd) = resolve_safe_command_name(cmd_raw) else {
        return false;
    };
    let args = &tokens[start + 1..];

    if let Some(allowed) = classify_dev_cli_command(cmd, args) {
        return allowed;
    }

    match cmd {
        "cd" => args.len() <= 1,
        "ls" | "pwd" | "stat" | "file" | "wc" | "du" | "df" | "cat" | "head" | "tail" | "cut"
        | "tr" | "nl" | "rev" | "fold" | "column" | "paste" | "comm" | "diff" | "cmp"
        | "realpath" | "readlink" | "dirname" | "basename" | "which" | "whereis" | "type"
        | "uname" | "arch" | "nproc" | "sw_vers" | "hostname" | "uptime" | "date" | "whoami"
        | "id" | "groups" | "ps" | "pgrep" | "lsof" | "vm_stat" | "printenv" | "echo"
        | "printf" | "true" | "false" | "md5" | "md5sum" | "shasum" | "sha1sum" | "sha256sum"
        | "sha512sum" | "cksum" | "strings" | "hexdump" | "xxd" | "od" | "jq" | "bat"
        | "eza" | "exa" | "ack" | "test" | "[" | "seq" | "expand" | "unexpand" | "join"
        | "nm" | "otool" | "ldd" | "readelf" | "zipinfo" => true,
        "env" => args.is_empty(),
        "command" => args.len() >= 2 && matches!(args[0].as_str(), "-v" | "-V"),
        "base64" => !args.iter().any(|a| {
            a == "-o"
                || (a.starts_with("-o") && a.len() > 2)
                || a == "--output"
                || a.starts_with("--output=")
        }),
        "yq" => !args
            .iter()
            .any(|a| a == "-i" || a == "--inplace" || a.starts_with("--inplace=")),
        "grep" | "egrep" | "fgrep" | "ag" => true,
        "rg" => !args
            .iter()
            .any(|a| a == "--pre" || a.starts_with("--pre=")),
        "fd" | "fdfind" => !args.iter().any(|a| {
            matches!(a.as_str(), "-x" | "-X" | "--exec" | "--exec-batch")
                || a.starts_with("--exec=")
                || a.starts_with("--exec-batch=")
        }),
        "sort" => !args.iter().any(|a| {
            a == "-o"
                || (a.starts_with("-o") && a.len() > 2)
                || a == "--output"
                || a.starts_with("--output=")
        }),
        "tree" => !args.iter().any(|a| a == "-o" || a.starts_with("-o")),
        "uniq" => is_read_only_uniq_command(args),
        "find" => is_read_only_find_command(args),
        "sed" | "gsed" => is_read_only_sed_command(args),
        "awk" | "gawk" | "mawk" | "nawk" => is_read_only_awk_command(args),
        "xargs" => is_read_only_xargs_command(args),
        "sh" | "bash" | "zsh" | "dash" => is_read_only_shell_wrapper(args, depth),
        "time" => {
            if depth >= MAX_SHELL_WRAPPER_DEPTH {
                return false;
            }
            let inner = if args.first().map(String::as_str) == Some("-p") {
                &args[1..]
            } else {
                args
            };
            is_read_only_simple_command_depth(inner, depth + 1)
        }
        "nice" => {
            if depth >= MAX_SHELL_WRAPPER_DEPTH {
                return false;
            }
            let mut idx = 0usize;
            if args.get(idx).map(String::as_str) == Some("-n") {
                idx += 2;
            } else if args
                .get(idx)
                .map(|s| s.starts_with("-n") && s.len() > 2)
                .unwrap_or(false)
            {
                idx += 1;
            }
            if idx >= args.len() {
                return false;
            }
            is_read_only_simple_command_depth(&args[idx..], depth + 1)
        }
        "timeout" | "gtimeout" => {
            if depth >= MAX_SHELL_WRAPPER_DEPTH {
                return false;
            }
            let mut idx = 0usize;
            while idx < args.len() && args[idx].starts_with('-') {
                let a = args[idx].as_str();
                if matches!(a, "-k" | "-s" | "--kill-after" | "--signal") {
                    idx += 2;
                } else if matches!(a, "--preserve-status" | "--foreground" | "-v" | "--verbose")
                    || a.starts_with("--kill-after=")
                    || a.starts_with("--signal=")
                {
                    idx += 1;
                } else {
                    return false;
                }
            }
            if idx + 1 >= args.len() {
                return false;
            }
            is_read_only_simple_command_depth(&args[idx + 1..], depth + 1)
        }
        "tar" => is_read_only_tar_command(args),
        "unzip" => args
            .first()
            .map(|a| matches!(a.as_str(), "-l" | "-Z" | "-t"))
            .unwrap_or(false),
        "plutil" => args
            .first()
            .map(|a| matches!(a.as_str(), "-p" | "-lint"))
            .unwrap_or(false),
        "defaults" => matches!(
            args.first().map(String::as_str),
            Some("read" | "domains" | "find")
        ),
        "sysctl" => !args.is_empty() && !args.iter().any(|a| a == "-w" || a.contains('=')),
        _ => false,
    }
}

fn is_strictly_read_only_shell_command_depth(cmd: &str, depth: usize) -> bool {
    let Some(segments) = split_safe_shell_segments(cmd) else {
        return false;
    };
    segments
        .iter()
        .all(|seg| is_read_only_simple_command_depth(seg, depth))
}

/// Fail-closed classifier determining whether a shell command string (single-line,
/// line-continued, multi-line script, or shell-wrapped command such as `/bin/zsh -lc '...'`)
/// is strictly read-only: zero filesystem writes, zero unsafe redirections or command
/// substitutions, and every pipeline/compound segment independently whitelisted.
pub fn is_strictly_read_only_shell_command(cmd: &str) -> bool {
    is_strictly_read_only_shell_command_depth(cmd, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_read_only_shell_classifier_allows_posix_text_and_wrappers() {
        let allowed = [
            "grep -rn \"master_messages\" crates/agent-teams-core/src/ src-tauri/src/",
            "rg -n \"PermissionPolicy\" crates/ 2>/dev/null | head -n 50",
            "ls -la docs/",
            "find crates src-tauri/src src docs -maxdepth 4 -type f | sort",
            "find src -name '*.ts' 2>/dev/null | wc -l",
            "sed -n '1,120p' crates/agent-teams-core/src/master.rs",
            "cat Cargo.toml | grep -n version | head -n 20",
            "LC_ALL=C sort Cargo.toml | uniq -c",
            "cd crates/agent-teams-core && git status --short",
            "# inspect repo\ncd src\nls -la\ngit log -n 3 --oneline",
            "ps aux | grep baton",
            // Shell wrappers (Codex `/bin/zsh -lc '...'`, bash/sh wrappers, nested single quotes)
            "/bin/zsh -lc 'git status --short && rg -n PermissionPolicy crates/ | head -n 5'",
            "/bin/bash -lc 'git log -n 5 --format='\\''%h %s'\\'''",
            "sh -c 'find src -maxdepth 2 -type f | sort'",
            "bash -o pipefail -c 'git diff --stat | head -n 20'",
            // Line continuations, multiline pipes, multiline quoted queries & inline comments
            "echo first \\\n  && echo second",
            "find src \\\n  -name '*.rs' \\\n  -type f | sort",
            "git log --oneline -n 20 |\n  grep -i permission # filter commits",
            "sqlite3 -readonly app.db \"\n  SELECT id, status\n  FROM tasks\n  LIMIT 5;\n\"",
            // Harmless `/dev/null` and stdout/stderr fd redirections
            "rg -n foo src/ 2> /dev/null | head -n 10",
            "command -v rg >/dev/null 2>&1",
            "command -v agy &>/dev/null && agy --version",
            "git log -n 5 </dev/null",
            "echo info 1>&2",
            "echo info >&2",
            // Read-only awk & expanded read-only sed
            "git status --short | awk '{print $2}'",
            "awk -F: '$1 > 10 {print $1, $2}' Cargo.toml",
            "awk 'NR>=10 && NR<=20 {print NR \": \" $0}' Cargo.toml",
            "awk '/foo/ || /bar/' Cargo.toml",
            "sed -n '10,+20p' crates/agent-teams-core/src/master.rs",
            "sed -n '/PermissionPolicy/,+25p' crates/agent-teams-core/src/worker/permission/mod.rs",
            "sed -n -e '1,10p' -e '20,30p' Cargo.toml",
            "git log --oneline -n 5 | sed 's/^/  /'",
            "sed -E 's|https://||g' Cargo.toml",
            // Safe xargs & execution wrappers & shell inspection builtins
            "git ls-files '*.rs' | xargs wc -l | sort -n",
            "find src -name '*.ts' -print0 | xargs -0 grep -n 'useAppStore'",
            "find crates -name '*.rs' | xargs rg -n 'PermissionPolicy' --",
            "timeout 10 rg -n PermissionPolicy crates/",
            "time git status --short",
            "nice ls -la",
            "[ -f Cargo.toml ] && cat Cargo.toml",
            "test -d src && ls src",
            "type git && whereis ls",
            "tar -tzf archive.tar.gz && unzip -l archive.zip",
            "uniq -w 5 Cargo.toml",
            "yq '.name' config.yaml",
            "base64 Cargo.toml | head -n 5",
        ];
        for cmd in allowed {
            assert!(
                is_strictly_read_only_shell_command(cmd),
                "expected read-only command to be auto-allowed: {}",
                cmd
            );
        }
    }

    #[test]
    fn test_read_only_shell_classifier_fails_closed_on_writes_and_bypasses() {
        let denied = [
            "",
            "   ",
            // Writes / mutations
            "rm -rf /tmp/foo",
            "touch a.txt",
            "mkdir foo",
            // Find / fd / rg / sed / sort / uniq / tree write flags
            "find . -delete",
            "find . -exec rm {} \\;",
            "find . -execdir sh -c id \\;",
            "find . -ok rm {} \\;",
            "find . -fprint /tmp/out",
            "fd -x rm",
            "fd --exec=rm",
            "rg --pre sh pattern",
            "sed -i 's/a/b/g' file.txt",
            "sed -i '' 's/a/b/g' Cargo.toml",
            "sed 'w /tmp/out' file.txt",
            "sed 's/a/b/w /tmp/out' Cargo.toml",
            "sed 's/a/id/e' Cargo.toml",
            "sed '1e id' Cargo.toml",
            "sed -f script.sed Cargo.toml",
            "sed -n '1,10p' -i file.txt",
            "sort -o out.txt in.txt",
            "sort --output=out.txt in.txt",
            "uniq in.txt out.txt",
            "tree -o out.txt",
            // Awk write/exec bypasses
            "awk 'BEGIN { system(\"id\") }'",
            "awk 'BEGIN { \"id\" | getline x; print x }'",
            "awk '{ print $1 > \"/tmp/out.txt\" }' Cargo.toml",
            "awk '{ print $1 >> \"/tmp/out.txt\" }' Cargo.toml",
            "awk '{ print $1 | \"sh\" }' Cargo.toml",
            "awk -i inplace '{ print }' Cargo.toml",
            "awk -f evil.awk Cargo.toml",
            "awk -o out.awk '{ print }' Cargo.toml",
            "awk '{ @load \"filefuncs\" }' Cargo.toml",
            // Xargs unsafe target & interactive flag bypasses
            "find . | xargs rm -f",
            "find . | xargs sh -c 'id'",
            "find . | xargs find .",
            "find . | xargs sed -n '1p'",
            "find . | xargs rg pattern",
            "find . | xargs -p cat",
            // Shell wrapper bypasses & extra args
            "/bin/zsh -lc 'git status && rm -rf /tmp/x'",
            "/bin/bash -lc 'echo $(whoami)'",
            "bash -c 'ls' extra_arg",
            "bash --rcfile /tmp/evil -c 'ls'",
            "timeout 5 rm -rf /tmp/x",
            "time touch hacked",
            // Redirections, command/process substitution, subshells, backgrounding, multiline
            "ls > out.txt",
            "ls >> out.txt",
            "ls >/dev/null2",
            "ls >>/dev/null",
            "ls &>/tmp/out",
            "echo hi 1>/tmp/x",
            "cat < /etc/passwd",
            "cat << EOF",
            "cat <<< hi",
            "echo $(whoami)",
            "echo `id`",
            "grep \"$(id)\" Cargo.toml",
            "ls | tee out.txt",
            "ls && rm -rf /tmp/x",
            "ls; touch hacked",
            "(ls)",
            "ls &",
            "ls\nrm -rf /tmp/x",
            "git status |",
            "git status &&",
            // Untrusted executable path & dangerous env overrides
            "./ls",
            "/tmp/git status",
            "LD_PRELOAD=/tmp/evil.so ls",
            "env FOO=bar sh",
            "cd /tmp && rm -rf foo",
            "yq -i '.a = 1' config.yaml",
            "base64 -o /tmp/out Cargo.toml",
            "tar -xf archive.tar",
            "tar -cf archive.tar src/",
            "unzip archive.zip",
            "sysctl -w kern.maxfiles=1024",
            "command rm -rf /tmp/x",
        ];
        for cmd in denied {
            assert!(
                !is_strictly_read_only_shell_command(cmd),
                "expected potentially mutating/unsafe command to NOT be auto-allowed: {}",
                cmd
            );
        }
    }
}
