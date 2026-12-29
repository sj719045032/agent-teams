//! Cross-platform user shell environment resolution and deterministic command execution.
//!
//! # Why this module exists
//! Desktop GUI apps (macOS `.app` launched via Finder/Dock/Spotlight, Linux desktop launchers,
//! launchd/systemd daemons) inherit a minimal `PATH` such as `/usr/bin:/bin:/usr/sbin:/sbin`
//! and none of the toolchain environment variables configured in the user's shell startup files
//! (`~/.zprofile`, `~/.zshrc`, `~/.bash_profile`, `~/.bashrc`, `config.fish`).
//!
//! Conversely, invoking every build/verification command via `$SHELL -ilc` or `sh -lc` causes
//! severe reliability issues:
//! - On macOS, `/etc/profile` and `/etc/zprofile` run `/usr/libexec/path_helper -s`, which
//!   reorders `PATH` and puts `/usr/bin` ahead of injected toolchain directories.
//! - Broken lines or warnings in `~/.profile` / `~/.zshrc` pollute deterministic verification
//!   output or break exit codes.
//! - Non-POSIX user shells (`fish`, `nu`, `csh`) reject POSIX `verify_command` syntax such as
//!   `RUSTFLAGS="-D warnings" cargo test` or `cmd >&2 && exit 2`.
//! - Interactive shell hooks (oh-my-zsh auto-update, prompts, `stty`) can hang background jobs.
//!
//! # Architecture (VS Code / Zed / JetBrains pattern)
//! 1. **One-time process-cached login shell probe (`OnceLock`)**:
//!    - Resolves the user's real login shell (`$SHELL`, POSIX `getpwuid_r`, or platform default).
//!    - Probes its environment with `stdin(Stdio::null())`, process-group isolation, strict
//!      wall-clock timeout, and per-probe UUID sentinel markers around `env -0` (falling back
//!      to newline-delimited `env`).
//!    - For shells where version managers (`nvm`, `pnpm`, `fnm`) are commonly initialized in
//!      interactive rc files (`zsh`, `bash`, `fish`), attempts `-ilc` first and automatically
//!      falls back to `-lc` on failure/timeout.
//! 2. **4-tier deterministic `PATH` merge**:
//!    - Tier 1: Non-system directories already present in current process `PATH` (preserves
//!      active virtualenvs, `direnv`, `nix-shell`, or CLI/test overrides).
//!    - Tier 2: Directories captured from the user's login shell `PATH` (exact user order).
//!    - Tier 3: Curated cross-platform toolchain fallback directories (`~/.local/bin`,
//!      `~/.cargo/bin`, `~/Library/pnpm`, `~/.volta/bin`, `~/.bun/bin`, `~/.mise/shims`,
//!      `~/.asdf/shims`, highest-semver `~/.nvm/versions/node/*/bin`, `/opt/homebrew/bin`, etc.).
//!    - Tier 4: Remaining OS default system directories (`/usr/local/bin`, `/usr/bin`, `/bin`,
//!      `/usr/sbin`, `/sbin`).
//! 3. **Deterministic execution**:
//!    - Executes verification/runbook/init commands via POSIX `/bin/sh -c` on Unix (or
//!      `COMSPEC`/`cmd.exe /C` on Windows) with the resolved `PATH` and safe toolchain env vars
//!      injected—zero profile noise, zero `path_helper` scrambling, zero interactive hangs.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command as StdCommand, Stdio};
use std::sync::{Once, OnceLock};
use std::time::{Duration, Instant};

#[cfg(unix)]
use std::io::Read;

/// Timeout for probing interactive login shell (`-ilc`) once per process.
/// Real macOS `.zshrc` setups with oh-my-zsh + nvm often take ~1.0-1.8s idle and up to ~3s under load.
const PROBE_INTERACTIVE_TIMEOUT: Duration = Duration::from_millis(4000);
/// Timeout for fallback non-interactive login shell (`-lc`) probe.
const PROBE_LOGIN_TIMEOUT: Duration = Duration::from_millis(2000);
/// Maximum bytes buffered per stream when capturing probe stdout/stderr.
#[cfg(unix)]
const PROBE_MAX_STREAM_BYTES: usize = 1024 * 1024;

/// Snapshot of the resolved non-interactive command execution environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedShellEnv {
    /// Merged, deduplicated `PATH` value using the host platform's path separator.
    pub path: String,
    /// Safe toolchain/locale/proxy environment variables discovered from the user's login shell
    /// that were NOT already set in the current process environment.
    pub extra_env: BTreeMap<String, String>,
    /// Path of the login shell that was probed (metadata only; never contains secrets).
    pub source_shell: Option<String>,
    /// Whether the login shell probe succeeded in extracting environment markers.
    pub probe_succeeded: bool,
}

static CACHED_SHELL_ENV: OnceLock<ResolvedShellEnv> = OnceLock::new();
static WARM_UP_ONCE: Once = Once::new();

/// Returns the process-cached resolved shell environment (probing once lazily on first call).
pub fn resolved_shell_env() -> &'static ResolvedShellEnv {
    CACHED_SHELL_ENV.get_or_init(resolve_shell_env_uncached)
}

/// Async-friendly accessor that never blocks a Tokio runtime worker thread while the one-time
/// login-shell probe runs.
pub async fn resolved_shell_env_async() -> &'static ResolvedShellEnv {
    if let Some(cached) = CACHED_SHELL_ENV.get() {
        return cached;
    }
    tokio::task::spawn_blocking(resolved_shell_env)
        .await
        .unwrap_or_else(|_| resolved_shell_env())
}

/// Eagerly warms up the process-cached login-shell environment on a detached OS thread (at most
/// once per process). Call during GUI/daemon startup so subsequent commands incur 0ms probe delay.
pub fn warm_up_in_background() {
    WARM_UP_ONCE.call_once(|| {
        if CACHED_SHELL_ENV.get().is_some() {
            return;
        }
        let _ = std::thread::Builder::new()
            .name("shell-env-warmup".to_string())
            .spawn(|| {
                let _ = resolved_shell_env();
            });
    });
}

/// Returns the enriched, deduplicated `PATH` string for child processes.
pub fn enriched_path_env() -> String {
    resolved_shell_env().path.clone()
}

/// Non-blocking `PATH` helper for latency-sensitive hot paths (such as `git diff --numstat`):
/// returns the full login-shell-enriched `PATH` when already cached, or immediately merges the
/// current process `PATH` with curated toolchain fallback directories (<1ms, never spawns a shell).
pub fn enriched_path_env_nonblocking() -> String {
    if let Some(cached) = CACHED_SHELL_ENV.get() {
        return cached.path.clone();
    }
    let process_env: HashMap<String, String> = std::env::vars().collect();
    let home_dir = dirs::home_dir();
    let process_path = find_env_case_aware(&process_env, "PATH").unwrap_or("");
    let fallbacks = curated_toolchain_fallback_dirs(home_dir.as_deref(), &process_env);
    merge_path_entries(process_path, None, &fallbacks)
}

/// Resolves the current host's shell environment without touching the global cache.
fn resolve_shell_env_uncached() -> ResolvedShellEnv {
    let process_env: HashMap<String, String> = std::env::vars().collect();
    let home_dir = dirs::home_dir();

    #[cfg(unix)]
    let (source_shell, probed_map) = {
        let shell = detect_user_login_shell(&process_env);
        let probed = shell.as_deref().and_then(|sh| {
            probe_login_shell_env_with_timeouts(
                sh,
                PROBE_INTERACTIVE_TIMEOUT,
                PROBE_LOGIN_TIMEOUT,
            )
        });
        (shell, probed)
    };

    #[cfg(not(unix))]
    let (source_shell, probed_map): (Option<String>, Option<HashMap<String, String>>) =
        (None, None);

    let resolved = build_resolved_shell_env(
        &process_env,
        home_dir.as_deref(),
        source_shell,
        probed_map,
    );

    crate::logging::info(
        "shell_env",
        &format!(
            "Resolved shell env: shell={:?} probe_ok={} path_entries={} extra_vars={}",
            resolved.source_shell,
            resolved.probe_succeeded,
            std::env::split_paths(&resolved.path).count(),
            resolved.extra_env.len()
        ),
    );

    resolved
}

/// Pure, deterministic builder that merges process env, optional probed login-shell env,
/// and curated toolchain fallback paths into a `ResolvedShellEnv`.
pub fn build_resolved_shell_env(
    process_env: &HashMap<String, String>,
    home_dir: Option<&Path>,
    source_shell: Option<String>,
    probed_env: Option<HashMap<String, String>>,
) -> ResolvedShellEnv {
    let process_path = find_env_case_aware(process_env, "PATH").unwrap_or("");
    let probed_path = probed_env
        .as_ref()
        .and_then(|m| find_env_case_aware(m, "PATH"))
        .map(str::to_string);
    let probe_succeeded = probed_env.is_some();

    let fallback_dirs = curated_toolchain_fallback_dirs(home_dir, process_env);
    let merged_path = merge_path_entries(process_path, probed_path.as_deref(), &fallback_dirs);

    let extra_env = match probed_env.as_ref() {
        Some(probed) => filter_safe_probed_env(probed, process_env),
        None => BTreeMap::new(),
    };

    ResolvedShellEnv {
        path: merged_path,
        extra_env,
        source_shell,
        probe_succeeded,
    }
}

/// Returns the deterministic shell executable and execution flag for running command strings:
/// - Unix: `("/bin/sh", "-c")` (or `"sh"` if `/bin/sh` is unavailable)
/// - Windows: `(COMSPEC | "cmd.exe", "/C")`
pub fn deterministic_shell_invocation() -> (String, &'static str) {
    #[cfg(unix)]
    {
        if Path::new("/bin/sh").is_file() {
            ("/bin/sh".to_string(), "-c")
        } else {
            ("sh".to_string(), "-c")
        }
    }
    #[cfg(windows)]
    {
        let comspec = std::env::var("COMSPEC")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "cmd.exe".to_string());
        (comspec, "/C")
    }
}

/// Applies `ResolvedShellEnv` and non-interactive git defaults onto a `tokio::process::Command`.
pub fn apply_resolved_env_tokio(cmd: &mut tokio::process::Command, env: &ResolvedShellEnv) {
    for (k, v) in &env.extra_env {
        cmd.env(k, v);
    }
    cmd.env("PATH", &env.path);
    cmd.env("GIT_TERMINAL_PROMPT", "0");
}

/// Applies `ResolvedShellEnv` and non-interactive git defaults onto a `std::process::Command`.
pub fn apply_resolved_env_std(cmd: &mut StdCommand, env: &ResolvedShellEnv) {
    for (k, v) in &env.extra_env {
        cmd.env(k, v);
    }
    cmd.env("PATH", &env.path);
    cmd.env("GIT_TERMINAL_PROMPT", "0");
}

/// Builds a `tokio::process::Command` to execute `command` in `workdir` using the
/// process-cached resolved shell environment and deterministic non-login shell semantics.
pub fn build_tokio_shell_command(command: &str, workdir: &Path) -> tokio::process::Command {
    build_tokio_shell_command_with_env(command, workdir, resolved_shell_env())
}

/// Testable variant of `build_tokio_shell_command` accepting an explicit `ResolvedShellEnv`.
pub fn build_tokio_shell_command_with_env(
    command: &str,
    workdir: &Path,
    env: &ResolvedShellEnv,
) -> tokio::process::Command {
    let (shell_prog, flag) = deterministic_shell_invocation();
    let mut cmd = tokio::process::Command::new(shell_prog);
    cmd.arg(flag)
        .arg(command)
        .current_dir(workdir)
        .stdin(Stdio::null());
    apply_resolved_env_tokio(&mut cmd, env);
    cmd
}

/// Builds a `std::process::Command` to execute `command` in `workdir` using the
/// process-cached resolved shell environment and deterministic non-login shell semantics.
pub fn build_std_shell_command(command: &str, workdir: &Path) -> StdCommand {
    build_std_shell_command_with_env(command, workdir, resolved_shell_env())
}

/// Testable variant of `build_std_shell_command` accepting an explicit `ResolvedShellEnv`.
pub fn build_std_shell_command_with_env(
    command: &str,
    workdir: &Path,
    env: &ResolvedShellEnv,
) -> StdCommand {
    let (shell_prog, flag) = deterministic_shell_invocation();
    let mut cmd = StdCommand::new(shell_prog);
    cmd.arg(flag)
        .arg(command)
        .current_dir(workdir)
        .stdin(Stdio::null());
    apply_resolved_env_std(&mut cmd, env);
    cmd
}

/// Splits a `PATH` string using the host platform separator and returns clean, non-empty entries.
fn split_path_str(raw: &str) -> Vec<PathBuf> {
    if raw.trim().is_empty() {
        return Vec::new();
    }
    std::env::split_paths(raw)
        .filter(|p| !p.as_os_str().is_empty())
        .collect()
}

/// Returns `true` if `path` is a standard bare OS system directory that should not shadow
/// user-managed toolchains (such as Homebrew, nvm, pnpm, or cargo) when the app was launched
/// with a minimal GUI `PATH`.
fn is_os_default_system_path(path: &Path) -> bool {
    let s = path.to_string_lossy();
    let trimmed = s.trim_end_matches(['/', '\\']);
    #[cfg(unix)]
    {
        matches!(
            trimmed,
            "/usr/bin"
                | "/bin"
                | "/usr/sbin"
                | "/sbin"
                | "/usr/local/bin"
                | "/usr/local/sbin"
                | "/System/Cryptexes/App/usr/bin"
                | "/Library/Apple/usr/bin"
        )
    }
    #[cfg(windows)]
    {
        let lower = trimmed.to_ascii_lowercase();
        lower.ends_with("\\windows\\system32")
            || lower.ends_with("\\windows")
            || lower.ends_with("\\windows\\system32\\wbem")
    }
}

fn normalize_dedup_key(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let trimmed = if raw.len() > 1 {
        raw.trim_end_matches(['/', '\\'])
    } else {
        raw.as_ref()
    };
    #[cfg(windows)]
    {
        trimmed.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        trimmed.to_string()
    }
}

/// Merges `PATH` entries using the 4-tier precedence order:
/// 1. Non-system entries from `process_path` (active virtualenv / direnv / test overrides)
/// 2. All entries from `probed_login_path` (exact user shell order)
/// 3. Curated toolchain `fallback_dirs`
/// 4. Remaining system entries from `process_path` and OS baseline directories
pub fn merge_path_entries(
    process_path: &str,
    probed_login_path: Option<&str>,
    fallback_dirs: &[PathBuf],
) -> String {
    let mut merged: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let mut push_unique = |dir: PathBuf| {
        if dir.as_os_str().is_empty() {
            return;
        }
        let key = normalize_dedup_key(&dir);
        if seen.insert(key) {
            merged.push(dir);
        }
    };

    let process_entries = split_path_str(process_path);

    // Tier 1: Non-system entries from the current process PATH
    for entry in &process_entries {
        if !is_os_default_system_path(entry) {
            push_unique(entry.clone());
        }
    }

    // Tier 2: Probed user login-shell PATH entries in their native order
    if let Some(login_path) = probed_login_path {
        for entry in split_path_str(login_path) {
            push_unique(entry);
        }
    }

    // Tier 3: Curated user toolchain fallback directories
    for entry in fallback_dirs {
        push_unique(entry.clone());
    }

    // Tier 4: Remaining OS system entries from process PATH + OS baseline defaults
    for entry in process_entries {
        push_unique(entry);
    }

    #[cfg(unix)]
    for sys_dir in ["/usr/local/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin"] {
        push_unique(PathBuf::from(sys_dir));
    }

    std::env::join_paths(&merged)
        .map(|os| os.to_string_lossy().into_owned())
        .unwrap_or_else(|_| {
            #[cfg(windows)]
            let sep = ";";
            #[cfg(not(windows))]
            let sep = ":";
            merged
                .iter()
                .map(|p| p.to_string_lossy())
                .collect::<Vec<_>>()
                .join(sep)
        })
}

/// Discovers curated cross-platform toolchain fallback directories under `home_dir` and standard
/// OS package manager locations. Always includes core standard directories and dynamically adds
/// detected version-manager directories (nvm, fnm, pnpm, volta, bun, mise, asdf, pyenv, rbenv, go).
pub fn curated_toolchain_fallback_dirs(
    home_dir: Option<&Path>,
    process_env: &HashMap<String, String>,
) -> Vec<PathBuf> {
    let mut dirs_out: Vec<PathBuf> = Vec::new();

    #[cfg(unix)]
    {
        if let Some(home) = home_dir {
            // Core user bin dirs (always included for parity with existing behavior)
            dirs_out.push(home.join(".local/bin"));
            dirs_out.push(home.join(".cargo/bin"));

            // Optional user toolchain/version-manager dirs: include when present on disk
            let optional_home_dirs = [
                "Library/pnpm",          // macOS pnpm default
                ".local/share/pnpm",     // Linux XDG pnpm default
                ".pnpm-global/bin",
                ".volta/bin",
                ".bun/bin",
                ".deno/bin",
                ".fnm/current/bin",
                ".local/share/fnm/aliases/default/bin",
                ".mise/shims",
                ".local/share/mise/shims",
                ".asdf/shims",
                ".nodenv/shims",
                ".rbenv/shims",
                ".pyenv/shims",
                "go/bin",
                ".nix-profile/bin",
                "bin",
            ];
            for rel in optional_home_dirs {
                let candidate = home.join(rel);
                if candidate.is_dir() {
                    dirs_out.push(candidate);
                }
            }

            // Highest semver Node binary under ~/.nvm/versions/node/*/bin if nvm is installed
            if let Some(nvm_bin) = find_highest_semver_bin(&home.join(".nvm/versions/node"), "bin")
            {
                dirs_out.push(nvm_bin);
            }
            // Highest semver Node binary under ~/.fnm/node-versions/*/installation/bin
            if let Some(fnm_bin) = find_highest_semver_bin(
                &home.join(".fnm/node-versions"),
                "installation/bin",
            ) {
                dirs_out.push(fnm_bin);
            }
        }

        // Standard Unix package-manager prefixes
        dirs_out.push(PathBuf::from("/opt/homebrew/bin"));
        if Path::new("/opt/homebrew/sbin").is_dir() {
            dirs_out.push(PathBuf::from("/opt/homebrew/sbin"));
        }
        dirs_out.push(PathBuf::from("/usr/local/bin"));
        if Path::new("/usr/local/sbin").is_dir() {
            dirs_out.push(PathBuf::from("/usr/local/sbin"));
        }
        for optional_sys in [
            "/usr/local/go/bin",
            "/nix/var/nix/profiles/default/bin",
            "/opt/local/bin",
            "/home/linuxbrew/.linuxbrew/bin",
        ] {
            let p = PathBuf::from(optional_sys);
            if p.is_dir() {
                dirs_out.push(p);
            }
        }
        let _ = process_env;
    }

    #[cfg(windows)]
    {
        if let Some(home) = home_dir {
            dirs_out.push(home.join(".cargo").join("bin"));
            dirs_out.push(home.join(".local").join("bin"));
            for rel in [
                ".volta\\bin",
                ".bun\\bin",
                ".deno\\bin",
                "go\\bin",
                "scoop\\shims",
            ] {
                let candidate = home.join(rel);
                if candidate.is_dir() {
                    dirs_out.push(candidate);
                }
            }
        }
        if let Some(local_app_data) = find_env_case_aware(process_env, "LOCALAPPDATA") {
            let pnpm = PathBuf::from(local_app_data).join("pnpm");
            if pnpm.is_dir() {
                dirs_out.push(pnpm);
            }
        }
        if let Some(app_data) = find_env_case_aware(process_env, "APPDATA") {
            let npm = PathBuf::from(app_data).join("npm");
            if npm.is_dir() {
                dirs_out.push(npm);
            }
        }
    }

    dirs_out
}

/// Scans `versions_root` for semver-like subdirectories (e.g., `v22.14.0`, `20.11.1`) and returns
/// `<highest_version>/<bin_subpath>` if that directory exists.
pub(crate) fn find_highest_semver_bin(versions_root: &Path, bin_subpath: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(versions_root).ok()?;
    let mut best: Option<((u64, u64, u64, String), PathBuf)> = None;

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let bin_dir = path.join(bin_subpath);
        if !bin_dir.is_dir() {
            continue;
        }
        let key = parse_semver_sort_key(name);
        match &best {
            Some((best_key, _)) if &key <= best_key => {}
            _ => best = Some((key, bin_dir)),
        }
    }

    best.map(|(_, dir)| dir)
}

fn parse_semver_sort_key(raw: &str) -> (u64, u64, u64, String) {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let mut parts = trimmed.split(['.', '-', '+']);
    let major = parts.next().and_then(|p| p.parse::<u64>().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|p| p.parse::<u64>().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|p| p.parse::<u64>().ok()).unwrap_or(0);
    (major, minor, patch, raw.to_string())
}

fn find_env_case_aware<'a>(map: &'a HashMap<String, String>, key: &str) -> Option<&'a str> {
    if let Some(v) = map.get(key) {
        return Some(v.as_str());
    }
    #[cfg(windows)]
    {
        for (k, v) in map {
            if k.eq_ignore_ascii_case(key) {
                return Some(v.as_str());
            }
        }
    }
    None
}

fn has_non_empty_env(map: &HashMap<String, String>, key: &str) -> bool {
    find_env_case_aware(map, key)
        .map(|v| !v.is_empty())
        .unwrap_or(false)
}

/// Returns `true` if `key` is a volatile shell-internal, terminal-session, or probe-injected
/// variable that must NOT be copied from the login-shell probe into child commands.
pub(crate) fn is_skipped_probed_env_key(key: &str) -> bool {
    if key.is_empty() || key.contains('=') || key.contains('\0') {
        return true;
    }

    const EXACT_SKIP: &[&str] = &[
        "PATH",
        "PWD",
        "OLDPWD",
        "SHLVL",
        "_",
        "PS1",
        "PS2",
        "PS3",
        "PS4",
        "PROMPT",
        "RPROMPT",
        "PROMPT_COMMAND",
        "PROMPT_EOL_MARK",
        "TERM",
        "TERM_PROGRAM",
        "TERM_PROGRAM_VERSION",
        "TERM_SESSION_ID",
        "ITERM_SESSION_ID",
        "ITERM_PROFILE",
        "COLORTERM",
        "COLUMNS",
        "LINES",
        "WINDOWID",
        "TMUX",
        "TMUX_PANE",
        "STY",
        "SSH_TTY",
        "HISTFILE",
        "HISTSIZE",
        "SAVEHIST",
        "HISTCONTROL",
        "RANDOM",
        "LINENO",
        "SECONDS",
        "PPID",
        "UID",
        "EUID",
        "GID",
        "EGID",
        "GROUPS",
        "OPTIND",
        "OPTARG",
        "IFS",
        "MAILCHECK",
        "BATON_ENV_PROBE",
        "DISABLE_AUTO_UPDATE",
        "ZSH_TMUX_AUTOSTART",
        "POWERLEVEL9K_INSTANT_PROMPT",
        "GIT_TERMINAL_PROMPT",
    ];
    if EXACT_SKIP.contains(&key) {
        return true;
    }

    const PREFIX_SKIP: &[&str] = &[
        "BASH_FUNC_",
        "ZSH_",
        "OMZ_",
        "P9K_",
        "_P9K_",
        "COMP_",
    ];
    PREFIX_SKIP.iter().any(|prefix| key.starts_with(prefix))
}

/// Filters probed login-shell environment variables:
/// - Drops volatile/internal shell keys and `PATH` (handled separately by `merge_path_entries`).
/// - Drops empty values.
/// - Never overwrites non-empty variables already explicitly present in `process_env`.
pub fn filter_safe_probed_env(
    probed: &HashMap<String, String>,
    process_env: &HashMap<String, String>,
) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (k, v) in probed {
        if v.is_empty() || is_skipped_probed_env_key(k) {
            continue;
        }
        if has_non_empty_env(process_env, k) {
            continue;
        }
        out.insert(k.clone(), v.clone());
    }
    out
}

/// Shell syntax family used only when constructing the one-time environment probe script.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShellFlavor {
    Zsh,
    Bash,
    Fish,
    PosixSh,
    Csh,
    Nushell,
    Other,
}

impl ShellFlavor {
    pub(crate) fn from_shell_path(shell_path: &str) -> Self {
        let base = Path::new(shell_path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        match base.as_str() {
            "zsh" => Self::Zsh,
            "bash" => Self::Bash,
            "fish" => Self::Fish,
            "sh" | "dash" | "ash" | "ksh" | "mksh" => Self::PosixSh,
            "csh" | "tcsh" => Self::Csh,
            "nu" | "nushell" => Self::Nushell,
            _ => Self::Other,
        }
    }

    /// Shells where developers routinely initialize `nvm`, `pnpm`, `fnm`, etc. inside interactive
    /// rc files (`~/.zshrc`, `~/.bashrc`, `config.fish`).
    pub(crate) fn supports_interactive_login_probe(self) -> bool {
        matches!(self, Self::Zsh | Self::Bash | Self::Fish)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ProbeMarkers {
    pub nul_start: String,
    pub nul_end: String,
    pub nl_start: String,
    pub nl_end: String,
}

impl ProbeMarkers {
    pub(crate) fn new_random() -> Self {
        let token = uuid::Uuid::new_v4().simple().to_string();
        Self::with_token(&token)
    }

    pub(crate) fn with_token(token: &str) -> Self {
        Self {
            nul_start: format!("__BATON_ENV_NUL_START_{}__", token),
            nul_end: format!("__BATON_ENV_NUL_END_{}__", token),
            nl_start: format!("__BATON_ENV_NL_START_{}__", token),
            nl_end: format!("__BATON_ENV_NL_END_{}__", token),
        }
    }
}

/// Builds a shell-appropriate one-liner that prints sentinel markers around `env -0`
/// (with automatic newline-delimited `env` fallback when `env -0` is unsupported).
///
/// Uses `;` sequencing so non-zero warnings/errors from `~/.profile` or `~/.zshrc` never prevent
/// emitting the captured environment.
pub(crate) fn build_probe_script(flavor: ShellFlavor, markers: &ProbeMarkers) -> String {
    match flavor {
        ShellFlavor::Fish => format!(
            "printf '%s' '{ns}'; command env -0 2>/dev/null; set _rc $status; printf '%s' '{ne}'; if test $_rc -ne 0; printf '\\n%s\\n' '{ls}'; command env; printf '\\n%s\\n' '{le}'; end",
            ns = markers.nul_start,
            ne = markers.nul_end,
            ls = markers.nl_start,
            le = markers.nl_end,
        ),
        ShellFlavor::Nushell => format!(
            "print '{ls}'; ^env; print '{le}'",
            ls = markers.nl_start,
            le = markers.nl_end,
        ),
        ShellFlavor::Csh => format!(
            "printf '\\n{ls}\\n'; env; printf '\\n{le}\\n'",
            ls = markers.nl_start,
            le = markers.nl_end,
        ),
        ShellFlavor::Zsh | ShellFlavor::Bash | ShellFlavor::PosixSh | ShellFlavor::Other => {
            format!(
                "printf '%s' '{ns}'; command env -0 2>/dev/null; _rc=$?; printf '%s' '{ne}'; if [ \"$_rc\" -ne 0 ]; then printf '\\n%s\\n' '{ls}'; command env; printf '\\n%s\\n' '{le}'; fi",
                ns = markers.nul_start,
                ne = markers.nul_end,
                ls = markers.nl_start,
                le = markers.nl_end,
            )
        }
    }
}

/// Extracts key-value environment pairs from raw probe stdout bytes bounded by `markers`.
///
/// Prefers the NUL-delimited `env -0` section (exact support for multi-line values), falling back
/// to the newline-delimited section when `env -0` was unavailable or empty. Any leading/trailing
/// MOTD banners or `~/.profile` warnings outside the markers are ignored.
pub(crate) fn parse_probed_env_output(
    raw_stdout: &[u8],
    markers: &ProbeMarkers,
) -> Option<HashMap<String, String>> {
    // 1. Try NUL-delimited section first
    if let Some(slice) = extract_between_bytes(
        raw_stdout,
        markers.nul_start.as_bytes(),
        markers.nul_end.as_bytes(),
    ) {
        let mut map = HashMap::new();
        for entry in slice.split(|&b| b == 0) {
            if entry.is_empty() {
                continue;
            }
            if let Some(eq_pos) = entry.iter().position(|&b| b == b'=') {
                let key = String::from_utf8_lossy(&entry[..eq_pos]).into_owned();
                let val = String::from_utf8_lossy(&entry[eq_pos + 1..]).into_owned();
                if !key.is_empty() && !key.contains('\n') && !key.contains('\r') {
                    map.insert(key, val);
                }
            }
        }
        if !map.is_empty() {
            return Some(map);
        }
    }

    // 2. Fallback to newline-delimited section
    if let Some(slice) = extract_between_bytes(
        raw_stdout,
        markers.nl_start.as_bytes(),
        markers.nl_end.as_bytes(),
    ) {
        let text = String::from_utf8_lossy(slice);
        let mut map = HashMap::new();
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            if let Some((k, v)) = line.split_once('=') {
                if is_valid_posix_env_key(k) {
                    map.insert(k.to_string(), v.to_string());
                }
            }
        }
        if !map.is_empty() {
            return Some(map);
        }
    }

    None
}

fn is_valid_posix_env_key(key: &str) -> bool {
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn extract_between_bytes<'a>(haystack: &'a [u8], start: &[u8], end: &[u8]) -> Option<&'a [u8]> {
    let s_idx = find_subslice(haystack, start)?;
    let after_start = s_idx + start.len();
    let e_rel = find_subslice(&haystack[after_start..], end)?;
    Some(&haystack[after_start..after_start + e_rel])
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[cfg(unix)]
fn detect_user_login_shell(process_env: &HashMap<String, String>) -> Option<String> {
    if let Some(shell) = process_env
        .get("SHELL")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && Path::new(s).is_file())
    {
        return Some(shell.to_string());
    }

    if let Some(pw_shell) = detect_passwd_shell().filter(|s| Path::new(s).is_file()) {
        return Some(pw_shell);
    }

    #[cfg(target_os = "macos")]
    let defaults = ["/bin/zsh", "/bin/bash", "/bin/sh"];
    #[cfg(not(target_os = "macos"))]
    let defaults = ["/bin/bash", "/bin/zsh", "/bin/sh"];

    for cand in defaults {
        if Path::new(cand).is_file() {
            return Some(cand.to_string());
        }
    }
    None
}

#[cfg(unix)]
fn detect_passwd_shell() -> Option<String> {
    use std::ffi::CStr;
    use std::mem::MaybeUninit;

    let uid = unsafe { libc::geteuid() };
    let mut pwd = MaybeUninit::<libc::passwd>::uninit();
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    let mut buf = vec![0u8; 4096];

    let rc = unsafe {
        libc::getpwuid_r(
            uid,
            pwd.as_mut_ptr(),
            buf.as_mut_ptr() as *mut libc::c_char,
            buf.len(),
            &mut result,
        )
    };
    if rc != 0 || result.is_null() {
        return None;
    }
    let pwd = unsafe { pwd.assume_init() };
    if pwd.pw_shell.is_null() {
        return None;
    }
    unsafe { CStr::from_ptr(pwd.pw_shell) }
        .to_str()
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Probes `shell_path` to capture the user's login-shell environment.
///
/// For `zsh`/`bash`/`fish`, attempts `-ilc` first (so `~/.zshrc` / `~/.bashrc` toolchain
/// managers like `nvm` and `pnpm` are captured) and falls back to `-lc` if `-ilc` fails or
/// times out.
#[cfg(unix)]
pub(crate) fn probe_login_shell_env_with_timeouts(
    shell_path: &str,
    interactive_timeout: Duration,
    login_timeout: Duration,
) -> Option<HashMap<String, String>> {
    let flavor = ShellFlavor::from_shell_path(shell_path);
    let markers = ProbeMarkers::new_random();
    let script = build_probe_script(flavor, &markers);

    if flavor.supports_interactive_login_probe() {
        let args = if flavor == ShellFlavor::Fish {
            vec!["-i", "-l", "-c", script.as_str()]
        } else {
            vec!["-ilc", script.as_str()]
        };
        if let Some(env) =
            run_single_shell_probe(shell_path, &args, &markers, interactive_timeout)
        {
            return Some(env);
        }
    }

    let login_args = match flavor {
        ShellFlavor::Fish | ShellFlavor::Nushell => vec!["-l", "-c", script.as_str()],
        ShellFlavor::Csh => vec!["-l", "-c", script.as_str()],
        _ => vec!["-lc", script.as_str()],
    };
    run_single_shell_probe(shell_path, &login_args, &markers, login_timeout)
}

#[cfg(unix)]
fn run_single_shell_probe(
    shell_path: &str,
    args: &[&str],
    markers: &ProbeMarkers,
    timeout: Duration,
) -> Option<HashMap<String, String>> {
    use std::os::unix::process::CommandExt;

    let mut cmd = StdCommand::new(shell_path);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("BATON_ENV_PROBE", "1")
        .env("DISABLE_AUTO_UPDATE", "true")
        .env("ZSH_TMUX_AUTOSTART", "false")
        .env("POWERLEVEL9K_INSTANT_PROMPT", "off")
        .env("GIT_TERMINAL_PROMPT", "0");

    if let Some(home) = dirs::home_dir() {
        if home.is_dir() {
            cmd.current_dir(home);
        }
    }
    // Use `setsid()` instead of `process_group(0)` (`setpgid`) for the login-shell probe:
    // - Still makes the child leader of a dedicated process group (`pgid == pid`) so
    //   `kill_process_group(pid)` terminates the entire subtree on timeout;
    // - Also detaches from any controlling TTY so interactive shells (`zsh -ilc`, `bash -ilc`)
    //   never hang on `SIGTTOU` / `SIGTTIN` when probing from a terminal-attached process.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }

    let mut child = cmd.spawn().ok()?;
    let pid = child.id();
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let stdout_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = stdout_pipe {
            let _ = r
                .by_ref()
                .take(PROBE_MAX_STREAM_BYTES as u64)
                .read_to_end(&mut buf);
            let _ = std::io::copy(&mut r, &mut std::io::sink());
        }
        buf
    });
    let stderr_handle = std::thread::spawn(move || {
        if let Some(mut r) = stderr_pipe {
            let _ = std::io::copy(&mut r, &mut std::io::sink());
        }
    });

    let deadline = Instant::now() + timeout;
    let timed_out = loop {
        match child.try_wait() {
            Ok(Some(_status)) => break false,
            Ok(None) => {
                if Instant::now() >= deadline {
                    crate::worker::kill_process_group(pid);
                    let _ = child.kill();
                    let _ = child.wait();
                    break true;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                crate::worker::kill_process_group(pid);
                let _ = child.kill();
                let _ = child.wait();
                break true;
            }
        }
    };

    let stdout_bytes = stdout_handle.join().unwrap_or_default();
    let _ = stderr_handle.join();

    if timed_out {
        crate::logging::warn(
            "shell_env",
            &format!(
                "Login shell probe timed out after {}ms (shell={}, args={:?})",
                timeout.as_millis(),
                shell_path,
                args.first().copied().unwrap_or("")
            ),
        );
        return None;
    }

    parse_probed_env_output(&stdout_bytes, markers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_probed_env_output_nul_ignores_profile_noise_and_supports_multiline() {
        let markers = ProbeMarkers::with_token("test123");
        let mut raw = Vec::new();
        raw.extend_from_slice(
            b"/Users/dev/.profile: line 4: /Users/dev/.deno/env.: No such file or directory\nWelcome banner!\n",
        );
        raw.extend_from_slice(markers.nul_start.as_bytes());
        raw.extend_from_slice(b"PATH=/Users/dev/Library/pnpm:/opt/homebrew/bin:/usr/bin:/bin\0");
        raw.extend_from_slice(b"PNPM_HOME=/Users/dev/Library/pnpm\0");
        raw.extend_from_slice(b"MULTILINE_CERT=line1\nline2\nline3\0");
        raw.extend_from_slice(markers.nul_end.as_bytes());
        raw.extend_from_slice(b"\ntrailing logout message\n");

        let parsed = parse_probed_env_output(&raw, &markers).expect("should parse NUL env");
        assert_eq!(
            parsed.get("PATH").map(String::as_str),
            Some("/Users/dev/Library/pnpm:/opt/homebrew/bin:/usr/bin:/bin")
        );
        assert_eq!(
            parsed.get("PNPM_HOME").map(String::as_str),
            Some("/Users/dev/Library/pnpm")
        );
        assert_eq!(
            parsed.get("MULTILINE_CERT").map(String::as_str),
            Some("line1\nline2\nline3")
        );
    }

    #[test]
    fn test_parse_probed_env_output_falls_back_to_newline_when_nul_empty() {
        let markers = ProbeMarkers::with_token("nlfallback");
        let raw = format!(
            "noisy motd\n{ns}{ne}\n{ls}\nPATH=/custom/bin:/usr/bin\nCARGO_HOME=/Users/dev/.cargo\nnot a valid line\n{le}\n",
            ns = markers.nul_start,
            ne = markers.nul_end,
            ls = markers.nl_start,
            le = markers.nl_end,
        );

        let parsed =
            parse_probed_env_output(raw.as_bytes(), &markers).expect("should parse NL fallback");
        assert_eq!(
            parsed.get("PATH").map(String::as_str),
            Some("/custom/bin:/usr/bin")
        );
        assert_eq!(
            parsed.get("CARGO_HOME").map(String::as_str),
            Some("/Users/dev/.cargo")
        );
        assert!(!parsed.contains_key("not a valid line"));
    }

    #[test]
    fn test_parse_probed_env_output_returns_none_without_markers() {
        let markers = ProbeMarkers::with_token("missing");
        assert!(parse_probed_env_output(b"PATH=/usr/bin\n", &markers).is_none());
    }

    #[test]
    fn test_merge_path_entries_gui_minimal_process_path_prioritizes_login_shell_over_usr_bin() {
        let process_path = "/usr/bin:/bin:/usr/sbin:/sbin";
        let login_path =
            "/Users/dev/.nvm/versions/node/v22.14.0/bin:/Users/dev/Library/pnpm:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin";
        let fallbacks = vec![
            PathBuf::from("/Users/dev/.local/bin"),
            PathBuf::from("/Users/dev/.cargo/bin"),
            PathBuf::from("/opt/homebrew/bin"),
        ];

        let merged = merge_path_entries(process_path, Some(login_path), &fallbacks);
        let parts: Vec<String> = std::env::split_paths(&merged)
            .map(|p| p.to_string_lossy().into_owned())
            .collect();

        let idx = |target: &str| {
            parts
                .iter()
                .position(|p| p == target)
                .unwrap_or_else(|| panic!("missing {} in {:?}", target, parts))
        };

        // Login-shell toolchains come strictly before /usr/bin
        assert!(idx("/Users/dev/.nvm/versions/node/v22.14.0/bin") < idx("/usr/bin"));
        assert!(idx("/Users/dev/Library/pnpm") < idx("/usr/bin"));
        assert!(idx("/opt/homebrew/bin") < idx("/usr/bin"));
        // Fallbacks not present in login PATH are still appended cleanly
        assert!(parts.iter().any(|p| p == "/Users/dev/.cargo/bin"));
        // Deduplicated: /opt/homebrew/bin and /usr/bin appear exactly once
        assert_eq!(
            parts.iter().filter(|p| *p == "/opt/homebrew/bin").count(),
            1
        );
        assert_eq!(parts.iter().filter(|p| *p == "/usr/bin").count(), 1);
    }

    #[test]
    fn test_merge_path_entries_preserves_custom_process_path_and_fallback_when_probe_fails() {
        let process_path = "/tmp/active-venv/bin:/usr/bin:/bin";
        let fallbacks = vec![
            PathBuf::from("/Users/dev/.cargo/bin"),
            PathBuf::from("/Users/dev/Library/pnpm"),
            PathBuf::from("/opt/homebrew/bin"),
        ];

        let merged = merge_path_entries(process_path, None, &fallbacks);
        let parts: Vec<String> = std::env::split_paths(&merged)
            .map(|p| p.to_string_lossy().into_owned())
            .collect();

        let idx = |target: &str| {
            parts
                .iter()
                .position(|p| p == target)
                .unwrap_or_else(|| panic!("missing {} in {:?}", target, parts))
        };

        // Active virtualenv / test override stays #1
        assert_eq!(idx("/tmp/active-venv/bin"), 0);
        // Even with probe failure, curated toolchains still precede /usr/bin
        assert!(idx("/Users/dev/.cargo/bin") < idx("/usr/bin"));
        assert!(idx("/Users/dev/Library/pnpm") < idx("/usr/bin"));
        assert!(idx("/opt/homebrew/bin") < idx("/usr/bin"));
    }

    #[test]
    fn test_filter_safe_probed_env_preserves_toolchains_and_respects_process_overrides() {
        let mut probed = HashMap::new();
        probed.insert("PATH".into(), "/a:/b".into());
        probed.insert("PNPM_HOME".into(), "/Users/dev/Library/pnpm".into());
        probed.insert("CARGO_HOME".into(), "/Users/dev/.cargo".into());
        probed.insert("LANG".into(), "en_US.UTF-8".into());
        probed.insert("PWD".into(), "/Users/dev".into());
        probed.insert("SHLVL".into(), "3".into());
        probed.insert("PS1".into(), "$ ".into());
        probed.insert("BASH_FUNC_myfn%%".into(), "() { echo hi; }".into());
        probed.insert("ZSH_TMUX_AUTOSTART".into(), "false".into());
        probed.insert("BATON_ENV_PROBE".into(), "1".into());
        probed.insert("EXISTING_VAR".into(), "from-shell".into());

        let mut process_env = HashMap::new();
        process_env.insert("EXISTING_VAR".into(), "from-process".into());

        let filtered = filter_safe_probed_env(&probed, &process_env);
        assert_eq!(
            filtered.get("PNPM_HOME").map(String::as_str),
            Some("/Users/dev/Library/pnpm")
        );
        assert_eq!(
            filtered.get("CARGO_HOME").map(String::as_str),
            Some("/Users/dev/.cargo")
        );
        assert_eq!(filtered.get("LANG").map(String::as_str), Some("en_US.UTF-8"));
        // Skipped volatile/internal vars
        for skipped in [
            "PATH",
            "PWD",
            "SHLVL",
            "PS1",
            "BASH_FUNC_myfn%%",
            "ZSH_TMUX_AUTOSTART",
            "BATON_ENV_PROBE",
        ] {
            assert!(
                !filtered.contains_key(skipped),
                "{} must be filtered out",
                skipped
            );
        }
        // Existing process env is never clobbered
        assert!(!filtered.contains_key("EXISTING_VAR"));
    }

    #[test]
    fn test_find_highest_semver_bin_orders_numerically() {
        let root = std::env::temp_dir().join(format!("baton-semver-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("v9.11.2/bin")).unwrap();
        std::fs::create_dir_all(root.join("v20.18.0/bin")).unwrap();
        std::fs::create_dir_all(root.join("v24.2.1/bin")).unwrap();
        std::fs::create_dir_all(root.join("v24.15.0/bin")).unwrap();
        // Directory without `bin/` should be ignored
        std::fs::create_dir_all(root.join("v99.0.0")).unwrap();

        let best = find_highest_semver_bin(&root, "bin").expect("should pick highest semver");
        assert_eq!(best, root.join("v24.15.0/bin"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_shell_flavor_classification() {
        assert_eq!(ShellFlavor::from_shell_path("/bin/zsh"), ShellFlavor::Zsh);
        assert_eq!(
            ShellFlavor::from_shell_path("/opt/homebrew/bin/bash"),
            ShellFlavor::Bash
        );
        assert_eq!(
            ShellFlavor::from_shell_path("/opt/homebrew/bin/fish"),
            ShellFlavor::Fish
        );
        assert_eq!(ShellFlavor::from_shell_path("/bin/sh"), ShellFlavor::PosixSh);
        assert_eq!(
            ShellFlavor::from_shell_path("/usr/bin/dash"),
            ShellFlavor::PosixSh
        );
        assert_eq!(
            ShellFlavor::from_shell_path("/opt/homebrew/bin/nu"),
            ShellFlavor::Nushell
        );
        assert!(ShellFlavor::Zsh.supports_interactive_login_probe());
        assert!(ShellFlavor::Bash.supports_interactive_login_probe());
        assert!(ShellFlavor::Fish.supports_interactive_login_probe());
        assert!(!ShellFlavor::PosixSh.supports_interactive_login_probe());
        assert!(!ShellFlavor::Nushell.supports_interactive_login_probe());
    }

    #[cfg(unix)]
    #[test]
    fn test_probe_login_shell_falls_back_from_failing_interactive_to_login_and_ignores_warnings() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("baton-mock-shell-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        // Name it "zsh" so `ShellFlavor::from_shell_path` tests the `-ilc` -> `-lc` fallback path.
        let mock_zsh = dir.join("zsh");
        let script = r#"#!/bin/sh
if [ "$1" = "-ilc" ]; then
    echo "simulated broken .zshrc exiting early" >&2
    exit 1
fi
echo "simulated ~/.profile warning: missing file"
echo "simulated ~/.profile stderr warning" >&2
export PATH="/mock/pnpm/bin:/mock/cargo/bin:/usr/bin:/bin"
export PNPM_HOME="/mock/pnpm/bin"
shift
/bin/sh -c "$1"
"#;
        std::fs::write(&mock_zsh, script).unwrap();
        std::fs::set_permissions(&mock_zsh, std::fs::Permissions::from_mode(0o755)).unwrap();

        let probed = probe_login_shell_env_with_timeouts(
            mock_zsh.to_str().unwrap(),
            Duration::from_secs(2),
            Duration::from_secs(2),
        )
        .expect("should fall back to -lc and extract env despite profile warnings");

        assert_eq!(
            probed.get("PATH").map(String::as_str),
            Some("/mock/pnpm/bin:/mock/cargo/bin:/usr/bin:/bin")
        );
        assert_eq!(
            probed.get("PNPM_HOME").map(String::as_str),
            Some("/mock/pnpm/bin")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn test_probe_login_shell_timeout_kills_hanging_shell_and_returns_none() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("baton-hang-shell-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let hang_sh = dir.join("sh");
        let script = "#!/bin/sh\nsleep 30\n";
        std::fs::write(&hang_sh, script).unwrap();
        std::fs::set_permissions(&hang_sh, std::fs::Permissions::from_mode(0o755)).unwrap();

        let start = Instant::now();
        let probed = probe_login_shell_env_with_timeouts(
            hang_sh.to_str().unwrap(),
            Duration::from_millis(200),
            Duration::from_millis(200),
        );
        let elapsed = start.elapsed();

        assert!(probed.is_none());
        assert!(
            elapsed < Duration::from_secs(2),
            "hanging probe should abort quickly, took {:?}",
            elapsed
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn test_build_std_shell_command_executes_with_resolved_toolchain_and_preserves_path_order() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("baton-exec-env-{}", uuid::Uuid::new_v4()));
        let high_prio = dir.join("high_bin");
        let low_prio = dir.join("low_bin");
        std::fs::create_dir_all(&high_prio).unwrap();
        std::fs::create_dir_all(&low_prio).unwrap();

        let high_tool = high_prio.join("fake_pnpm");
        let low_tool = low_prio.join("fake_pnpm");
        std::fs::write(&high_tool, "#!/bin/sh\necho \"HIGH:$PNPM_HOME\"\n").unwrap();
        std::fs::write(&low_tool, "#!/bin/sh\necho \"LOW:$PNPM_HOME\"\n").unwrap();
        std::fs::set_permissions(&high_tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&low_tool, std::fs::Permissions::from_mode(0o755)).unwrap();

        let mut extra_env = BTreeMap::new();
        extra_env.insert("PNPM_HOME".to_string(), "/custom/pnpm/home".to_string());
        let env = ResolvedShellEnv {
            path: format!(
                "{}:{}:/usr/bin:/bin",
                high_prio.display(),
                low_prio.display()
            ),
            extra_env,
            source_shell: Some("/bin/zsh".to_string()),
            probe_succeeded: true,
        };

        let out = build_std_shell_command_with_env(
            "CUSTOM_INLINE=1 fake_pnpm && echo \"INLINE=$CUSTOM_INLINE\"",
            &dir,
            &env,
        )
        .output()
        .expect("shell command should execute");

        assert!(out.status.success());
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(stdout.trim(), "HIGH:/custom/pnpm/home\nINLINE=");
        // Zero profile warning noise on stderr
        assert!(stderr.trim().is_empty(), "unexpected stderr: {}", stderr);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn test_build_resolved_shell_env_discovers_home_toolchain_fallbacks_when_probe_unavailable() {
        let fake_home =
            std::env::temp_dir().join(format!("baton-fake-home-{}", uuid::Uuid::new_v4()));
        let pnpm_dir = fake_home.join("Library/pnpm");
        let cargo_dir = fake_home.join(".cargo/bin");
        let nvm_v18 = fake_home.join(".nvm/versions/node/v18.20.4/bin");
        let nvm_v22 = fake_home.join(".nvm/versions/node/v22.14.0/bin");
        std::fs::create_dir_all(&pnpm_dir).unwrap();
        std::fs::create_dir_all(&cargo_dir).unwrap();
        std::fs::create_dir_all(&nvm_v18).unwrap();
        std::fs::create_dir_all(&nvm_v22).unwrap();

        let mut process_env = HashMap::new();
        process_env.insert("PATH".into(), "/usr/bin:/bin:/usr/sbin:/sbin".into());

        let resolved = build_resolved_shell_env(
            &process_env,
            Some(&fake_home),
            Some("/bin/zsh".to_string()),
            None,
        );
        assert!(!resolved.probe_succeeded);
        assert!(resolved.extra_env.is_empty());

        let parts: Vec<PathBuf> = std::env::split_paths(&resolved.path).collect();
        let pos = |target: &Path| {
            parts
                .iter()
                .position(|p| p == target)
                .unwrap_or_else(|| panic!("missing {:?} in {:?}", target, parts))
        };

        // Discovered pnpm, cargo, and highest-semver nvm node precede /usr/bin
        let usr_bin_idx = pos(Path::new("/usr/bin"));
        assert!(pos(&pnpm_dir) < usr_bin_idx);
        assert!(pos(&cargo_dir) < usr_bin_idx);
        assert!(pos(&nvm_v22) < usr_bin_idx);
        assert!(!parts.iter().any(|p| p == &nvm_v18));

        let _ = std::fs::remove_dir_all(&fake_home);
    }

    #[cfg(unix)]
    #[test]
    fn test_resolved_shell_env_probes_host_shell_without_sigttou_and_includes_usr_bin() {
        let env = resolved_shell_env();
        assert!(
            env.probe_succeeded,
            "host login-shell probe should succeed without SIGTTOU hang (shell={:?})",
            env.source_shell
        );
        let parts: Vec<PathBuf> = std::env::split_paths(&env.path).collect();
        assert!(
            parts.iter().any(|p| p == Path::new("/usr/bin")),
            "resolved PATH should contain /usr/bin: {}",
            env.path
        );
    }
}
