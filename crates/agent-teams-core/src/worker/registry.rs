#![allow(dead_code)]
//! Central registry for multi-CLI agent providers.
//!
//! Manages built-in (`agy`, `codex`, `claude`) and custom `AgentCliProvider`
//! implementations, providing lookup by id/kind, read-only local binary
//! detection, and default provider resolution.

use crate::worker::agy_provider::AgyProvider;
use crate::worker::claude_provider::ClaudeProvider;
use crate::worker::codex_provider::CodexProvider;
use crate::worker::provider::{AgentCliKind, AgentCliProvider, ProviderBinaryStatus};
use std::collections::HashMap;
use std::sync::Arc;

pub struct ProviderRegistry {
    providers: Vec<Arc<dyn AgentCliProvider>>,
}

impl Default for ProviderRegistry {
    fn default() -> Self {
        Self::with_builtin_providers()
    }
}

impl ProviderRegistry {
    /// Creates an empty registry (useful for custom provider setups or isolated tests).
    pub fn new() -> Self {
        Self {
            providers: Vec::new(),
        }
    }

    /// Creates a registry pre-populated with built-in providers in priority order:
    /// `agy` -> `codex` -> `claude`.
    pub fn with_builtin_providers() -> Self {
        let mut registry = Self::new();
        registry.register(Arc::new(AgyProvider::new()));
        registry.register(Arc::new(CodexProvider::new()));
        registry.register(Arc::new(ClaudeProvider::new()));
        registry
    }

    /// Registers a provider, replacing any existing provider with the same canonical id.
    pub fn register(&mut self, provider: Arc<dyn AgentCliProvider>) {
        let id = provider.id().to_ascii_lowercase();
        if let Some(slot) = self
            .providers
            .iter_mut()
            .find(|p| p.id().eq_ignore_ascii_case(&id))
        {
            *slot = provider;
        } else {
            self.providers.push(provider);
        }
    }

    /// Returns all registered providers in priority order.
    pub fn list_providers(&self) -> Vec<Arc<dyn AgentCliProvider>> {
        self.providers.clone()
    }

    /// Looks up a provider by id or alias (e.g. `"agy"`, `"codex"`, `"claude"`, `"claude-code"`, `"cc"`, or custom id).
    pub fn get(&self, kind_or_id: &str) -> Option<Arc<dyn AgentCliProvider>> {
        let trimmed = kind_or_id.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(exact) = self
            .providers
            .iter()
            .find(|p| p.id().eq_ignore_ascii_case(trimmed))
        {
            return Some(Arc::clone(exact));
        }
        let kind = AgentCliKind::from_id(trimmed);
        self.get_by_kind(&kind)
    }

    /// Looks up a provider by strongly-typed `AgentCliKind`.
    pub fn get_by_kind(&self, kind: &AgentCliKind) -> Option<Arc<dyn AgentCliProvider>> {
        self.providers
            .iter()
            .find(|p| &p.kind() == kind || p.id().eq_ignore_ascii_case(kind.id()))
            .map(Arc::clone)
    }

    /// Detects installation status, resolved binary path, version, and capabilities
    /// for all registered providers. `custom_paths` maps provider id (or alias) -> binary path.
    pub fn detect_all_providers(
        &self,
        custom_paths: &HashMap<String, String>,
    ) -> Vec<ProviderBinaryStatus> {
        self.providers
            .iter()
            .map(|provider| {
                let custom = lookup_custom_path(custom_paths, provider.as_ref());
                provider.detect_binary(custom)
            })
            .collect()
    }

    /// Resolves the best available default provider using standard system paths:
    /// prefers the first installed provider in priority order (`agy` -> `codex` -> `claude`),
    /// falling back to `agy` (or the first registered provider) when none are installed.
    pub fn resolve_default_provider(&self) -> Option<Arc<dyn AgentCliProvider>> {
        self.resolve_default_provider_with_paths(&HashMap::new())
    }

    /// Same as `resolve_default_provider()`, honoring custom binary path overrides.
    pub fn resolve_default_provider_with_paths(
        &self,
        custom_paths: &HashMap<String, String>,
    ) -> Option<Arc<dyn AgentCliProvider>> {
        let statuses = self.detect_all_providers(custom_paths);
        if let Some(found) = statuses.into_iter().find(|s| s.installed) {
            if let Some(provider) = self.get(&found.provider_id) {
                return Some(provider);
            }
        }
        self.get_by_kind(&AgentCliKind::Agy)
            .or_else(|| self.providers.first().map(Arc::clone))
    }

    /// Resolves an explicitly preferred provider if registered, otherwise falls back to
    /// `resolve_default_provider_with_paths`.
    pub fn resolve_provider(
        &self,
        preferred: Option<&str>,
        custom_paths: &HashMap<String, String>,
    ) -> Option<Arc<dyn AgentCliProvider>> {
        if let Some(pref) = preferred.map(|s| s.trim()).filter(|s| !s.is_empty()) {
            if let Some(p) = self.get(pref) {
                return Some(p);
            }
        }
        self.resolve_default_provider_with_paths(custom_paths)
    }
}

fn lookup_custom_path<'a>(
    custom_paths: &'a HashMap<String, String>,
    provider: &dyn AgentCliProvider,
) -> Option<&'a str> {
    if let Some(v) = custom_paths.get(provider.id()) {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            return Some(trimmed);
        }
    }
    for (k, v) in custom_paths {
        let trimmed = v.trim();
        if trimmed.is_empty() {
            continue;
        }
        if k.eq_ignore_ascii_case(provider.id()) || AgentCliKind::from_id(k) == provider.kind() {
            return Some(trimmed);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ModelInfo;
    use crate::worker::provider::{
        AgentProviderCapabilities, NormalizedStreamEvent, PermissionModeMapping,
        ProviderCommandSpec, ProviderRunRequest,
    };
    use anyhow::Result;

    struct DummyCustomProvider {
        id: String,
        installed: bool,
    }

    impl AgentCliProvider for DummyCustomProvider {
        fn kind(&self) -> AgentCliKind {
            AgentCliKind::Custom(self.id.clone())
        }
        fn id(&self) -> &str {
            &self.id
        }
        fn display_name(&self) -> &str {
            "Custom CLI"
        }
        fn capabilities(&self) -> AgentProviderCapabilities {
            AgentProviderCapabilities::default()
        }
        fn default_binary_candidates(&self) -> Vec<String> {
            vec!["/nonexistent/custom-cli-binary".into()]
        }
        fn detect_binary(&self, custom_path: Option<&str>) -> ProviderBinaryStatus {
            ProviderBinaryStatus {
                provider_id: self.id.clone(),
                kind: self.kind(),
                display_name: self.display_name().to_string(),
                installed: self.installed,
                resolved_path: custom_path
                    .map(|s| s.to_string())
                    .or_else(|| self.installed.then(|| "/bin/sh".to_string())),
                version: self.installed.then(|| "0.1.0-test".to_string()),
                capabilities: self.capabilities(),
                warning: (!self.installed).then(|| "not installed".to_string()),
            }
        }
        fn list_models(&self, _binary_path: Option<&str>) -> Vec<ModelInfo> {
            vec![]
        }
        fn map_permission_mode(&self, mode: &str, skip: bool) -> PermissionModeMapping {
            PermissionModeMapping {
                normalized_mode: mode.to_string(),
                cli_args: vec![],
                auto_skip_permissions: skip,
                description: "dummy".into(),
            }
        }
        fn build_worker_command(&self, req: &ProviderRunRequest) -> Result<ProviderCommandSpec> {
            Ok(ProviderCommandSpec {
                program: self.id.clone(),
                args: vec![req.prompt.clone()],
                env: HashMap::new(),
                stdin_payload: None,
                workdir: req.workdir.clone(),
                cleanup_files: vec![],
            })
        }
        fn parse_stream_line(&self, _line: &str) -> Vec<NormalizedStreamEvent> {
            vec![]
        }
    }

    #[test]
    fn test_registry_builtin_lookup_and_aliases() {
        let registry = ProviderRegistry::with_builtin_providers();
        assert_eq!(registry.list_providers().len(), 3);

        assert_eq!(registry.get("agy").unwrap().kind(), AgentCliKind::Agy);
        assert_eq!(registry.get("AGY").unwrap().kind(), AgentCliKind::Agy);
        assert_eq!(registry.get("codex").unwrap().kind(), AgentCliKind::Codex);
        assert_eq!(
            registry.get("claude").unwrap().kind(),
            AgentCliKind::ClaudeCode
        );
        assert_eq!(
            registry.get("claude-code").unwrap().kind(),
            AgentCliKind::ClaudeCode
        );
        assert_eq!(registry.get("cc").unwrap().kind(), AgentCliKind::ClaudeCode);
        assert!(registry.get("unknown-cli").is_none());
        assert!(registry.get("   ").is_none());
    }

    #[test]
    fn test_registry_detect_all_with_custom_paths_and_fallback() {
        let registry = ProviderRegistry::with_builtin_providers();
        let mut custom_paths = HashMap::new();
        custom_paths.insert("agy".to_string(), "/nonexistent/path/to/agy".to_string());
        custom_paths.insert("codex".to_string(), "/nonexistent/path/to/codex".to_string());
        custom_paths.insert(
            "claude-code".to_string(),
            "/nonexistent/path/to/claude".to_string(),
        );

        let statuses = registry.detect_all_providers(&custom_paths);
        assert_eq!(statuses.len(), 3);
        assert!(statuses.iter().all(|s| !s.installed));
        assert!(statuses.iter().all(|s| s.warning.is_some()));

        // When none are installed, resolve_default_provider falls back to agy
        let fallback = registry
            .resolve_default_provider_with_paths(&custom_paths)
            .unwrap();
        assert_eq!(fallback.kind(), AgentCliKind::Agy);

        // Explicit preferred provider overrides default
        let preferred = registry
            .resolve_provider(Some("claude"), &custom_paths)
            .unwrap();
        assert_eq!(preferred.kind(), AgentCliKind::ClaudeCode);
    }

    #[test]
    fn test_registry_custom_provider_registration_and_resolution() {
        let mut registry = ProviderRegistry::new();
        registry.register(Arc::new(DummyCustomProvider {
            id: "alpha".into(),
            installed: false,
        }));
        registry.register(Arc::new(DummyCustomProvider {
            id: "beta".into(),
            installed: true,
        }));

        assert_eq!(
            registry.get("alpha").unwrap().kind(),
            AgentCliKind::Custom("alpha".into())
        );
        // Should pick the first installed provider ("beta")
        let default_p = registry.resolve_default_provider().unwrap();
        assert_eq!(default_p.id(), "beta");

        let mut custom_paths = HashMap::new();
        custom_paths.insert("alpha".into(), "/custom/alpha".into());
        let statuses = registry.detect_all_providers(&custom_paths);
        assert_eq!(statuses[0].resolved_path.as_deref(), Some("/custom/alpha"));
        assert!(!statuses[0].installed);
        assert!(statuses[1].installed);

        // Re-registering same id replaces in place without duplication
        registry.register(Arc::new(DummyCustomProvider {
            id: "alpha".into(),
            installed: true,
        }));
        assert_eq!(registry.list_providers().len(), 2);
        assert_eq!(registry.resolve_default_provider().unwrap().id(), "alpha");
    }

    #[test]
    fn test_registry_builtin_capabilities_matrix_and_probe() {
        let registry = ProviderRegistry::with_builtin_providers();
        let statuses = registry.detect_all_providers(&HashMap::new());
        assert_eq!(statuses.len(), 3);
        assert_eq!(statuses[0].provider_id, "agy");
        assert_eq!(statuses[1].provider_id, "codex");
        assert_eq!(statuses[2].provider_id, "claude");

        // Verify capability matrix invariants
        assert!(statuses[0].capabilities.supports_acp);
        assert!(!statuses[1].capabilities.supports_acp);
        assert!(!statuses[2].capabilities.supports_acp);
        for st in &statuses {
            assert!(st.capabilities.supports_model_list);
            assert!(st.capabilities.supports_mcp);
            assert!(st.capabilities.supports_session_resume);
            assert!(st.capabilities.supports_images);
            assert!(st.capabilities.supports_permission_modes);
        }
    }
}
