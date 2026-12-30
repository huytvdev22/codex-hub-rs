//! Kho quản lý danh mục model (`models-catalog.json`) — luôn ưu tiên `<provider>/auto` ở đầu (`priority: 0`).

use hub_core::{
    atomic_write_private_file, DiscoveredModel, HubError, ProviderId, DEFAULT_MODEL_ID,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

const CATALOG_FILE_NAME: &str = "models-catalog.json";
pub const CODEX_CATALOG_FILE_NAME: &str = "catalog.json";
const CODEX_AUTO_COMPACT_DISABLED_LIMIT: u64 = 999_999_999;

/// Một mục model trong catalog trung tâm.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCatalogEntry {
    pub id: String,
    pub provider: ProviderId,
    pub slug: String,
    pub display_name: String,
    pub remote_model_id: Option<String>,
    pub supports_reasoning: bool,
    #[serde(default)]
    pub supported_reasoning_levels: Vec<String>,
    #[serde(default)]
    pub supported_profiles: Vec<String>,
    #[serde(default)]
    pub profile_reasoning_levels: BTreeMap<String, Vec<String>>,
    pub priority: u32,
    pub enabled: bool,
    pub reasoning_override: Option<String>,
}

const REASONING_LEVEL_ORDER: &[&str] = &["minimal", "low", "medium", "high", "xhigh"];

fn normalize_reasoning_levels_union(
    lists: impl Iterator<Item = impl AsRef<[String]>>,
) -> Vec<String> {
    let mut set = std::collections::HashSet::new();
    for list in lists {
        for lvl in list.as_ref() {
            let clean = lvl.trim().to_ascii_lowercase();
            if !clean.is_empty() {
                set.insert(clean);
            }
        }
    }
    let mut out: Vec<String> = REASONING_LEVEL_ORDER
        .iter()
        .filter(|lvl| set.remove(**lvl))
        .map(|lvl| (*lvl).to_string())
        .collect();
    let mut extra: Vec<String> = set.into_iter().collect();
    extra.sort();
    out.extend(extra);
    out
}

/// Danh sách mức độ reasoning mặc định theo từng provider (Claude có `xhigh`, M365 Copilot có `low`/`high`).
pub fn default_reasoning_levels_for(provider: ProviderId, supports_reasoning: bool) -> Vec<String> {
    if !supports_reasoning {
        return Vec::new();
    }
    match provider {
        ProviderId::Claude => vec!["low", "medium", "high", "xhigh"]
            .into_iter()
            .map(String::from)
            .collect(),
        ProviderId::M365Copilot => vec!["low", "high"].into_iter().map(String::from).collect(),
        _ => vec!["low", "medium", "high"]
            .into_iter()
            .map(String::from)
            .collect(),
    }
}

impl ModelCatalogEntry {
    pub fn effective_reasoning_levels(&self) -> Vec<String> {
        if !self.supports_reasoning {
            return Vec::new();
        }
        if !self.supported_reasoning_levels.is_empty() {
            return self.supported_reasoning_levels.clone();
        }
        default_reasoning_levels_for(self.provider, self.supports_reasoning)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogFile {
    version: u32,
    #[serde(default)]
    provider_enabled: BTreeMap<String, bool>,
    #[serde(default)]
    models: Vec<ModelCatalogEntry>,
    /// Bản đồ `"<provider>:<profile_id>" -> { "<model_id>": [reasoning_levels...] }`.
    #[serde(default)]
    profile_models: BTreeMap<String, BTreeMap<String, Vec<String>>>,
}

impl Default for CatalogFile {
    fn default() -> Self {
        let mut provider_enabled = BTreeMap::new();
        for p in ProviderId::ALL {
            provider_enabled.insert(p.as_slug().to_string(), true);
        }
        Self {
            version: 1,
            provider_enabled,
            models: vec![
                default_gemini_auto_entry(),
                default_auto_entry(ProviderId::ChatGpt, "ChatGPT Web - Auto"),
                default_auto_entry(ProviderId::Claude, "Claude Web - Auto"),
                default_auto_entry(ProviderId::AiStudio, "AI Studio - Auto"),
                default_auto_entry(ProviderId::DuckAi, "Duck.ai - Auto"),
                default_auto_entry(ProviderId::M365Copilot, "M365 Copilot - Auto"),
            ],
            profile_models: BTreeMap::new(),
        }
    }
}

pub fn default_auto_entry(provider: ProviderId, display_name: &str) -> ModelCatalogEntry {
    ModelCatalogEntry {
        id: format!("{}/auto", provider.as_slug()),
        provider,
        slug: "auto".to_string(),
        display_name: display_name.to_string(),
        remote_model_id: None,
        supports_reasoning: true,
        supported_reasoning_levels: default_reasoning_levels_for(provider, true),
        supported_profiles: Vec::new(),
        profile_reasoning_levels: BTreeMap::new(),
        priority: 0,
        enabled: true,
        reasoning_override: None,
    }
}

pub fn default_gemini_auto_entry() -> ModelCatalogEntry {
    ModelCatalogEntry {
        id: DEFAULT_MODEL_ID.to_string(),
        provider: ProviderId::Gemini,
        slug: "auto".to_string(),
        display_name: "Gemini Web - Auto".to_string(),
        remote_model_id: None,
        supports_reasoning: false,
        supported_reasoning_levels: Vec::new(),
        supported_profiles: Vec::new(),
        profile_reasoning_levels: BTreeMap::new(),
        priority: 0,
        enabled: true,
        reasoning_override: None,
    }
}

/// Quản lý `<hub_home>/models-catalog.json`.
#[derive(Debug, Clone)]
pub struct ModelCatalogStore {
    hub_home: PathBuf,
}

impl ModelCatalogStore {
    pub fn new(hub_home: impl Into<PathBuf>) -> Self {
        Self {
            hub_home: hub_home.into(),
        }
    }

    pub fn file_path(&self) -> PathBuf {
        self.hub_home.join(CATALOG_FILE_NAME)
    }

    pub fn codex_catalog_path(&self) -> PathBuf {
        self.hub_home.join(CODEX_CATALOG_FILE_NAME)
    }

    /// Dựng mảng model JSON chuẩn Codex Desktop/CLI (`{ "models": [...] }`) từ các model đang bật.
    pub fn build_codex_catalog_entries(&self) -> Result<Vec<serde_json::Value>, HubError> {
        let enabled = self.list_enabled_models()?;
        Ok(enabled.iter().map(entry_to_codex_catalog_json).collect())
    }

    /// Ghi đồng bộ `<hub_home>/catalog.json` (atomic `0600`) khi nội dung thay đổi.
    pub fn sync_codex_catalog_file(&self) -> Result<Vec<serde_json::Value>, HubError> {
        let entries = self.build_codex_catalog_entries()?;
        let payload = serde_json::json!({ "models": entries });
        let bytes = serde_json::to_vec_pretty(&payload)
            .map_err(|e| HubError::Internal(format!("Serialize catalog.json lỗi: {e}")))?;
        let path = self.codex_catalog_path();
        let unchanged = fs::read(&path).map(|old| old == bytes).unwrap_or(false);
        if !unchanged {
            atomic_write_private_file(&path, &bytes)?;
        }
        Ok(entries)
    }

    pub fn list_models(&self) -> Result<Vec<ModelCatalogEntry>, HubError> {
        let mut file = self.load_or_default()?;
        sort_catalog_models(&mut file.models);
        Ok(file.models)
    }

    pub fn list_enabled_models(&self) -> Result<Vec<ModelCatalogEntry>, HubError> {
        let file = self.load_or_default()?;
        let mut active: Vec<ModelCatalogEntry> = file
            .models
            .into_iter()
            .filter(|m| {
                let prov_on = file
                    .provider_enabled
                    .get(m.provider.as_slug())
                    .copied()
                    .unwrap_or(true);
                prov_on && m.enabled
            })
            .collect();
        sort_catalog_models(&mut active);
        Ok(active)
    }

    pub fn is_provider_enabled(&self, provider: ProviderId) -> Result<bool, HubError> {
        let file = self.load_or_default()?;
        Ok(file
            .provider_enabled
            .get(provider.as_slug())
            .copied()
            .unwrap_or(true))
    }

    /// Trả về trạng thái bật/tắt của toàn bộ `ProviderId::ALL` (mặc định `true` nếu chưa ghi).
    pub fn list_provider_enabled(&self) -> Result<BTreeMap<String, bool>, HubError> {
        let file = self.load_or_default()?;
        let mut out = BTreeMap::new();
        for p in ProviderId::ALL {
            let slug = p.as_slug();
            out.insert(
                slug.to_string(),
                file.provider_enabled.get(slug).copied().unwrap_or(true),
            );
        }
        Ok(out)
    }

    pub fn get_model(&self, model_id: &str) -> Result<Option<ModelCatalogEntry>, HubError> {
        let target = model_id.trim().to_ascii_lowercase();
        let file = self.load_or_default()?;
        Ok(file
            .models
            .into_iter()
            .find(|m| m.id.to_ascii_lowercase() == target))
    }

    /// Cập nhật danh sách model khám phá được cho 1 provider (giữ override nếu cùng ID).
    pub fn replace_provider_models(
        &self,
        provider: ProviderId,
        discovered: &[DiscoveredModel],
    ) -> Result<Vec<ModelCatalogEntry>, HubError> {
        let mut file = self.load_or_default()?;
        let old_map: BTreeMap<String, ModelCatalogEntry> = file
            .models
            .iter()
            .filter(|m| m.provider == provider)
            .map(|m| (m.id.clone(), m.clone()))
            .collect();

        file.models.retain(|m| m.provider != provider);

        let mut added = Vec::new();
        for d in discovered {
            let id = format!("{}/{}", provider.as_slug(), d.slug);
            let prev = old_map.get(&id);
            let levels = if !d.supports_reasoning {
                Vec::new()
            } else if !d.supported_reasoning_levels.is_empty() {
                normalize_reasoning_levels_union(std::iter::once(&d.supported_reasoning_levels))
            } else {
                default_reasoning_levels_for(provider, true)
            };
            added.push(ModelCatalogEntry {
                id,
                provider,
                slug: d.slug.clone(),
                display_name: d.display_name.clone(),
                remote_model_id: d.remote_model_id.clone(),
                supports_reasoning: d.supports_reasoning,
                supported_reasoning_levels: levels,
                supported_profiles: Vec::new(),
                profile_reasoning_levels: BTreeMap::new(),
                priority: if d.slug == "auto" {
                    0
                } else {
                    d.priority.max(1)
                },
                enabled: prev.map(|p| p.enabled).unwrap_or(true),
                reasoning_override: prev.and_then(|p| p.reasoning_override.clone()),
            });
        }

        if provider == ProviderId::Gemini && !added.iter().any(|m| m.slug == "auto") {
            added.insert(0, default_gemini_auto_entry());
        }

        file.models.extend(added);
        sort_catalog_models(&mut file.models);
        file.provider_enabled
            .entry(provider.as_slug().to_string())
            .or_insert(true);
        self.save(&file)?;
        let _ = self.sync_codex_catalog_file();
        Ok(file.models)
    }

    /// Cập nhật danh mục model theo từng profile và hợp nhất (union) cho `provider`.
    /// - `replace_all_profiles = true`: xóa bản đồ cũ của provider trước khi ghi `per_profile`.
    /// - `replace_all_profiles = false`: chỉ cập nhật các profile có mặt trong `per_profile`, giữ nguyên profile khác.
    pub fn replace_provider_models_by_profiles(
        &self,
        provider: ProviderId,
        per_profile: &[(String, Vec<DiscoveredModel>)],
        replace_all_profiles: bool,
    ) -> Result<Vec<ModelCatalogEntry>, HubError> {
        let mut file = self.load_or_default()?;
        let old_map: BTreeMap<String, ModelCatalogEntry> = file
            .models
            .iter()
            .filter(|m| m.provider == provider)
            .map(|m| (m.id.clone(), m.clone()))
            .collect();

        let prefix = format!("{}:", provider.as_slug());
        if replace_all_profiles {
            file.profile_models.retain(|k, _| !k.starts_with(&prefix));
        }

        let mut meta_map: BTreeMap<String, DiscoveredModel> = BTreeMap::new();
        for (raw_pid, models) in per_profile {
            let pid = raw_pid.trim().to_ascii_lowercase();
            if pid.is_empty() {
                continue;
            }
            let mut profile_entry: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for d in models {
                let id = format!("{}/{}", provider.as_slug(), d.slug);
                let levels = if !d.supports_reasoning {
                    Vec::new()
                } else if !d.supported_reasoning_levels.is_empty() {
                    normalize_reasoning_levels_union(std::iter::once(&d.supported_reasoning_levels))
                } else {
                    default_reasoning_levels_for(provider, true)
                };
                profile_entry.insert(id.clone(), levels);
                meta_map
                    .entry(id)
                    .and_modify(|existing| {
                        if d.priority < existing.priority {
                            existing.priority = d.priority;
                        }
                        if existing.remote_model_id.is_none() && d.remote_model_id.is_some() {
                            existing.remote_model_id = d.remote_model_id.clone();
                        }
                    })
                    .or_insert_with(|| d.clone());
            }
            if provider == ProviderId::Gemini {
                profile_entry
                    .entry(DEFAULT_MODEL_ID.to_string())
                    .or_default();
            }
            file.profile_models
                .insert(format!("{prefix}{pid}"), profile_entry);
        }

        // Hợp nhất union từ mọi profile đã ghi nhận cho provider.
        let mut union_profiles: BTreeMap<String, BTreeMap<String, Vec<String>>> = BTreeMap::new();
        for (k, model_map) in &file.profile_models {
            let Some(pid) = k.strip_prefix(&prefix) else {
                continue;
            };
            for (model_id, levels) in model_map {
                union_profiles
                    .entry(model_id.clone())
                    .or_default()
                    .insert(pid.to_string(), levels.clone());
            }
        }

        file.models.retain(|m| m.provider != provider);

        let mut added = Vec::new();
        for (id, profile_levels_map) in union_profiles {
            let prev = old_map.get(&id);
            let meta = meta_map.get(&id);
            let slug = id
                .strip_prefix(&format!("{}/", provider.as_slug()))
                .unwrap_or(&id)
                .to_string();
            let supported_profiles: Vec<String> = profile_levels_map.keys().cloned().collect();
            let merged_levels = normalize_reasoning_levels_union(profile_levels_map.values());
            let supports_reasoning = !merged_levels.is_empty();
            let display_name = meta
                .map(|d| d.display_name.clone())
                .or_else(|| prev.map(|p| p.display_name.clone()))
                .unwrap_or_else(|| format!("{} - {slug}", provider.as_slug()));
            let remote_model_id = meta
                .and_then(|d| d.remote_model_id.clone())
                .or_else(|| prev.and_then(|p| p.remote_model_id.clone()));
            let priority = if slug == "auto" {
                0
            } else {
                meta.map(|d| d.priority.max(1))
                    .or_else(|| prev.map(|p| p.priority.max(1)))
                    .unwrap_or(10)
            };
            added.push(ModelCatalogEntry {
                id,
                provider,
                slug,
                display_name,
                remote_model_id,
                supports_reasoning,
                supported_reasoning_levels: merged_levels,
                supported_profiles,
                profile_reasoning_levels: profile_levels_map,
                priority,
                enabled: prev.map(|p| p.enabled).unwrap_or(true),
                reasoning_override: prev.and_then(|p| p.reasoning_override.clone()),
            });
        }

        if provider == ProviderId::Gemini && !added.iter().any(|m| m.slug == "auto") {
            added.insert(0, default_gemini_auto_entry());
        }

        file.models.extend(added);
        sort_catalog_models(&mut file.models);
        file.provider_enabled
            .entry(provider.as_slug().to_string())
            .or_insert(true);
        self.save(&file)?;
        let _ = self.sync_codex_catalog_file();
        Ok(file.models)
    }

    /// Trả về tập profile ưu tiên hỗ trợ `(provider, model_slug, required_effort)`.
    /// Trả `None` nếu là `auto` hoặc chưa từng quét profile nào cho `provider`.
    pub fn preferred_profiles_for_model(
        &self,
        provider: ProviderId,
        model_slug: &str,
        required_effort: Option<&str>,
    ) -> Option<std::collections::HashSet<String>> {
        let slug = model_slug.trim().to_ascii_lowercase();
        if slug.is_empty() || slug == "auto" {
            return None;
        }
        let file = self.load_or_default().ok()?;
        let prefix = format!("{}:", provider.as_slug());
        let has_scanned_any = file.profile_models.keys().any(|k| k.starts_with(&prefix));
        if !has_scanned_any {
            return None;
        }
        let model_id = format!("{}/{}", provider.as_slug(), slug);
        let req_eff = required_effort
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());

        let mut model_matches = std::collections::HashSet::new();
        let mut effort_matches = std::collections::HashSet::new();

        for (k, model_map) in &file.profile_models {
            let Some(pid) = k.strip_prefix(&prefix) else {
                continue;
            };
            if let Some(levels) = model_map.get(&model_id) {
                model_matches.insert(pid.to_string());
                if let Some(ref eff) = req_eff {
                    if levels.iter().any(|l| l.eq_ignore_ascii_case(eff)) {
                        effort_matches.insert(pid.to_string());
                    }
                }
            }
        }

        if !effort_matches.is_empty() {
            Some(effort_matches)
        } else if !model_matches.is_empty() {
            Some(model_matches)
        } else {
            None
        }
    }

    pub fn set_model_override(
        &self,
        model_id: &str,
        enabled: Option<bool>,
        reasoning_override: Option<Option<String>>,
    ) -> Result<ModelCatalogEntry, HubError> {
        let mut file = self.load_or_default()?;
        let target = model_id.trim().to_ascii_lowercase();
        let entry = file
            .models
            .iter_mut()
            .find(|m| m.id.to_ascii_lowercase() == target)
            .ok_or_else(|| {
                HubError::InvalidRequest(format!("Không tìm thấy model '{model_id}'"))
            })?;
        if let Some(en) = enabled {
            entry.enabled = en;
        }
        if let Some(ro) = reasoning_override {
            entry.reasoning_override = ro;
        }
        let cloned = entry.clone();
        self.save(&file)?;
        let _ = self.sync_codex_catalog_file();
        Ok(cloned)
    }

    pub fn set_provider_enabled(
        &self,
        provider: ProviderId,
        enabled: bool,
    ) -> Result<(), HubError> {
        let mut file = self.load_or_default()?;
        file.provider_enabled
            .insert(provider.as_slug().to_string(), enabled);
        self.save(&file)?;
        let _ = self.sync_codex_catalog_file();
        Ok(())
    }

    pub fn reset_defaults(&self) -> Result<Vec<ModelCatalogEntry>, HubError> {
        let default = CatalogFile::default();
        self.save(&default)?;
        let _ = self.sync_codex_catalog_file();
        Ok(default.models)
    }

    /// Gỡ bỏ toàn bộ metadata model/reasoning của 1 profile khi xóa tài khoản.
    pub fn remove_profile(&self, provider: ProviderId, profile_id: &str) -> Result<bool, HubError> {
        let mut file = self.load_or_default()?;
        let pid_lower = profile_id.trim().to_ascii_lowercase();
        let target_key = format!("{}:{pid_lower}", provider.as_slug());
        let mut changed = false;

        let keys_to_remove: Vec<String> = file
            .profile_models
            .keys()
            .filter(|k| k.eq_ignore_ascii_case(&target_key))
            .cloned()
            .collect();
        for key in keys_to_remove {
            file.profile_models.remove(&key);
            changed = true;
        }

        for entry in &mut file.models {
            if entry.provider != provider {
                continue;
            }
            let prev_len = entry.supported_profiles.len();
            entry
                .supported_profiles
                .retain(|p| !p.trim().eq_ignore_ascii_case(&pid_lower));
            if entry.supported_profiles.len() != prev_len {
                changed = true;
            }

            let level_keys: Vec<String> = entry
                .profile_reasoning_levels
                .keys()
                .filter(|k| k.trim().eq_ignore_ascii_case(&pid_lower))
                .cloned()
                .collect();
            if !level_keys.is_empty() {
                for lk in level_keys {
                    entry.profile_reasoning_levels.remove(&lk);
                }
                if !entry.profile_reasoning_levels.is_empty() {
                    let next_levels =
                        normalize_reasoning_levels_union(entry.profile_reasoning_levels.values());
                    entry.supports_reasoning = !next_levels.is_empty();
                    entry.supported_reasoning_levels = next_levels;
                }
                changed = true;
            }
        }

        if changed {
            self.save(&file)?;
            let _ = self.sync_codex_catalog_file();
        }
        Ok(changed)
    }

    fn load_or_default(&self) -> Result<CatalogFile, HubError> {
        let path = self.file_path();
        if !path.exists() {
            return Ok(CatalogFile::default());
        }
        let raw = fs::read_to_string(&path)?;
        let mut file: CatalogFile = serde_json::from_str(&raw).map_err(|e| {
            HubError::InvalidRequest(format!("models-catalog.json không hợp lệ: {e}"))
        })?;
        if file.models.is_empty() {
            file.models.push(default_gemini_auto_entry());
        }
        Ok(file)
    }

    fn save(&self, file: &CatalogFile) -> Result<(), HubError> {
        let bytes = serde_json::to_vec_pretty(file)
            .map_err(|e| HubError::Internal(format!("Serialize models-catalog.json lỗi: {e}")))?;
        atomic_write_private_file(&self.file_path(), &bytes)
    }
}

fn entry_to_codex_catalog_json(m: &ModelCatalogEntry) -> serde_json::Value {
    let default_level = m.reasoning_override.clone().unwrap_or_else(|| {
        if m.supports_reasoning {
            "medium"
        } else {
            "low"
        }
        .to_string()
    });
    let effective_levels = m.effective_reasoning_levels();
    let supported_levels = if !effective_levels.is_empty() {
        let items: Vec<serde_json::Value> = effective_levels
            .iter()
            .map(|lvl| {
                let desc = match lvl.as_str() {
                    "low" => "Quick",
                    "medium" => "Balanced",
                    "high" => "Deeper",
                    "xhigh" => "Maximum",
                    _ => "Custom",
                };
                serde_json::json!({ "effort": lvl, "description": desc })
            })
            .collect();
        serde_json::Value::Array(items)
    } else {
        serde_json::json!([
            { "effort": "low", "description": "Quick" },
            { "effort": "medium", "description": "Balanced" }
        ])
    };
    serde_json::json!({
        "base_instructions": "You are Codex, a coding assistant. Answer the user's questions and help them solve tasks.",
        "shell_type": "unified_exec",
        "visibility": "list",
        "supported_in_api": true,
        "priority": m.priority,
        "additional_speed_tiers": [],
        "service_tiers": [],
        "available_access_programs": { "cyber": ["standard"] },
        "availability_nux": null,
        "upgrade": null,
        "model_messages": null,
        "include_skills_usage_instructions": false,
        "include_plugin_usage_instructions": false,
        "include_apps_usage_instructions": false,
        "default_reasoning_summary": "none",
        "support_verbosity": true,
        "default_verbosity": "low",
        "apply_patch_tool_type": "freeform",
        "web_search_tool_type": "text_and_image",
        "truncation_policy": { "mode": "tokens", "limit": 10000 },
        "supports_image_detail_original": true,
        "supports_search_tool": true,
        "supports_experimental_context": false,
        "use_responses_lite": true,
        "supports_reasoning_effort_updates": true,
        "node_repl_auto_review_required": false,
        "node_repl_disabled": false,
        "tool_mode": null,
        "experimental_supported_tools": [],
        "default_service_tier": null,
        "slug": m.id,
        "display_name": m.display_name,
        "description": format!("{} via Codex Hub", m.display_name),
        "input_modalities": ["text", "image"],
        "multi_agent_version": "v1",
        "default_reasoning_level": default_level,
        "supported_reasoning_levels": supported_levels,
        "context_window": 1_000_000,
        "max_context_window": 1_000_000,
        "effective_context_window_percent": 90,
        "auto_compact_token_limit": CODEX_AUTO_COMPACT_DISABLED_LIMIT
    })
}

fn sort_catalog_models(models: &mut [ModelCatalogEntry]) {
    models.sort_by(|a, b| {
        let a_gem_auto = u8::from(a.id != DEFAULT_MODEL_ID);
        let b_gem_auto = u8::from(b.id != DEFAULT_MODEL_ID);
        let a_auto = u8::from(a.slug != "auto");
        let b_auto = u8::from(b.slug != "auto");
        a_gem_auto
            .cmp(&b_gem_auto)
            .then_with(|| a_auto.cmp(&b_auto))
            .then_with(|| a.priority.cmp(&b.priority))
            .then_with(|| a.id.cmp(&b.id))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn persists_and_resets_provider_enabled_map() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-cat-{}", Uuid::new_v4()));
        let store = ModelCatalogStore::new(&tmp);

        let initial = store.list_provider_enabled().expect("initial map");
        assert_eq!(initial.len(), ProviderId::ALL.len());
        assert_eq!(initial.get("chatgpt"), Some(&true));

        store
            .set_provider_enabled(ProviderId::ChatGpt, false)
            .expect("disable chatgpt");
        let after = store.list_provider_enabled().expect("after disable");
        assert_eq!(after.get("chatgpt"), Some(&false));
        assert_eq!(after.get("gemini"), Some(&true));
        assert!(!store
            .list_enabled_models()
            .expect("enabled models")
            .iter()
            .any(|m| m.provider == ProviderId::ChatGpt));

        store.reset_defaults().expect("reset");
        let reset = store.list_provider_enabled().expect("after reset");
        assert_eq!(reset.get("chatgpt"), Some(&true));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn writes_codex_catalog_json_only_with_enabled_models() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-codex-cat-{}", Uuid::new_v4()));
        let store = ModelCatalogStore::new(&tmp);

        let entries = store.sync_codex_catalog_file().expect("sync catalog");
        assert!(entries.iter().any(|e| e["slug"] == "gemini/auto"));
        assert!(entries.iter().any(|e| e["slug"] == "m365-copilot/auto"));

        let raw = fs::read_to_string(store.codex_catalog_path()).expect("read catalog.json");
        let parsed: serde_json::Value = serde_json::from_str(&raw).expect("parse catalog.json");
        assert_eq!(
            parsed["models"].as_array().map(|a| a.len()),
            Some(entries.len())
        );

        store
            .set_provider_enabled(ProviderId::M365Copilot, false)
            .expect("disable m365");
        let raw_after = fs::read_to_string(store.codex_catalog_path()).expect("re-read");
        let parsed_after: serde_json::Value = serde_json::from_str(&raw_after).expect("parse");
        let slugs: Vec<&str> = parsed_after["models"]
            .as_array()
            .expect("models arr")
            .iter()
            .filter_map(|v| v["slug"].as_str())
            .collect();
        assert!(!slugs.contains(&"m365-copilot/auto"));
        assert!(slugs.contains(&"gemini/auto"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn exposes_accurate_reasoning_levels_per_provider() {
        let gem_auto = default_gemini_auto_entry();
        assert!(gem_auto.effective_reasoning_levels().is_empty());

        let gem_helium = ModelCatalogEntry {
            id: "gemini/helium".to_string(),
            provider: ProviderId::Gemini,
            slug: "helium".to_string(),
            display_name: "Gemini Web - Helium".to_string(),
            remote_model_id: None,
            supports_reasoning: true,
            supported_reasoning_levels: Vec::new(),
            supported_profiles: Vec::new(),
            profile_reasoning_levels: BTreeMap::new(),
            priority: 1,
            enabled: true,
            reasoning_override: None,
        };
        assert_eq!(
            gem_helium.effective_reasoning_levels(),
            vec!["low", "medium", "high"]
        );

        let claude = default_auto_entry(ProviderId::Claude, "Claude Web - Auto");
        assert_eq!(
            claude.effective_reasoning_levels(),
            vec!["low", "medium", "high", "xhigh"]
        );

        let m365 = default_auto_entry(ProviderId::M365Copilot, "M365 Copilot - Auto");
        assert_eq!(m365.effective_reasoning_levels(), vec!["low", "high"]);
    }

    #[test]
    fn merges_per_profile_models_and_filters_by_model_and_effort() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-multi-cat-{}", Uuid::new_v4()));
        let store = ModelCatalogStore::new(&tmp);

        let p25 = vec![
            DiscoveredModel {
                provider: ProviderId::Gemini,
                slug: "auto".into(),
                remote_model_id: None,
                display_name: "Gemini Web - Auto".into(),
                supports_reasoning: false,
                supported_reasoning_levels: vec![],
                priority: 0,
            },
            DiscoveredModel {
                provider: ProviderId::Gemini,
                slug: "helium".into(),
                remote_model_id: Some("helium".into()),
                display_name: "Gemini Web - Helium".into(),
                supports_reasoning: false,
                supported_reasoning_levels: vec![],
                priority: 1,
            },
        ];
        let p26 = vec![
            DiscoveredModel {
                provider: ProviderId::Gemini,
                slug: "auto".into(),
                remote_model_id: Some("auto".into()),
                display_name: "Gemini Web - Auto".into(),
                supports_reasoning: false,
                supported_reasoning_levels: vec![],
                priority: 0,
            },
            DiscoveredModel {
                provider: ProviderId::Gemini,
                slug: "helium".into(),
                remote_model_id: Some("helium".into()),
                display_name: "Gemini Web - Helium".into(),
                supports_reasoning: true,
                supported_reasoning_levels: vec!["low".into(), "medium".into(), "high".into()],
                priority: 1,
            },
            DiscoveredModel {
                provider: ProviderId::Gemini,
                slug: "neon".into(),
                remote_model_id: Some("neon".into()),
                display_name: "Gemini Web - Neon".into(),
                supports_reasoning: true,
                supported_reasoning_levels: vec!["low".into(), "high".into()],
                priority: 2,
            },
        ];

        store
            .replace_provider_models_by_profiles(
                ProviderId::Gemini,
                &[("huytvdev25".into(), p25), ("huytvdev26".into(), p26)],
                true,
            )
            .expect("merge");

        let helium = store
            .get_model("gemini/helium")
            .expect("get helium")
            .expect("exists");
        assert!(helium.supports_reasoning);
        assert_eq!(
            helium.supported_reasoning_levels,
            vec!["low", "medium", "high"]
        );
        assert_eq!(helium.supported_profiles, vec!["huytvdev25", "huytvdev26"]);

        let pref_high = store
            .preferred_profiles_for_model(ProviderId::Gemini, "helium", Some("high"))
            .expect("pref high");
        assert!(pref_high.contains("huytvdev26"));
        assert!(!pref_high.contains("huytvdev25"));

        let pref_neon = store
            .preferred_profiles_for_model(ProviderId::Gemini, "neon", None)
            .expect("pref neon");
        assert_eq!(pref_neon.len(), 1);
        assert!(pref_neon.contains("huytvdev26"));

        assert!(store
            .remove_profile(ProviderId::Gemini, "huytvdev26")
            .expect("remove p26"));
        let helium_after = store
            .get_model("gemini/helium")
            .expect("get helium")
            .expect("exists");
        assert_eq!(helium_after.supported_profiles, vec!["huytvdev25"]);
        assert!(!helium_after
            .profile_reasoning_levels
            .contains_key("huytvdev26"));
        assert!(helium_after.supported_reasoning_levels.is_empty());
        assert!(!helium_after.supports_reasoning);

        let _ = fs::remove_dir_all(&tmp);
    }
}
