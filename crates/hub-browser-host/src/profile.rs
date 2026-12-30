//! Quản lý đa profile cô lập tại `~/.codex-hub/profiles/<provider>/<profile_id>/`.

use hub_core::{atomic_write_private_file, ensure_private_dir, HubError, ProviderId};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Trạng thái đăng nhập đã biết của profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProfileAuthStatus {
    #[default]
    Unknown,
    SignedIn,
    SignedOut,
}

/// Chu kỳ nhắc làm mới phiên đăng nhập định kỳ (48 giờ).
pub const SESSION_REFRESH_INTERVAL_MS: u64 = 48 * 3_600 * 1_000;

/// Metadata lưu tại `<hub_home>/profiles/<provider>/<profile_id>/meta.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileMeta {
    pub id: String,
    pub provider: ProviderId,
    pub display_name: String,
    pub disabled: bool,
    pub auth_status: ProfileAuthStatus,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    pub last_used_at_ms: Option<u64>,
    #[serde(default)]
    pub session_refresh_reminder_at_ms: Option<u64>,
    #[serde(default)]
    pub prefer_headed: bool,
    #[serde(default)]
    pub disable_image_generation: bool,
}

impl ProfileMeta {
    pub fn is_session_refresh_due(&self, now_ms: u64) -> bool {
        !self.disabled
            && self
                .session_refresh_reminder_at_ms
                .is_some_and(|ts| now_ms >= ts)
    }
}

/// URL đăng nhập mặc định cho từng Web AI provider.
pub fn default_login_url(provider: ProviderId) -> &'static str {
    match provider {
        ProviderId::Gemini => "https://gemini.google.com/app",
        ProviderId::ChatGpt => "https://chatgpt.com/",
        ProviderId::Claude => "https://claude.ai/new",
        ProviderId::AiStudio => "https://aistudio.google.com/",
        ProviderId::DuckAi => "https://duck.ai/",
        ProviderId::M365Copilot => "https://m365.cloud.microsoft/chat",
    }
}

/// Kiểm tra tính hợp lệ của `profile_id` (chỉ `[a-z0-9_-]`, độ dài `1..=48`, chống path traversal).
pub fn validate_profile_id(raw: &str) -> Result<String, HubError> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() || trimmed.len() > 48 {
        return Err(HubError::InvalidRequest(
            "profile_id phải có độ dài từ 1 đến 48 ký tự".to_string(),
        ));
    }
    if trimmed.contains("..")
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
    {
        return Err(HubError::InvalidRequest(
            "profile_id chỉ được chứa chữ thường a-z, số 0-9, '-' hoặc '_'".to_string(),
        ));
    }
    Ok(trimmed)
}

/// Kho quản lý hồ sơ trình duyệt cô lập theo từng `(provider, profile_id)`.
#[derive(Debug, Clone)]
pub struct ProfileStore {
    hub_home: PathBuf,
}

impl ProfileStore {
    pub fn new(hub_home: impl Into<PathBuf>) -> Self {
        Self {
            hub_home: hub_home.into(),
        }
    }

    pub fn hub_home(&self) -> &Path {
        &self.hub_home
    }

    pub fn profiles_root(&self) -> PathBuf {
        self.hub_home.join("profiles")
    }

    pub fn profile_dir(&self, provider: ProviderId, profile_id: &str) -> Result<PathBuf, HubError> {
        let valid_id = validate_profile_id(profile_id)?;
        Ok(self.profiles_root().join(provider.as_slug()).join(valid_id))
    }

    pub fn meta_path(&self, provider: ProviderId, profile_id: &str) -> Result<PathBuf, HubError> {
        Ok(self.profile_dir(provider, profile_id)?.join("meta.json"))
    }

    pub fn user_data_dir(
        &self,
        provider: ProviderId,
        profile_id: &str,
    ) -> Result<PathBuf, HubError> {
        Ok(self.profile_dir(provider, profile_id)?.join("user-data"))
    }

    /// Tạo profile mới. Trả về lỗi nếu `profile_id` đã tồn tại.
    pub fn create_profile(
        &self,
        provider: ProviderId,
        profile_id: &str,
        display_name: Option<&str>,
    ) -> Result<ProfileMeta, HubError> {
        let valid_id = validate_profile_id(profile_id)?;
        let dir = self.profile_dir(provider, &valid_id)?;
        let meta_path = dir.join("meta.json");
        if meta_path.exists() {
            return Err(HubError::InvalidRequest(format!(
                "Profile '{valid_id}' của {provider} đã tồn tại"
            )));
        }

        ensure_private_dir(&dir)?;
        ensure_private_dir(&dir.join("user-data"))?;

        let now = unix_now_ms();
        let name = display_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| valid_id.clone());

        let meta = ProfileMeta {
            id: valid_id,
            provider,
            display_name: name,
            disabled: false,
            auth_status: ProfileAuthStatus::Unknown,
            created_at_ms: now,
            updated_at_ms: now,
            last_used_at_ms: None,
            session_refresh_reminder_at_ms: None,
            prefer_headed: false,
            disable_image_generation: false,
        };
        self.save_meta(&meta_path, &meta)?;
        Ok(meta)
    }

    /// Đảm bảo profile tồn tại; nếu chưa có thì tự khởi tạo mới.
    pub fn ensure_profile(
        &self,
        provider: ProviderId,
        profile_id: &str,
        display_name: Option<&str>,
    ) -> Result<ProfileMeta, HubError> {
        let valid_id = validate_profile_id(profile_id)?;
        if let Some(existing) = self.get_profile(provider, &valid_id)? {
            ensure_private_dir(&self.user_data_dir(provider, &valid_id)?)?;
            return Ok(existing);
        }
        self.create_profile(provider, &valid_id, display_name)
    }

    pub fn get_profile(
        &self,
        provider: ProviderId,
        profile_id: &str,
    ) -> Result<Option<ProfileMeta>, HubError> {
        let path = self.meta_path(provider, profile_id)?;
        if !path.exists() {
            return Ok(None);
        }
        let raw = fs::read_to_string(&path)?;
        let meta: ProfileMeta = serde_json::from_str(&raw).map_err(|e| {
            HubError::InvalidRequest(format!("meta.json của profile không hợp lệ: {e}"))
        })?;
        Ok(Some(meta))
    }

    /// Liệt kê toàn bộ profile (hoặc lọc theo `provider`).
    pub fn list_profiles(
        &self,
        provider: Option<ProviderId>,
    ) -> Result<Vec<ProfileMeta>, HubError> {
        let root = self.profiles_root();
        if !root.exists() {
            return Ok(Vec::new());
        }

        let providers: Vec<ProviderId> = match provider {
            Some(p) => vec![p],
            None => ProviderId::ALL.to_vec(),
        };

        let mut results = Vec::new();
        for p in providers {
            let p_dir = root.join(p.as_slug());
            if !p_dir.is_dir() {
                continue;
            }
            for entry in fs::read_dir(&p_dir)? {
                let entry = entry?;
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let meta_path = path.join("meta.json");
                if !meta_path.is_file() {
                    continue;
                }
                if let Ok(raw) = fs::read_to_string(&meta_path) {
                    if let Ok(meta) = serde_json::from_str::<ProfileMeta>(&raw) {
                        results.push(meta);
                    }
                }
            }
        }

        results.sort_by(|a, b| {
            a.provider
                .as_slug()
                .cmp(b.provider.as_slug())
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(results)
    }

    /// Tạm dừng (ngủ đông) hoặc kích hoạt lại profile mà không xóa `user-data/`.
    pub fn set_paused(
        &self,
        provider: ProviderId,
        profile_id: &str,
        paused: bool,
    ) -> Result<ProfileMeta, HubError> {
        self.update_meta(provider, profile_id, |meta| {
            meta.disabled = paused;
            meta.updated_at_ms = unix_now_ms();
        })
    }

    pub fn set_auth_status(
        &self,
        provider: ProviderId,
        profile_id: &str,
        status: ProfileAuthStatus,
    ) -> Result<ProfileMeta, HubError> {
        let now = unix_now_ms();
        self.update_meta(provider, profile_id, |meta| {
            meta.auth_status = status;
            meta.updated_at_ms = now;
            if status == ProfileAuthStatus::SignedIn {
                meta.session_refresh_reminder_at_ms =
                    Some(now.saturating_add(SESSION_REFRESH_INTERVAL_MS));
            }
        })
    }

    /// Gia hạn nhắc làm mới phiên đăng nhập thêm 48 giờ kể từ hiện tại.
    pub fn snooze_session_refresh_reminder(
        &self,
        provider: ProviderId,
        profile_id: &str,
    ) -> Result<ProfileMeta, HubError> {
        let now = unix_now_ms();
        self.update_meta(provider, profile_id, |meta| {
            meta.session_refresh_reminder_at_ms =
                Some(now.saturating_add(SESSION_REFRESH_INTERVAL_MS));
            meta.updated_at_ms = now;
        })
    }

    /// Lưu tùy chọn ưu tiên chạy cửa sổ thật (`Headed`) cho profile để các turn sau không tự hạ xuống `HeadlessNew`.
    pub fn set_prefer_headed(
        &self,
        provider: ProviderId,
        profile_id: &str,
        prefer_headed: bool,
    ) -> Result<ProfileMeta, HubError> {
        let now = unix_now_ms();
        self.update_meta(provider, profile_id, |meta| {
            meta.prefer_headed = prefer_headed;
            meta.updated_at_ms = now;
        })
    }

    /// Lưu tùy chọn tắt tạo ảnh cho riêng profile (vd tài khoản Free bị giới hạn `1344×756`).
    pub fn set_image_generation_disabled(
        &self,
        provider: ProviderId,
        profile_id: &str,
        disabled: bool,
    ) -> Result<ProfileMeta, HubError> {
        let now = unix_now_ms();
        self.update_meta(provider, profile_id, |meta| {
            meta.disable_image_generation = disabled;
            meta.updated_at_ms = now;
        })
    }

    /// Đặt lại `prefer_headed = false` cho toàn bộ profile đang bật cờ Headed.
    pub fn clear_all_prefer_headed(&self) -> Result<usize, HubError> {
        let mut count = 0usize;
        for profile in self.list_profiles(None)? {
            if profile.prefer_headed {
                self.set_prefer_headed(profile.provider, &profile.id, false)?;
                count += 1;
            }
        }
        Ok(count)
    }

    pub fn touch_last_used(
        &self,
        provider: ProviderId,
        profile_id: &str,
    ) -> Result<ProfileMeta, HubError> {
        let now = unix_now_ms();
        self.update_meta(provider, profile_id, |meta| {
            meta.last_used_at_ms = Some(now);
            meta.updated_at_ms = now;
        })
    }

    /// Xóa sạch thư mục profile (bao gồm cả `meta.json` và `user-data/`).
    pub fn delete_profile(&self, provider: ProviderId, profile_id: &str) -> Result<bool, HubError> {
        let dir = self.profile_dir(provider, profile_id)?;
        if !dir.exists() {
            return Ok(false);
        }
        fs::remove_dir_all(&dir)?;
        Ok(true)
    }

    fn update_meta<F: FnOnce(&mut ProfileMeta)>(
        &self,
        provider: ProviderId,
        profile_id: &str,
        mutate: F,
    ) -> Result<ProfileMeta, HubError> {
        let valid_id = validate_profile_id(profile_id)?;
        let path = self.meta_path(provider, &valid_id)?;
        let mut meta = self.get_profile(provider, &valid_id)?.ok_or_else(|| {
            HubError::InvalidRequest(format!(
                "Không tìm thấy profile '{valid_id}' của {provider}"
            ))
        })?;
        mutate(&mut meta);
        self.save_meta(&path, &meta)?;
        Ok(meta)
    }

    fn save_meta(&self, path: &Path, meta: &ProfileMeta) -> Result<(), HubError> {
        let bytes = serde_json::to_vec_pretty(meta)
            .map_err(|e| HubError::Internal(format!("Không serialize được meta.json: {e}")))?;
        atomic_write_private_file(path, &bytes)
    }
}

pub(crate) fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn validates_profile_id_against_traversal() {
        assert_eq!(
            validate_profile_id("Main_01-a").expect("valid"),
            "main_01-a"
        );
        assert!(validate_profile_id("").is_err());
        assert!(validate_profile_id("../etc").is_err());
        assert!(validate_profile_id("a/b").is_err());
        assert!(validate_profile_id("hello world").is_err());
    }

    #[test]
    fn manages_full_profile_lifecycle_with_private_permissions() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-prof-test-{}", Uuid::new_v4()));
        let store = ProfileStore::new(&tmp);

        let created = store
            .create_profile(ProviderId::Gemini, "main", Some("Tài khoản chính"))
            .expect("create");
        assert_eq!(created.display_name, "Tài khoản chính");
        assert!(!created.disabled);
        assert!(store
            .user_data_dir(ProviderId::Gemini, "main")
            .unwrap()
            .is_dir());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let meta_mode = fs::metadata(store.meta_path(ProviderId::Gemini, "main").unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(meta_mode, 0o600);
        }

        let paused = store
            .set_paused(ProviderId::Gemini, "main", true)
            .expect("pause");
        assert!(paused.disabled);

        let listed = store.list_profiles(Some(ProviderId::Gemini)).expect("list");
        assert_eq!(listed.len(), 1);
        assert!(listed[0].disabled);

        let resumed = store
            .set_paused(ProviderId::Gemini, "main", false)
            .expect("resume");
        assert!(!resumed.disabled);

        let headed = store
            .set_prefer_headed(ProviderId::Gemini, "main", true)
            .expect("prefer headed");
        assert!(headed.prefer_headed);
        let loaded = store
            .get_profile(ProviderId::Gemini, "main")
            .expect("get")
            .expect("some");
        assert!(loaded.prefer_headed);
        let unheaded = store
            .set_prefer_headed(ProviderId::Gemini, "main", false)
            .expect("clear prefer headed");
        assert!(!unheaded.prefer_headed);

        assert!(store
            .delete_profile(ProviderId::Gemini, "main")
            .expect("delete"));
        assert!(!store
            .delete_profile(ProviderId::Gemini, "main")
            .expect("delete again"));
        assert!(store.list_profiles(None).expect("list empty").is_empty());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn legacy_meta_json_defaults_prefer_headed_to_false() {
        let raw = r#"{
            "id": "legacy",
            "provider": "chat-gpt",
            "displayName": "Legacy",
            "disabled": false,
            "authStatus": "signed_in",
            "createdAtMs": 1,
            "updatedAtMs": 1,
            "lastUsedAtMs": null
        }"#;
        let meta: ProfileMeta = serde_json::from_str(raw).expect("deserialize legacy meta");
        assert!(!meta.prefer_headed);
        assert!(!meta.disable_image_generation);
    }

    #[test]
    fn persists_disable_image_generation_flag() {
        let tmp = std::env::temp_dir().join(format!("hub_img_gen_flag_{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir");
        let store = ProfileStore::new(&tmp);
        store
            .create_profile(ProviderId::Gemini, "free", Some("Free"))
            .expect("create free");
        assert!(
            !store
                .get_profile(ProviderId::Gemini, "free")
                .expect("get")
                .expect("exists")
                .disable_image_generation
        );
        let updated = store
            .set_image_generation_disabled(ProviderId::Gemini, "free", true)
            .expect("disable img");
        assert!(updated.disable_image_generation);
        let reloaded = store
            .get_profile(ProviderId::Gemini, "free")
            .expect("reload")
            .expect("exists");
        assert!(reloaded.disable_image_generation);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn clear_all_prefer_headed_resets_only_flagged_profiles() {
        let tmp = std::env::temp_dir().join(format!("hub_clear_headed_{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("mkdir");
        let store = ProfileStore::new(&tmp);
        store
            .create_profile(ProviderId::Gemini, "a", Some("A"))
            .expect("create a");
        store
            .create_profile(ProviderId::Gemini, "b", Some("B"))
            .expect("create b");
        store
            .create_profile(ProviderId::M365Copilot, "c", Some("C"))
            .expect("create c");
        store
            .set_prefer_headed(ProviderId::Gemini, "a", true)
            .expect("flag a");
        store
            .set_prefer_headed(ProviderId::M365Copilot, "c", true)
            .expect("flag c");

        let cleared = store.clear_all_prefer_headed().expect("clear");
        assert_eq!(cleared, 2);
        assert!(
            !store
                .get_profile(ProviderId::Gemini, "a")
                .expect("get a")
                .expect("exists")
                .prefer_headed
        );
        assert!(
            !store
                .get_profile(ProviderId::Gemini, "b")
                .expect("get b")
                .expect("exists")
                .prefer_headed
        );
        assert!(
            !store
                .get_profile(ProviderId::M365Copilot, "c")
                .expect("get c")
                .expect("exists")
                .prefer_headed
        );
        assert_eq!(store.clear_all_prefer_headed().expect("clear again"), 0);

        let _ = fs::remove_dir_all(&tmp);
    }
}
