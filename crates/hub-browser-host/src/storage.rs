//! Kiểm tra dung lượng lưu trữ `~/.codex-hub`, dọn cache Chromium (tuyệt đối giữ cookie/session)
//! và xóa các thư mục profile mồ côi an toàn.

use hub_core::{HubError, ProviderId};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Tên các thư mục cache thuần của Chromium ở gốc `user-data/` hoặc bên trong `Default/`.
const CHROMIUM_CACHE_DIR_NAMES: &[&str] = &[
    "Cache",
    "Code Cache",
    "GPUCache",
    "GrShaderCache",
    "ShaderCache",
    "DawnCache",
    "DawnGraphiteCache",
    "DawnWebGPUCache",
    "Media Cache",
    "Crashpad",
    "component_crx_cache",
    "blob_storage",
];

/// Đường dẫn cache con nằm trong `user-data/Default/`.
const DEFAULT_PROFILE_CACHE_SUBPATHS: &[&str] = &[
    "Cache",
    "Code Cache",
    "GPUCache",
    "Service Worker/CacheStorage",
    "blob_storage",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileStorageItem {
    pub provider: ProviderId,
    pub profile_id: String,
    pub total_bytes: u64,
    pub cache_bytes: u64,
    pub session_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrphanStorageItem {
    pub path: String,
    pub size_bytes: u64,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageReport {
    pub hub_home: String,
    pub total_bytes: u64,
    pub profiles_bytes: u64,
    pub cache_bytes: u64,
    pub logs_bytes: u64,
    pub browser_bytes: u64,
    pub profiles: Vec<ProfileStorageItem>,
    pub orphans: Vec<OrphanStorageItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageCleanupResult {
    pub freed_bytes: u64,
    pub removed_entries: usize,
    pub skipped_profiles: Vec<String>,
}

/// Quét toàn bộ dung lượng `profiles/`, `logs/`, `browser/` và phát hiện thư mục mồ côi.
pub fn inspect_storage(hub_home: &Path) -> Result<StorageReport, HubError> {
    let profiles_root = hub_home.join("profiles");
    let logs_bytes = dir_size_recursive(&hub_home.join("logs"));
    let browser_bytes = dir_size_recursive(&hub_home.join("browser"));

    let mut profiles = Vec::new();
    let mut orphans = Vec::new();
    let mut profiles_bytes = 0u64;
    let mut total_cache_bytes = 0u64;

    if profiles_root.is_dir() {
        for provider_entry in fs::read_dir(&profiles_root)? {
            let provider_entry = provider_entry?;
            let provider_path = provider_entry.path();
            if !provider_path.is_dir() {
                continue;
            }
            let slug = provider_entry.file_name().to_string_lossy().to_string();
            let Some(provider) = ProviderId::parse_slug(&slug) else {
                let sz = dir_size_recursive(&provider_path);
                profiles_bytes = profiles_bytes.saturating_add(sz);
                orphans.push(OrphanStorageItem {
                    path: provider_path.display().to_string(),
                    size_bytes: sz,
                    reason: format!("Thư mục provider không hợp lệ: '{slug}'"),
                });
                continue;
            };

            for prof_entry in fs::read_dir(&provider_path)? {
                let prof_entry = prof_entry?;
                let prof_path = prof_entry.path();
                if !prof_path.is_dir() {
                    continue;
                }
                let profile_id = prof_entry.file_name().to_string_lossy().to_string();
                let meta_path = prof_path.join("meta.json");
                let sz = dir_size_recursive(&prof_path);
                profiles_bytes = profiles_bytes.saturating_add(sz);

                if !meta_path.is_file() {
                    orphans.push(OrphanStorageItem {
                        path: prof_path.display().to_string(),
                        size_bytes: sz,
                        reason: "Thiếu tệp meta.json".to_string(),
                    });
                    continue;
                }

                let cache_bytes = measure_profile_cache_bytes(&prof_path.join("user-data"));
                total_cache_bytes = total_cache_bytes.saturating_add(cache_bytes);
                let session_bytes = sz.saturating_sub(cache_bytes);
                profiles.push(ProfileStorageItem {
                    provider,
                    profile_id,
                    total_bytes: sz,
                    cache_bytes,
                    session_bytes,
                });
            }
        }
    }

    profiles.sort_by(|a, b| {
        a.provider
            .as_slug()
            .cmp(b.provider.as_slug())
            .then_with(|| a.profile_id.cmp(&b.profile_id))
    });
    orphans.sort_by(|a, b| a.path.cmp(&b.path));

    let total_bytes = profiles_bytes
        .saturating_add(logs_bytes)
        .saturating_add(browser_bytes);

    Ok(StorageReport {
        hub_home: hub_home.display().to_string(),
        total_bytes,
        profiles_bytes,
        cache_bytes: total_cache_bytes,
        logs_bytes,
        browser_bytes,
        profiles,
        orphans,
    })
}

/// Dọn các thư mục cache thuần của Chromium trong `user-data/` mà **giữ nguyên**
/// `Cookies`, `Network/Cookies`, `Local Storage`, `Session Storage`, `IndexedDB`,
/// `Login Data`, `Preferences` và `meta.json`.
pub fn clear_profile_caches(
    hub_home: &Path,
    provider_filter: Option<ProviderId>,
    skip_keys: &HashSet<(ProviderId, String)>,
) -> Result<StorageCleanupResult, HubError> {
    let profiles_root = hub_home.join("profiles");
    let mut freed_bytes = 0u64;
    let mut removed_entries = 0usize;
    let mut skipped_profiles = Vec::new();

    if !profiles_root.is_dir() {
        return Ok(StorageCleanupResult {
            freed_bytes,
            removed_entries,
            skipped_profiles,
        });
    }

    let providers: Vec<ProviderId> = match provider_filter {
        Some(p) => vec![p],
        None => ProviderId::ALL.to_vec(),
    };

    for provider in providers {
        let p_dir = profiles_root.join(provider.as_slug());
        if !p_dir.is_dir() {
            continue;
        }
        for prof_entry in fs::read_dir(&p_dir)? {
            let prof_entry = prof_entry?;
            let prof_path = prof_entry.path();
            if !prof_path.is_dir() || !prof_path.join("meta.json").is_file() {
                continue;
            }
            let profile_id = prof_entry.file_name().to_string_lossy().to_string();
            if skip_keys.contains(&(provider, profile_id.clone())) {
                skipped_profiles.push(format!("{}/{}", provider.as_slug(), profile_id));
                continue;
            }

            let user_data = prof_path.join("user-data");
            for target in collect_cache_dirs(&user_data) {
                if target.exists() {
                    let sz = dir_size_recursive(&target);
                    if fs::remove_dir_all(&target).is_ok() {
                        freed_bytes = freed_bytes.saturating_add(sz);
                        removed_entries += 1;
                    }
                }
            }
        }
    }

    Ok(StorageCleanupResult {
        freed_bytes,
        removed_entries,
        skipped_profiles,
    })
}

/// Xóa các thư mục mồ côi nằm bên trong `<hub_home>/profiles` (kiểm tra canonical prefix an toàn).
pub fn remove_orphan_storage(hub_home: &Path) -> Result<StorageCleanupResult, HubError> {
    let profiles_root = hub_home.join("profiles");
    if !profiles_root.is_dir() {
        return Ok(StorageCleanupResult {
            freed_bytes: 0,
            removed_entries: 0,
            skipped_profiles: Vec::new(),
        });
    }
    let canonical_root = fs::canonicalize(&profiles_root)?;
    let report = inspect_storage(hub_home)?;

    let mut freed_bytes = 0u64;
    let mut removed_entries = 0usize;
    let mut skipped_profiles = Vec::new();

    for orphan in report.orphans {
        let candidate = PathBuf::from(&orphan.path);
        let Ok(canonical_target) = fs::canonicalize(&candidate) else {
            continue;
        };
        if !canonical_target.starts_with(&canonical_root) || canonical_target == canonical_root {
            skipped_profiles.push(orphan.path);
            continue;
        }
        if fs::remove_dir_all(&canonical_target).is_ok() {
            freed_bytes = freed_bytes.saturating_add(orphan.size_bytes);
            removed_entries += 1;
        } else {
            skipped_profiles.push(orphan.path);
        }
    }

    Ok(StorageCleanupResult {
        freed_bytes,
        removed_entries,
        skipped_profiles,
    })
}

fn collect_cache_dirs(user_data: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if !user_data.is_dir() {
        return dirs;
    }
    for name in CHROMIUM_CACHE_DIR_NAMES {
        dirs.push(user_data.join(name));
    }
    let default_dir = user_data.join("Default");
    if default_dir.is_dir() {
        for rel in DEFAULT_PROFILE_CACHE_SUBPATHS {
            dirs.push(default_dir.join(rel));
        }
    }
    dirs
}

/// Đo nhanh tổng dung lượng cache Chromium (byte) trên tất cả profile hợp lệ mà không quét `logs/` hay `browser/`.
pub fn measure_total_cache_bytes(hub_home: &Path) -> u64 {
    let profiles_root = hub_home.join("profiles");
    if !profiles_root.is_dir() {
        return 0;
    }
    let mut total = 0u64;
    let Ok(providers) = fs::read_dir(&profiles_root) else {
        return 0;
    };
    for provider_entry in providers.flatten() {
        let p_path = provider_entry.path();
        if !p_path.is_dir() {
            continue;
        }
        let Ok(prof_entries) = fs::read_dir(&p_path) else {
            continue;
        };
        for prof_entry in prof_entries.flatten() {
            let prof_path = prof_entry.path();
            if !prof_path.is_dir() || !prof_path.join("meta.json").is_file() {
                continue;
            }
            total = total.saturating_add(measure_profile_cache_bytes(&prof_path.join("user-data")));
        }
    }
    total
}

fn measure_profile_cache_bytes(user_data: &Path) -> u64 {
    collect_cache_dirs(user_data)
        .into_iter()
        .filter(|p| p.exists())
        .map(|p| dir_size_recursive(&p))
        .fold(0u64, u64::saturating_add)
}

fn dir_size_recursive(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.is_file() {
        return meta.len();
    }
    if !meta.is_dir() {
        return 0;
    }
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        total = total.saturating_add(dir_size_recursive(&entry.path()));
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::ProfileStore;
    use uuid::Uuid;

    #[test]
    fn clears_chromium_caches_while_preserving_cookies_and_removes_only_orphans() {
        let tmp = std::env::temp_dir().join(format!("codex-hub-storage-{}", Uuid::new_v4()));
        let profiles = ProfileStore::new(&tmp);
        profiles
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("create main");

        let user_data = profiles
            .user_data_dir(ProviderId::Gemini, "main")
            .expect("user_data_dir");
        let cache_file = user_data.join("Default/Cache/entry.bin");
        let cookie_file = user_data.join("Default/Network/Cookies");
        fs::create_dir_all(cache_file.parent().expect("parent")).expect("mkdir cache");
        fs::create_dir_all(cookie_file.parent().expect("parent")).expect("mkdir cookies");
        fs::write(&cache_file, vec![1u8; 4096]).expect("write cache");
        fs::write(&cookie_file, b"session-cookie-keep").expect("write cookie");

        // Tạo 1 thư mục orphan thiếu meta.json và 1 thư mục provider không hợp lệ.
        let orphan_prof = tmp.join("profiles/gemini/ghost");
        fs::create_dir_all(&orphan_prof).expect("mkdir orphan prof");
        fs::write(orphan_prof.join("junk.bin"), vec![2u8; 1024]).expect("write orphan");

        let orphan_provider = tmp.join("profiles/unknown-provider");
        fs::create_dir_all(&orphan_provider).expect("mkdir orphan provider");
        fs::write(orphan_provider.join("old.bin"), vec![3u8; 512]).expect("write orphan prov");

        let report = inspect_storage(&tmp).expect("inspect");
        assert_eq!(report.profiles.len(), 1);
        assert_eq!(report.orphans.len(), 2);
        assert_eq!(report.cache_bytes, 4096);

        let cleared = clear_profile_caches(&tmp, None, &HashSet::new()).expect("clear caches");
        assert_eq!(cleared.freed_bytes, 4096);
        assert!(!cache_file.exists());
        assert!(cookie_file.exists());
        assert_eq!(
            fs::read(&cookie_file).expect("read cookie"),
            b"session-cookie-keep"
        );
        assert!(tmp.join("profiles/gemini/main/meta.json").is_file());

        let removed = remove_orphan_storage(&tmp).expect("remove orphans");
        assert_eq!(removed.removed_entries, 2);
        assert!(!orphan_prof.exists());
        assert!(!orphan_provider.exists());
        assert!(tmp.join("profiles/gemini/main/meta.json").is_file());

        let _ = fs::remove_dir_all(&tmp);
    }
}
