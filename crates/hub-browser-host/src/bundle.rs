//! Xuất / nhập gói `.codexprofiles` mã hóa AES-256-GCM + PBKDF2-HMAC-SHA256.
//!
//! Định dạng nhị phân: `[MAGIC 5B: "CXHP\x01"][SALT 16B][NONCE 12B][CIPHERTEXT+TAG]`.
//! Tự động bỏ qua cache/lock file rác của Chromium và chống Zip-Slip khi giải nén.

use crate::profile::{validate_profile_id, ProfileStore};
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use hub_core::{atomic_write_private_file, ensure_private_dir, HubError, ProviderId};
use pbkdf2::pbkdf2_hmac;
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::Path;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

pub const BUNDLE_MAGIC: &[u8; 5] = b"CXHP\x01";
pub const BUNDLE_SALT_LEN: usize = 16;
pub const BUNDLE_NONCE_LEN: usize = 12;
pub const BUNDLE_PBKDF2_ITERATIONS: u32 = 100_000;

const SKIPPED_NAMES: &[&str] = &[
    "Cache",
    "Code Cache",
    "GPUCache",
    "GrShaderCache",
    "ShaderCache",
    "DawnCache",
    "Crashpad",
    "SingletonLock",
    "SingletonCookie",
    "SingletonSocket",
    "LOCK",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BundleManifestEntry {
    pub provider: String,
    pub profile_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BundleManifest {
    pub version: u32,
    pub entries: Vec<BundleManifestEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BundleExportResult {
    pub profile_count: usize,
    pub file_count: usize,
    pub encrypted_bytes: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BundleImportSummary {
    pub imported_profiles: Vec<String>,
    pub skipped_profiles: Vec<String>,
    pub files_written: usize,
}

fn derive_key(password: &str, salt: &[u8]) -> [u8; 32] {
    let mut key = [0u8; 32];
    pbkdf2_hmac::<Sha256>(
        password.as_bytes(),
        salt,
        BUNDLE_PBKDF2_ITERATIONS,
        &mut key,
    );
    key
}

fn should_skip_path_component(name: &str) -> bool {
    SKIPPED_NAMES.iter().any(|s| s.eq_ignore_ascii_case(name))
}

fn add_dir_to_zip<W: Write + std::io::Seek>(
    zip: &mut ZipWriter<W>,
    base_dir: &Path,
    current_dir: &Path,
    archive_prefix: &str,
    opts: SimpleFileOptions,
    file_count: &mut usize,
) -> Result<(), HubError> {
    let Ok(entries) = fs::read_dir(current_dir) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        let name_os = entry.file_name();
        let name = name_os.to_string_lossy();
        if should_skip_path_component(&name) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            add_dir_to_zip(zip, base_dir, &path, archive_prefix, opts, file_count)?;
        } else if meta.is_file() {
            let Ok(rel) = path.strip_prefix(base_dir) else {
                continue;
            };
            let rel_posix = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            let archive_path = format!("{archive_prefix}/{rel_posix}");
            let data = fs::read(&path)?;
            zip.start_file(&archive_path, opts)
                .map_err(|e| HubError::Internal(format!("Lỗi nén ZIP '{archive_path}': {e}")))?;
            zip.write_all(&data)?;
            *file_count += 1;
        }
    }
    Ok(())
}

/// Đóng gói và mã hóa các profile trong `hub_home` thành bytes `.codexprofiles`.
pub fn export_profiles_bundle(
    hub_home: &Path,
    filter_provider: Option<ProviderId>,
    filter_profile_id: Option<&str>,
    password: &str,
) -> Result<BundleExportResult, HubError> {
    if password.trim().len() < 4 {
        return Err(HubError::InvalidRequest(
            "Mật khẩu mã hóa `.codexprofiles` phải có ít nhất 4 ký tự.".to_string(),
        ));
    }

    let store = ProfileStore::new(hub_home);
    let mut profiles = store.list_profiles(filter_provider)?;
    if let Some(pid) = filter_profile_id.map(str::trim).filter(|s| !s.is_empty()) {
        let want = pid.to_ascii_lowercase();
        profiles.retain(|p| p.id.to_ascii_lowercase() == want);
    }

    let mut zip_buf = Cursor::new(Vec::<u8>::new());
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let mut file_count = 0usize;
    let mut manifest = BundleManifest {
        version: 1,
        entries: Vec::new(),
    };

    {
        let mut zip = ZipWriter::new(&mut zip_buf);
        for p in &profiles {
            let p_dir = store.profile_dir(p.provider, &p.id)?;
            if !p_dir.is_dir() {
                continue;
            }
            manifest.entries.push(BundleManifestEntry {
                provider: p.provider.as_slug().to_string(),
                profile_id: p.id.clone(),
            });
            let prefix = format!("profiles/{}/{}", p.provider.as_slug(), p.id);
            add_dir_to_zip(&mut zip, &p_dir, &p_dir, &prefix, opts, &mut file_count)?;
        }

        let manifest_bytes = serde_json::to_vec_pretty(&manifest)
            .map_err(|e| HubError::Internal(format!("Serialize manifest lỗi: {e}")))?;
        zip.start_file("manifest.json", opts)
            .map_err(|e| HubError::Internal(format!("Lỗi ghi manifest.json: {e}")))?;
        zip.write_all(&manifest_bytes)?;
        zip.finish()
            .map_err(|e| HubError::Internal(format!("Lỗi hoàn tất gói ZIP: {e}")))?;
    }

    let mut salt = [0u8; BUNDLE_SALT_LEN];
    let mut nonce_bytes = [0u8; BUNDLE_NONCE_LEN];
    OsRng.fill_bytes(&mut salt);
    OsRng.fill_bytes(&mut nonce_bytes);

    let key = derive_key(password, &salt);
    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|e| HubError::Internal(format!("Không thể khởi tạo AES-256-GCM: {e}")))?;
    let ciphertext = cipher
        .encrypt(
            Nonce::from_slice(&nonce_bytes),
            zip_buf.get_ref().as_slice(),
        )
        .map_err(|e| HubError::Internal(format!("Mã hóa `.codexprofiles` thất bại: {e}")))?;

    let mut out = Vec::with_capacity(
        BUNDLE_MAGIC.len() + BUNDLE_SALT_LEN + BUNDLE_NONCE_LEN + ciphertext.len(),
    );
    out.extend_from_slice(BUNDLE_MAGIC);
    out.extend_from_slice(&salt);
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ciphertext);

    Ok(BundleExportResult {
        profile_count: manifest.entries.len(),
        file_count,
        encrypted_bytes: out,
    })
}

/// Ghi gói `.codexprofiles` đã mã hóa xuống đĩa an toàn với quyền `0600`.
pub fn export_profiles_bundle_to_file(
    hub_home: &Path,
    output_path: &Path,
    filter_provider: Option<ProviderId>,
    filter_profile_id: Option<&str>,
    password: &str,
) -> Result<(usize, usize, usize), HubError> {
    let res = export_profiles_bundle(hub_home, filter_provider, filter_profile_id, password)?;
    atomic_write_private_file(output_path, &res.encrypted_bytes)?;
    Ok((res.profile_count, res.file_count, res.encrypted_bytes.len()))
}

/// Giải mã và nhập gói `.codexprofiles` vào `hub_home` (chống Zip-Slip, quyền `0700`/`0600`).
pub fn import_profiles_bundle(
    hub_home: &Path,
    encrypted_bytes: &[u8],
    password: &str,
    overwrite: bool,
) -> Result<BundleImportSummary, HubError> {
    let header_len = BUNDLE_MAGIC.len() + BUNDLE_SALT_LEN + BUNDLE_NONCE_LEN;
    if encrypted_bytes.len() < header_len || &encrypted_bytes[..BUNDLE_MAGIC.len()] != BUNDLE_MAGIC
    {
        return Err(HubError::InvalidRequest(
            "Tệp `.codexprofiles` không đúng định dạng hoặc bị hỏng header.".to_string(),
        ));
    }

    let salt_start = BUNDLE_MAGIC.len();
    let nonce_start = salt_start + BUNDLE_SALT_LEN;
    let salt = &encrypted_bytes[salt_start..nonce_start];
    let nonce_bytes = &encrypted_bytes[nonce_start..header_len];
    let ciphertext = &encrypted_bytes[header_len..];

    let key = derive_key(password, salt);
    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|e| HubError::Internal(format!("Không thể khởi tạo AES-256-GCM: {e}")))?;
    let zip_bytes = cipher
        .decrypt(Nonce::from_slice(nonce_bytes), ciphertext)
        .map_err(|_| {
            HubError::InvalidRequest(
                "Không thể giải mã `.codexprofiles` (sai mật khẩu hoặc tệp đã bị thay đổi)."
                    .to_string(),
            )
        })?;

    let mut archive = ZipArchive::new(Cursor::new(zip_bytes))
        .map_err(|e| HubError::InvalidRequest(format!("Gói ZIP bên trong không hợp lệ: {e}")))?;

    let manifest_raw = {
        let mut mf = archive.by_name("manifest.json").map_err(|_| {
            HubError::InvalidRequest("Gói `.codexprofiles` thiếu manifest.json".to_string())
        })?;
        let mut buf = String::new();
        mf.read_to_string(&mut buf)?;
        buf
    };
    let manifest: BundleManifest = serde_json::from_str(&manifest_raw)
        .map_err(|e| HubError::InvalidRequest(format!("manifest.json không hợp lệ: {e}")))?;

    let store = ProfileStore::new(hub_home);
    let mut allowed_profiles = Vec::new();
    let mut imported_profiles = Vec::new();
    let mut skipped_profiles = Vec::new();

    for entry in &manifest.entries {
        let Some(provider) = ProviderId::parse_slug(&entry.provider) else {
            return Err(HubError::InvalidRequest(format!(
                "Provider không hợp lệ trong bundle: '{}'",
                entry.provider
            )));
        };
        validate_profile_id(&entry.profile_id)?;
        let key_str = format!("{}/{}", provider.as_slug(), entry.profile_id);
        let dir = store.profile_dir(provider, &entry.profile_id)?;
        if dir.exists() && !overwrite {
            skipped_profiles.push(key_str);
            continue;
        }
        ensure_private_dir(&dir)?;
        allowed_profiles.push(format!(
            "profiles/{}/{}",
            provider.as_slug(),
            entry.profile_id
        ));
        imported_profiles.push(key_str);
    }

    let mut files_written = 0usize;
    for i in 0..archive.len() {
        let mut file = archive
            .by_index(i)
            .map_err(|e| HubError::InvalidRequest(format!("Lỗi đọc entry ZIP #{i}: {e}")))?;
        if file.is_dir() {
            continue;
        }
        let Some(safe_rel) = file.enclosed_name() else {
            return Err(HubError::InvalidRequest(
                "Phát hiện đường dẫn nguy hiểm (Zip-Slip) trong gói `.codexprofiles`.".to_string(),
            ));
        };
        let rel_posix = safe_rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        if rel_posix == "manifest.json" {
            continue;
        }
        if !allowed_profiles
            .iter()
            .any(|prefix| rel_posix.starts_with(&format!("{prefix}/")))
        {
            continue;
        }
        let dest = hub_home.join(&safe_rel);
        if let Some(parent) = dest.parent() {
            ensure_private_dir(parent)?;
        }
        let mut data = Vec::new();
        file.read_to_end(&mut data)?;
        atomic_write_private_file(&dest, &data)?;
        files_written += 1;
    }

    Ok(BundleImportSummary {
        imported_profiles,
        skipped_profiles,
        files_written,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn round_trips_encrypted_bundle_skips_cache_and_rejects_wrong_password() {
        let src = std::env::temp_dir().join(format!("codex-hub-bundle-src-{}", Uuid::new_v4()));
        let dst = std::env::temp_dir().join(format!("codex-hub-bundle-dst-{}", Uuid::new_v4()));
        let store = ProfileStore::new(&src);
        store
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("create");
        let ud = store
            .profile_dir(ProviderId::Gemini, "main")
            .expect("dir")
            .join("user-data");
        fs::create_dir_all(ud.join("Default")).expect("default");
        fs::write(ud.join("Default").join("Cookies"), b"synthetic-cookie").expect("cookie");
        fs::create_dir_all(ud.join("Cache")).expect("cache");
        fs::write(ud.join("Cache").join("junk.bin"), b"ignored").expect("junk");

        let exported =
            export_profiles_bundle(&src, None, None, "secret123").expect("export bundle");
        assert_eq!(exported.profile_count, 1);

        // Sai mật khẩu phải bị từ chối.
        let wrong = import_profiles_bundle(&dst, &exported.encrypted_bytes, "wrongpass", false);
        assert!(wrong.is_err());

        // Đúng mật khẩu khôi phục đúng file và bỏ qua Cache.
        let summary = import_profiles_bundle(&dst, &exported.encrypted_bytes, "secret123", false)
            .expect("import bundle");
        assert_eq!(summary.imported_profiles, vec!["gemini/main"]);
        let dst_ud = dst.join("profiles/gemini/main/user-data");
        assert_eq!(
            fs::read(dst_ud.join("Default/Cookies")).expect("restored cookie"),
            b"synthetic-cookie"
        );
        assert!(!dst_ud.join("Cache/junk.bin").exists());

        // Không overwrite sẽ skip profile đã tồn tại.
        let second = import_profiles_bundle(&dst, &exported.encrypted_bytes, "secret123", false)
            .expect("second import");
        assert!(second.imported_profiles.is_empty());
        assert_eq!(second.skipped_profiles, vec!["gemini/main"]);

        let _ = fs::remove_dir_all(&src);
        let _ = fs::remove_dir_all(&dst);
    }

    #[test]
    fn rejects_corrupted_bundle_header() {
        let dst = std::env::temp_dir().join(format!("codex-hub-bundle-bad-{}", Uuid::new_v4()));
        assert!(import_profiles_bundle(&dst, b"NOT_A_BUNDLE", "secret123", false).is_err());
    }
}
