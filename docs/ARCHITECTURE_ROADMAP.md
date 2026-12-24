# Agent Teams Architecture Roadmap

## 1. Backend Decomposition: `orchestrator.rs` -> `services/*`

`src-tauri/src/orchestrator.rs` (~1,670 lines) currently combines project registry, worker lifecycle, master turn coordination, git worktree operations, and settings/model management. Split into focused services behind a thin `Orchestrator` facade (holding shared `Arc<Database>`, `AppHandle`, and runtime handles):

```text
Tauri Commands (lib.rs) / MCP Tools (mcp_server.rs)
                        |
                        v
            Orchestrator (thin facade)
     +--------+--------+--------+--------+--------+
     |        |        |        |        |        |
     v        v        v        v        v        v
  project   task    master     git   settings  attachments
```

| Service Module | Owned Responsibilities | Methods Migrated from `orchestrator.rs` |
| --- | --- | --- |
| `services/project.rs` | Local repo scanning, authorized path guard, project CRUD, IDE/Terminal launch | `scan_local_repos`, `validate_authorized_path`, `register_project`, `delete_project`, `open_path_in_ide`, `open_path_in_terminal`, `project_summary_map` |
| `services/task.rs` | Worker dispatch, follow-up messaging, stop/archive/delete, event stream & stall watchdog | `dispatch_task`, `send_to_task`, `stop_task`, `archive_task`, `unarchive_task`, `delete_task`, `update_task_mode`, `update_task_model`, `get_task_events`, `shutdown_all` |
| `services/master.rs` | Master conversation turns, cancellation, touched-task tracking, context reset | `send_master_user_message`, `cancel_master_turn`, `reset_master_context`, `clear/record/take_turn_touched_tasks`, `emit_master_*` |
| `services/git.rs` | Worktree diff snapshot, merge-back with conflict reporting, branch/worktree cleanup | `get_task_diff`, `merge_task_worktree`, `cleanup_task_worktree` (delegating to `git.rs`) |
| `services/settings.rs` | AppSettings persistence, model catalog discovery/cache, runtime health checks | `update_settings`, `set_default_worker_mode`, `set_master_model`, `list_available_models`, `check_health`, `parse_ide_command`, `expand_tilde` |

**Invariants during refactor:**
- Services receive `&Arc<Database>` and a small `EventEmitter` wrapper around `AppHandle` so unit tests can mock events without booting a Tauri window.
- No service imports another service's private state; cross-domain orchestration (e.g. `task` -> `git` worktree setup) goes through explicit traits or facade calls.

---

## 2. Frontend State & Testing Pyramid

- **Centralized Store (`src/store/appStore.ts`)**: Built on React 19 native `useSyncExternalStore` + shallow-equal selector caching (`useAppStore(selector)`), zero runtime dependency bloat. Next PR replaces `useState` prop-drilling in `App.tsx` incrementally by binding Tauri event listeners directly to `appStoreActions`.
- **Test Pyramid (`vitest.config.ts`, `src/__tests__/`)**:
  - Unit tests (`pnpm test`): store mutations, `upsertTask` incremental merges, toast queue bounds, selector stability, and `@git-diff-view/core` diff-sanitization regressions.
  - Rust tests (`cargo test --manifest-path src-tauri/Cargo.toml`): DB schema, git worktree edge cases, and service invariants.
  - CI Gate (`.github/workflows/ci.yml`): parallel frontend (`tsc`, `vitest`, `vite build`) and Rust (`cargo test`, non-blocking `clippy`).

---

## 3. Tauri v2 Updater & macOS Release Activation

`.github/workflows/release.yml` builds unsigned macOS artifacts out of the box on `v*` tags and automatically enables signing + `latest.json` once secrets are configured.

### Step 1: Generate Updater Keypair
```bash
pnpm tauri signer generate -w ~/.tauri/agent-teams.key
```
Save the generated **private key** securely; copy the **public key** string for Step 3.

### Step 2: Enable Tauri v2 Updater Plugin
```bash
cargo add tauri-plugin-updater --manifest-path src-tauri/Cargo.toml
pnpm add @tauri-apps/plugin-updater
```
Register `.plugin(tauri_plugin_updater::Builder::new().build())` in `src-tauri/src/lib.rs` and add `"updater:default"` to `src-tauri/capabilities/default.json`.

### Step 3: Configure `src-tauri/tauri.conf.json`
```json
{
  "bundle": {
    "createUpdaterArtifacts": true
  },
  "plugins": {
    "updater": {
      "pubkey": "<PASTE_PUBLIC_KEY_HERE>",
      "endpoints": [
        "https://github.com/<OWNER>/<REPO>/releases/latest/download/latest.json"
      ]
    }
  }
}
```

### Step 4: Configure GitHub Repository Secrets
- **Tauri Updater (required for `latest.json`)**: `TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`
- **Apple Code Signing & Notarization (optional, for Gatekeeper)**: `APPLE_CERTIFICATE` (base64 `.p12`), `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY`, `APPLE_ID`, `APPLE_PASSWORD` (app-specific), `APPLE_TEAM_ID`

### Step 5: Cut a Release
```bash
git tag v0.2.0 && git push origin v0.2.0
```
GitHub Actions builds `aarch64-apple-darwin` & `x86_64-apple-darwin`, uploads signed `.dmg`/`.app.tar.gz`/`.sig` plus `latest.json` into a draft release for final review and publish.
