//! Read-only subcommand allowlists for developer & ops CLIs
//! (`git`, `gh`, `kubectl`, `docker`, `helm`, `sqlite3`, `cargo`, `rustup`, `go`,
//! `pnpm`/`npm`/`yarn`/`bun`, `brew`, `pip`/`uv`, and version-check CLIs).

enum GlobalFlagScan {
    VersionOnly,
    SubcommandAt(usize),
    Invalid,
}

/// Shared fail-closed global-flag scanner for multi-subcommand CLIs (`kubectl`, `docker`, `helm`).
fn scan_global_flags(
    args: &[String],
    value_flags: &[&str],
    bool_flags: &[&str],
    eq_prefixes: &[&str],
    version_flags: &[&str],
) -> GlobalFlagScan {
    let mut idx = 0usize;
    while idx < args.len() {
        let a = args[idx].as_str();
        if value_flags.contains(&a) {
            if idx + 1 >= args.len() {
                return GlobalFlagScan::Invalid;
            }
            idx += 2;
        } else if bool_flags.contains(&a) || eq_prefixes.iter().any(|p| a.starts_with(p)) {
            idx += 1;
        } else if version_flags.contains(&a) && idx + 1 == args.len() {
            return GlobalFlagScan::VersionOnly;
        } else if a.starts_with('-') {
            return GlobalFlagScan::Invalid;
        } else {
            break;
        }
    }
    GlobalFlagScan::SubcommandAt(idx)
}

pub(super) fn is_read_only_git_command(args: &[String]) -> bool {
    let mut idx = 0usize;
    while idx < args.len() {
        let a = args[idx].as_str();
        if matches!(
            a,
            "--no-pager"
                | "-P"
                | "--literal-pathspecs"
                | "--no-optional-locks"
                | "--bare"
        ) {
            idx += 1;
        } else if matches!(a, "--version" | "-v") && idx + 1 == args.len() {
            return true;
        } else if a == "-C" || a == "--git-dir" || a == "--work-tree" {
            if idx + 1 >= args.len() {
                return false;
            }
            idx += 2;
        } else if (a.starts_with("-C") && a.len() > 2)
            || a.starts_with("--git-dir=")
            || a.starts_with("--work-tree=")
        {
            idx += 1;
        } else if a.starts_with('-') {
            // Reject `-c`, `--config-env`, etc. because git config overrides can execute commands
            return false;
        } else {
            break;
        }
    }

    let Some(sub) = args.get(idx).map(String::as_str) else {
        return false;
    };
    let rest = &args[idx + 1..];

    match sub {
        "version" | "help" => true,
        "status" | "log" | "show" | "ls-files" | "ls-tree" | "rev-parse" | "merge-base"
        | "blame" | "describe" | "shortlog" | "rev-list" | "name-rev" | "cat-file"
        | "show-ref" | "for-each-ref" | "check-ignore" | "ls-remote" | "diff"
        | "diff-tree" | "diff-files" | "diff-index" | "range-diff" | "cherry"
        | "count-objects" | "var" => {
            // Disallow `--output` / `--ext-diff` hooks on diff/show/log
            !rest
                .iter()
                .any(|a| a == "--output" || a.starts_with("--output=") || a == "--ext-diff")
        }
        "grep" => !rest
            .iter()
            .any(|a| a == "--open-files-in-pager" || a.starts_with("--open-files-in-pager=")),
        "branch" => {
            // Only allow read-only listing/inspection flags and zero branch-creation args
            let mut has_list_flag = false;
            let mut positional = 0usize;
            for a in rest {
                match a.as_str() {
                    "-a" | "--all" | "-r" | "--remotes" | "-v" | "-vv" | "--verbose"
                    | "--list" | "-l" | "--show-current" | "--merged" | "--no-merged"
                    | "--contains" | "--no-contains" | "--points-at" | "--sort"
                    | "--format" | "--abbrev" | "--no-abbrev" | "--color" | "--no-color"
                    | "--column" | "--no-column" | "-i" | "--ignore-case" => {
                        has_list_flag = true;
                    }
                    s if s.starts_with("--sort=")
                        || s.starts_with("--format=")
                        || s.starts_with("--contains=")
                        || s.starts_with("--no-contains=")
                        || s.starts_with("--merged=")
                        || s.starts_with("--no-merged=")
                        || s.starts_with("--points-at=")
                        || s.starts_with("--abbrev=")
                        || s.starts_with("--color=") =>
                    {
                        has_list_flag = true;
                    }
                    s if s.starts_with('-') => return false,
                    _ => positional += 1,
                }
            }
            positional == 0 || has_list_flag
        }
        "tag" => {
            if rest.is_empty() {
                return true;
            }
            let has_mutating_flag = rest.iter().any(|a| {
                matches!(
                    a.as_str(),
                    "-a" | "--annotate"
                        | "-s"
                        | "--sign"
                        | "-u"
                        | "--local-user"
                        | "-d"
                        | "--delete"
                        | "-f"
                        | "--force"
                        | "-m"
                        | "-F"
                        | "--file"
                        | "--edit"
                        | "-e"
                ) || a.starts_with("-m")
                    || a.starts_with("-u")
                    || a.starts_with("--local-user=")
                    || a.starts_with("--file=")
            });
            if has_mutating_flag {
                return false;
            }
            rest.iter().any(|a| {
                matches!(
                    a.as_str(),
                    "-l" | "--list"
                        | "-n"
                        | "--sort"
                        | "--merged"
                        | "--no-merged"
                        | "--contains"
                        | "--no-contains"
                        | "--points-at"
                        | "--format"
                ) || a.starts_with("-n")
                    || a.starts_with("--sort=")
                    || a.starts_with("--format=")
                    || a.starts_with("--merged=")
                    || a.starts_with("--no-merged=")
                    || a.starts_with("--contains=")
                    || a.starts_with("--no-contains=")
                    || a.starts_with("--points-at=")
            })
        }
        "reflog" => match rest.first().map(String::as_str) {
            None | Some("show") => true,
            Some(first) if first.starts_with('-') => !rest
                .iter()
                .any(|a| matches!(a.as_str(), "expire" | "delete" | "exists")),
            _ => false,
        },
        "submodule" => matches!(rest.first().map(String::as_str), Some("status")),
        "symbolic-ref" => {
            let mut positional = 0usize;
            for a in rest {
                match a.as_str() {
                    "--short" | "-q" | "--quiet" => {}
                    s if s.starts_with('-') => return false,
                    _ => positional += 1,
                }
            }
            positional == 1
        }
        "worktree" => matches!(rest.first().map(String::as_str), Some("list")),
        "stash" => matches!(rest.first().map(String::as_str), Some("list" | "show")),
        "remote" => match rest.first().map(String::as_str) {
            None | Some("-v" | "--verbose" | "show" | "get-url") => true,
            _ => false,
        },
        "config" => {
            rest.iter().any(|a| {
                matches!(
                    a.as_str(),
                    "--get" | "--get-all" | "--get-regexp" | "--get-urlmatch" | "--list" | "-l"
                )
            }) && !rest.iter().any(|a| {
                matches!(
                    a.as_str(),
                    "--unset"
                        | "--unset-all"
                        | "--replace-all"
                        | "--add"
                        | "--remove-section"
                        | "--rename-section"
                        | "--edit"
                        | "-e"
                )
            })
        }
        _ => false,
    }
}

pub(super) fn is_read_only_sqlite3_command(args: &[String]) -> bool {
    if !args.iter().any(|a| a == "-readonly") {
        return false;
    }
    // Reject interactive dot-commands that can execute shell commands or write output files
    !args.iter().any(|a| {
        let lower = a.to_ascii_lowercase();
        lower.contains(".shell")
            || lower.contains(".system")
            || lower.contains(".output")
            || lower.contains(".once")
            || lower.contains(".save")
            || lower.contains(".backup")
            || lower.contains(".import")
            || lower.contains(".read")
    })
}

pub(super) fn is_read_only_kubectl_command(args: &[String]) -> bool {
    let idx = match scan_global_flags(
        args,
        &["-n", "--namespace", "--context", "--kubeconfig", "--cluster", "--user"],
        &["-A", "--all-namespaces"],
        &["--namespace=", "--context=", "--kubeconfig=", "--cluster=", "--user="],
        &["--version"],
    ) {
        GlobalFlagScan::VersionOnly => return true,
        GlobalFlagScan::Invalid => return false,
        GlobalFlagScan::SubcommandAt(i) => i,
    };
    let Some(sub) = args.get(idx).map(String::as_str) else {
        return false;
    };
    let rest = &args[idx + 1..];
    match sub {
        "get" | "describe" | "logs" | "explain" | "api-resources" | "api-versions"
        | "version" | "cluster-info" | "top" => true,
        "auth" => matches!(rest.first().map(String::as_str), Some("can-i" | "whoami")),
        "config" => matches!(
            rest.first().map(String::as_str),
            Some("current-context" | "get-contexts" | "get-clusters" | "view")
        ),
        _ => false,
    }
}

pub(super) fn is_read_only_docker_command(args: &[String]) -> bool {
    let idx = match scan_global_flags(
        args,
        &["--context", "-H", "--host"],
        &[],
        &["--context=", "--host="],
        &["--version", "-v"],
    ) {
        GlobalFlagScan::VersionOnly => return true,
        GlobalFlagScan::Invalid => return false,
        GlobalFlagScan::SubcommandAt(i) => i,
    };
    let Some(sub) = args.get(idx).map(String::as_str) else {
        return false;
    };
    let rest = &args[idx + 1..];
    match sub {
        "ps" | "images" | "inspect" | "logs" | "version" | "info" => true,
        "stats" => rest.iter().any(|a| a == "--no-stream"),
        "network" | "volume" | "image" | "container" | "context" => matches!(
            rest.first().map(String::as_str),
            Some("ls" | "list" | "inspect" | "show")
        ),
        "compose" => matches!(
            rest.first().map(String::as_str),
            Some("ps" | "ls" | "logs" | "config" | "images" | "version")
        ),
        _ => false,
    }
}

pub(super) fn is_read_only_helm_command(args: &[String]) -> bool {
    let idx = match scan_global_flags(
        args,
        &["-n", "--namespace", "--kube-context", "--kubeconfig"],
        &["-A", "--all-namespaces"],
        &["--namespace=", "--kube-context=", "--kubeconfig="],
        &[],
    ) {
        GlobalFlagScan::VersionOnly => return true,
        GlobalFlagScan::Invalid => return false,
        GlobalFlagScan::SubcommandAt(i) => i,
    };
    let Some(sub) = args.get(idx).map(String::as_str) else {
        return false;
    };
    let rest = &args[idx + 1..];
    match sub {
        "list" | "ls" | "status" | "get" | "history" | "version" | "show" => true,
        "repo" => matches!(rest.first().map(String::as_str), Some("list" | "ls")),
        _ => false,
    }
}

pub(super) fn is_read_only_gh_command(args: &[String]) -> bool {
    let Some(group) = args.first().map(String::as_str) else {
        return false;
    };
    let sub = args.get(1).map(String::as_str);
    match (group, sub) {
        ("--version" | "-V" | "version", _) | ("status", _) => true,
        ("auth", Some("status")) => true,
        ("search", Some("code" | "issues" | "prs" | "repos" | "commits")) => true,
        ("pr" | "issue" | "run" | "release" | "repo" | "workflow", Some(action)) => {
            matches!(action, "view" | "list" | "ls" | "status" | "diff" | "checks")
        }
        ("api", _) => {
            // Allow `gh api` ONLY as strict GET/HEAD without mutating method or body fields
            let rest = &args[1..];
            let mut idx = 0usize;
            while idx < rest.len() {
                let a = rest[idx].as_str();
                if a == "-X" || a == "--method" {
                    let Some(m) = rest.get(idx + 1).map(String::as_str) else {
                        return false;
                    };
                    if !matches!(m.to_ascii_uppercase().as_str(), "GET" | "HEAD") {
                        return false;
                    }
                    idx += 2;
                    continue;
                }
                if let Some(m) = a.strip_prefix("--method=") {
                    if !matches!(m.to_ascii_uppercase().as_str(), "GET" | "HEAD") {
                        return false;
                    }
                    idx += 1;
                    continue;
                }
                if matches!(a, "-f" | "-F" | "--field" | "--raw-field" | "--input")
                    || a.starts_with("-f")
                    || a.starts_with("-F")
                    || a.starts_with("--field=")
                    || a.starts_with("--raw-field=")
                    || a.starts_with("--input=")
                {
                    return false;
                }
                idx += 1;
            }
            !rest.is_empty()
        }
        _ => false,
    }
}

/// Evaluates read-only subcommands for developer & ops CLIs.
/// Returns `Some(allowed)` when `cmd` is owned by this module, or `None` if unknown here.
pub(super) fn classify_dev_cli_command(cmd: &str, args: &[String]) -> Option<bool> {
    let first = args.first().map(String::as_str);
    let second = args.get(1).map(String::as_str);

    let allowed = match cmd {
        "git" => is_read_only_git_command(args),
        "sqlite3" => is_read_only_sqlite3_command(args),
        "kubectl" => is_read_only_kubectl_command(args),
        "docker" => is_read_only_docker_command(args),
        "helm" => is_read_only_helm_command(args),
        "gh" => is_read_only_gh_command(args),
        "cargo" => matches!(
            first,
            Some(
                "--version"
                    | "-V"
                    | "version"
                    | "--list"
                    | "metadata"
                    | "tree"
                    | "pkgid"
                    | "locate-project"
                    | "read-manifest"
                    | "verify-project"
            )
        ),
        "rustup" => matches!(
            (first, second),
            (Some("--version" | "-V" | "show" | "which"), _)
                | (Some("toolchain" | "target" | "component"), Some("list"))
        ),
        "go" => matches!(
            (first, second),
            (Some("version" | "env" | "list" | "doc"), _) | (Some("mod"), Some("graph" | "why"))
        ),
        "pnpm" | "npm" | "yarn" | "bun" => matches!(
            (first, second),
            (
                Some(
                    "--version"
                        | "-v"
                        | "-V"
                        | "version"
                        | "list"
                        | "ls"
                        | "why"
                        | "outdated"
                        | "info"
                        | "view"
                        | "show"
                        | "root"
                        | "prefix"
                ),
                _
            ) | (Some("config"), Some("get" | "list" | "ls"))
        ),
        "brew" => matches!(
            first,
            Some(
                "--version"
                    | "-v"
                    | "list"
                    | "ls"
                    | "info"
                    | "deps"
                    | "uses"
                    | "leaves"
                    | "outdated"
                    | "search"
                    | "--prefix"
                    | "--cellar"
                    | "config"
                    | "doctor"
            )
        ),
        "pip" | "pip3" => matches!(
            first,
            Some("--version" | "-V" | "list" | "show" | "freeze" | "check")
        ),
        "uv" => matches!(
            (first, second),
            (Some("--version" | "-V" | "version" | "tree"), _)
                | (Some("pip"), Some("list" | "show" | "freeze" | "check"))
        ),
        "python" | "python3" => {
            // Note: `-v` starts interactive verbose REPL in Python — only allow `--version`/`-V`!
            args.len() == 1 && matches!(first, Some("--version" | "-V"))
        }
        "rustc" | "node" | "ruby" | "java" | "javac" | "tsc" | "eslint" | "prettier" | "vite"
        | "agy" | "claude" | "codex" | "deno" | "swift" | "gcc" | "clang" | "cmake"
        | "make" | "curl" | "wget" => {
            args.len() == 1
                && matches!(
                    first,
                    Some("--version" | "-V" | "-v" | "version" | "--help" | "-h")
                )
        }
        _ => return None,
    };
    Some(allowed)
}

#[cfg(test)]
mod tests {
    use crate::worker::permission::is_strictly_read_only_shell_command;

    #[test]
    fn test_dev_and_ops_cli_read_only_allowlist() {
        let allowed = [
            "git status",
            "git status --short",
            "git show --stat c2afc22",
            "git log -n 5 --oneline",
            "git log main..agent/permission-rs-d95338f1 --oneline && echo \"---\" && git log -n 3",
            "git diff main...HEAD",
            "git -C /tmp/repo --no-pager diff --stat",
            "git -P log -n 3 --oneline",
            "git -Ccrates/agent-teams-core status --short",
            "git --version",
            "git grep -n -E \"MentionChip|TeamSummaryRow\"",
            "git grep -o 'PermissionPolicy' crates/",
            "git branch --show-current",
            "git branch -a",
            "git branch --points-at HEAD",
            "git tag --sort=-creatordate",
            "git tag -n",
            "git reflog -n 5",
            "git submodule status",
            "git symbolic-ref --short HEAD",
            "git worktree list",
            "git stash list",
            "git remote -v",
            "git config --get user.name",
            "git config --get-regexp '^remote\\.'",
            "git diff-tree --no-commit-id --name-only -r HEAD",
            "sqlite3 -readonly ~/.agent-teams/data.db \"SELECT COUNT(*) FROM tasks;\"",
            "kubectl -n kube-system get pods -o wide",
            "kubectl logs --tail 50 deploy/coredns",
            "kubectl auth can-i get pods",
            "docker ps -a && docker logs --tail 20 my-app",
            "docker --context prod ps -a",
            "helm -n prod list",
            "gh pr view 42 && gh pr diff 42",
            "gh search code PermissionPolicy",
            "gh api repos/owner/repo/pulls/1",
            "gh api -X GET repos/owner/repo",
            "cargo metadata --no-deps && cargo tree -p agent-teams-core",
            "cargo --version",
            "rustup show && rustup toolchain list",
            "go list ./... && go env GOPATH",
            "pnpm list --depth 0",
            "brew list && brew --prefix",
            "pip3 list && uv tree",
            "node -v",
            "python3 --version && python3 -V",
            "which agy claude codex 2>&1; agy --version 2>&1; claude --version 2>&1; codex --version 2>&1",
        ];
        for cmd in allowed {
            assert!(
                is_strictly_read_only_shell_command(cmd),
                "expected read-only CLI command to be auto-allowed: {}",
                cmd
            );
        }
    }

    #[test]
    fn test_dev_and_ops_cli_mutations_and_bypasses_fail_closed() {
        let denied = [
            "cargo test",
            "pnpm build",
            "curl https://example.com",
            "python3 -c 'import os'",
            "python3 -v",
            "git commit -m 'msg'",
            "git checkout -b evil",
            "git push origin main",
            "git reset --hard",
            "git branch new-branch",
            "git branch -D old-branch",
            "git -c core.pager='sh -c id' log",
            "git diff --output=/tmp/out.patch",
            "git diff --ext-diff",
            "git config user.name evil",
            "git worktree remove foo",
            "git stash drop",
            "git tag v1.0.0",
            "git tag -d v1.0.0",
            "git tag -a v1.0.0 -m msg",
            "git reflog expire --all",
            "git symbolic-ref HEAD refs/heads/evil",
            "git grep --open-files-in-pager=sh foo",
            "sqlite3 data.db \"DELETE FROM tasks\"",
            "sqlite3 -readonly data.db \".shell id\"",
            "sqlite3 -readonly data.db \".output /tmp/x\"",
            "kubectl apply -f deploy.yaml",
            "kubectl delete pod foo",
            "kubectl exec -it foo -- sh",
            "docker run --rm alpine sh",
            "docker exec -it app sh",
            "helm upgrade --install rel chart",
            "gh pr merge 42",
            "gh api -X POST repos/owner/repo/issues",
            "gh api repos/owner/repo/issues -f title=hi",
        ];
        for cmd in denied {
            assert!(
                !is_strictly_read_only_shell_command(cmd),
                "expected mutating/unsafe CLI command to be denied: {}",
                cmd
            );
        }
    }
}
