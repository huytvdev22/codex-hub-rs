//! Xuất / nhập gói `.codexprofiles` mã hóa AES-256-GCM + PBKDF2-HMAC-SHA256.
//!
//! Định dạng nhị phân: `[MAGIC 5B: "CXHP\x01"][SALT 16B][NONCE 12B][CIPHERTEXT+TAG]`.
//! Tự động bỏ qua cache/lock file rác của Chromium và chống Zip-Slip khi giải nén.

use crate::profile::{validate_profile_id, ProfileStore};
use aes_gcm::aead::{Aead, AeadInPlace, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use hub_core::{atomic_write_private_file, ensure_private_dir, HubError, ProviderId};
use pbkdf2::pbkdf2_hmac;
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::collections::HashMap;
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
    "GPUPersistentCache",
    "GrShaderCache",
    "ShaderCache",
    "DawnCache",
    "DawnWebGPUCache",
    "DawnGraphiteCache",
    "GraphiteDawnCache",
    "Crashpad",
    "SingletonLock",
    "SingletonCookie",
    "SingletonSocket",
    "LOCK",
    "LOG",
    "LOG.old",
];

/// Giới hạn kích thước tối đa cho một tệp đơn lẻ trong `user-data/` Chrome (16 MiB).
pub const MAX_CHROME_PROFILE_FILE_BYTES: u64 = 16 * 1024 * 1024;

const CHROME_USER_DATA_ROOT_FILES: &[&str] = &["Local State", "First Run"];

const CHROME_PROFILE_FILES: &[&str] = &[
    "Cookies",
    "Cookies-journal",
    "Preferences",
    "Secure Preferences",
    "Login Data",
    "Login Data-journal",
    "Login Data For Account",
    "Login Data For Account-journal",
    "Web Data",
    "Web Data-journal",
    "Network Persistent State",
    "TransportSecurity",
    "Account Web Data",
    "Account Web Data-journal",
    "Trust Tokens",
    "Trust Tokens-journal",
];

const CHROME_PROFILE_DIRS: &[&str] = &[
    "Network",
    "Local Storage",
    "Session Storage",
    "Accounts",
    "Sessions",
    "Sessions_Encrypted",
];

/// Tùy chọn khi đóng gói `.codexprofiles`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleExportOptions {
    /// Có kèm dữ liệu phiên Chrome CDP (`user-data/`, đã lọc allowlist chống rác) hay không.
    pub include_chrome_user_data: bool,
    /// Danh sách profile cụ thể cần xuất `(ProviderId, profile_id)`. `None` = không lọc thêm.
    pub selected_profiles: Option<Vec<(ProviderId, String)>>,
}

impl Default for BundleExportOptions {
    fn default() -> Self {
        Self {
            include_chrome_user_data: true,
            selected_profiles: None,
        }
    }
}

/// Phân tích danh sách chuỗi `"<provider>/<profile_id>"` và khử trùng lặp case-insensitive.
pub fn parse_selected_profile_keys(raw: &[String]) -> Result<Vec<(ProviderId, String)>, HubError> {
    if raw.is_empty() {
        return Err(HubError::InvalidRequest(
            "Hãy chọn ít nhất 1 profile để xuất.".to_string(),
        ));
    }
    let mut parsed: Vec<(ProviderId, String)> = Vec::with_capacity(raw.len());
    for entry in raw {
        let trimmed = entry.trim();
        let Some((prov_raw, id_raw)) = trimmed.split_once('/') else {
            return Err(HubError::InvalidRequest(format!(
                "Mã profile không hợp lệ '{trimmed}' (cần dạng '<provider>/<profile_id>')."
            )));
        };
        let Some(provider) = ProviderId::parse_slug(prov_raw.trim()) else {
            return Err(HubError::InvalidRequest(format!(
                "Provider '{}' không hợp lệ trong '{trimmed}'.",
                prov_raw.trim()
            )));
        };
        let profile_id = id_raw.trim();
        validate_profile_id(profile_id)?;
        let already = parsed
            .iter()
            .any(|(p, id)| *p == provider && id.eq_ignore_ascii_case(profile_id));
        if !already {
            parsed.push((provider, profile_id.to_string()));
        }
    }
    Ok(parsed)
}

fn default_cookie_path() -> String {
    "/".to_string()
}

/// Cookie WebView chuẩn hóa để nhúng mã hóa trong gói `.codexprofiles` (chuyển Mac ↔ Windows).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortableWebviewCookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    #[serde(default = "default_cookie_path")]
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_unix: Option<i64>,
    #[serde(default)]
    pub secure: bool,
    #[serde(default)]
    pub http_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub same_site: Option<String>,
}

/// Chuẩn hóa và lọc cookie hợp lệ, loại bỏ domain cục bộ và tránh panic `NSHTTPCookie` trên macOS.
pub fn sanitize_portable_cookie(cookie: &PortableWebviewCookie) -> Option<PortableWebviewCookie> {
    let name = cookie.name.trim();
    let mut domain = cookie.domain.trim();
    if name.is_empty() || domain.is_empty() {
        return None;
    }
    let normalized_host = domain.trim_start_matches('.').to_ascii_lowercase();
    if normalized_host.is_empty()
        || matches!(
            normalized_host.as_str(),
            "localhost" | "127.0.0.1" | "::1" | "tauri.localhost"
        )
        || normalized_host.ends_with(".tauri.localhost")
    {
        return None;
    }
    // Tuân thủ RFC 6265bis cho cookie tiền tố `__Host-` và `__Secure-`
    // để Chromium/WebView2 không từ chối cookie xác thực Google (`__Host-1PLSID`, `__Host-GAPS`, ...).
    let is_host_prefix = name.starts_with("__Host-");
    let is_secure_prefix = name.starts_with("__Secure-");
    if is_host_prefix {
        domain = domain.trim_start_matches('.');
    }
    let path_trimmed = cookie.path.trim();
    let path = if is_host_prefix || path_trimmed.is_empty() {
        "/".to_string()
    } else {
        path_trimmed.to_string()
    };
    let secure = if is_host_prefix || is_secure_prefix {
        true
    } else {
        cookie.secure
    };
    let mut same_site = cookie
        .same_site
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .and_then(|s| match s.as_str() {
            "lax" | "strict" | "none" => Some(s),
            _ => None,
        });
    // Chromium/WebView2 từ chối cookie SameSite=None nếu không có cờ Secure.
    if same_site.as_deref() == Some("none") && !secure {
        same_site = None;
    }
    Some(PortableWebviewCookie {
        name: name.to_string(),
        value: cookie.value.clone(),
        domain: domain.to_string(),
        path,
        expires_unix: cookie.expires_unix,
        secure,
        http_only: cookie.http_only,
        same_site,
    })
}

/// Danh sách batch cookie WebView giải mã trong RAM để nạp thẳng vào `WKWebView` / `WebView2`.
pub type ImportedWebviewCookieBatch = Vec<(ProviderId, String, Vec<PortableWebviewCookie>)>;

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
    #[serde(default)]
    pub has_webview_cookies: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BundleExportResult {
    pub profile_count: usize,
    pub file_count: usize,
    #[serde(default)]
    pub webview_cookie_count: usize,
    pub encrypted_bytes: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BundleImportSummary {
    pub imported_profiles: Vec<String>,
    pub skipped_profiles: Vec<String>,
    pub files_written: usize,
    #[serde(default)]
    pub webview_cookies_imported: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BundleInspectProfile {
    pub provider: String,
    pub profile_id: String,
    pub exists: bool,
    pub file_count: usize,
    pub webview_cookie_count: usize,
    pub has_chrome_user_data: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BundleInspectResult {
    pub version: u32,
    pub has_webview_cookies: bool,
    pub profiles: Vec<BundleInspectProfile>,
    pub total_files: usize,
    pub total_webview_cookies: usize,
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

fn matches_ascii_list(name: &str, list: &[&str]) -> bool {
    list.iter().any(|item| item.eq_ignore_ascii_case(name))
}

fn is_chrome_profile_subdir_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("Default")
        || name
            .get(..8)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("Profile "))
}

fn add_file_to_zip<W: Write + std::io::Seek>(
    zip: &mut ZipWriter<W>,
    base_dir: &Path,
    path: &Path,
    archive_prefix: &str,
    opts: SimpleFileOptions,
    max_file_bytes: Option<u64>,
    file_count: &mut usize,
) -> Result<(), HubError> {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return Ok(());
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Ok(());
    }
    if let Some(limit) = max_file_bytes {
        if meta.len() > limit {
            return Ok(());
        }
    }
    let Ok(rel) = path.strip_prefix(base_dir) else {
        return Ok(());
    };
    let rel_posix = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/");
    let archive_path = format!("{archive_prefix}/{rel_posix}");
    let mut reader = fs::File::open(path)?;
    zip.start_file(&archive_path, opts)
        .map_err(|e| HubError::Internal(format!("Lỗi nén ZIP '{archive_path}': {e}")))?;
    std::io::copy(&mut reader, zip)?;
    *file_count += 1;
    Ok(())
}

fn add_dir_to_zip<W: Write + std::io::Seek>(
    zip: &mut ZipWriter<W>,
    base_dir: &Path,
    current_dir: &Path,
    archive_prefix: &str,
    opts: SimpleFileOptions,
    max_file_bytes: Option<u64>,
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
            add_dir_to_zip(
                zip,
                base_dir,
                &path,
                archive_prefix,
                opts,
                max_file_bytes,
                file_count,
            )?;
        } else if meta.is_file() {
            add_file_to_zip(
                zip,
                base_dir,
                &path,
                archive_prefix,
                opts,
                max_file_bytes,
                file_count,
            )?;
        }
    }
    Ok(())
}

/// Chỉ đóng gói các tệp/thư mục phiên đăng nhập cốt lõi của Chrome bên trong `user-data/`
/// (loại bỏ hoàn toàn component/model/extension/service-worker/indexeddb/cache rác).
fn add_chrome_user_data_to_zip<W: Write + std::io::Seek>(
    zip: &mut ZipWriter<W>,
    profile_base_dir: &Path,
    user_data_dir: &Path,
    archive_prefix: &str,
    opts: SimpleFileOptions,
    file_count: &mut usize,
) -> Result<(), HubError> {
    let Ok(entries) = fs::read_dir(user_data_dir) else {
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
        if meta.is_file() && matches_ascii_list(&name, CHROME_USER_DATA_ROOT_FILES) {
            add_file_to_zip(
                zip,
                profile_base_dir,
                &path,
                archive_prefix,
                opts,
                Some(MAX_CHROME_PROFILE_FILE_BYTES),
                file_count,
            )?;
        } else if meta.is_dir() && is_chrome_profile_subdir_name(&name) {
            let Ok(sub_entries) = fs::read_dir(&path) else {
                continue;
            };
            for sub in sub_entries.flatten() {
                let sub_name_os = sub.file_name();
                let sub_name = sub_name_os.to_string_lossy();
                if should_skip_path_component(&sub_name) {
                    continue;
                }
                let sub_path = sub.path();
                let Ok(sub_meta) = fs::symlink_metadata(&sub_path) else {
                    continue;
                };
                if sub_meta.file_type().is_symlink() {
                    continue;
                }
                if sub_meta.is_file() && matches_ascii_list(&sub_name, CHROME_PROFILE_FILES) {
                    add_file_to_zip(
                        zip,
                        profile_base_dir,
                        &sub_path,
                        archive_prefix,
                        opts,
                        Some(MAX_CHROME_PROFILE_FILE_BYTES),
                        file_count,
                    )?;
                } else if sub_meta.is_dir() && matches_ascii_list(&sub_name, CHROME_PROFILE_DIRS) {
                    add_dir_to_zip(
                        zip,
                        profile_base_dir,
                        &sub_path,
                        archive_prefix,
                        opts,
                        Some(MAX_CHROME_PROFILE_FILE_BYTES),
                        file_count,
                    )?;
                }
            }
        }
    }
    Ok(())
}

fn add_profile_root_to_zip<W: Write + std::io::Seek>(
    zip: &mut ZipWriter<W>,
    profile_dir: &Path,
    archive_prefix: &str,
    opts: SimpleFileOptions,
    options: &BundleExportOptions,
    file_count: &mut usize,
) -> Result<(), HubError> {
    let Ok(entries) = fs::read_dir(profile_dir) else {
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
        if meta.is_file() {
            add_file_to_zip(
                zip,
                profile_dir,
                &path,
                archive_prefix,
                opts,
                None,
                file_count,
            )?;
        } else if meta.is_dir() {
            if name.eq_ignore_ascii_case("user-data") {
                if options.include_chrome_user_data {
                    add_chrome_user_data_to_zip(
                        zip,
                        profile_dir,
                        &path,
                        archive_prefix,
                        opts,
                        file_count,
                    )?;
                }
            } else {
                add_dir_to_zip(
                    zip,
                    profile_dir,
                    &path,
                    archive_prefix,
                    opts,
                    None,
                    file_count,
                )?;
            }
        }
    }
    Ok(())
}

/// Đóng gói và mã hóa các profile trong `hub_home` theo `BundleExportOptions` (stream ZIP + encrypt in-place).
pub fn export_profiles_bundle_with_options(
    hub_home: &Path,
    filter_provider: Option<ProviderId>,
    filter_profile_id: Option<&str>,
    password: &str,
    webview_cookies: &HashMap<(ProviderId, String), Vec<PortableWebviewCookie>>,
    options: BundleExportOptions,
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
    if let Some(ref selected) = options.selected_profiles {
        if selected.is_empty() {
            return Err(HubError::InvalidRequest(
                "Hãy chọn ít nhất 1 profile để xuất.".to_string(),
            ));
        }
        profiles.retain(|p| {
            selected
                .iter()
                .any(|(sp, sid)| *sp == p.provider && sid.eq_ignore_ascii_case(&p.id))
        });
    }

    let mut buf = Vec::<u8>::new();
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let mut file_count = 0usize;
    let mut webview_cookie_count = 0usize;
    let mut manifest = BundleManifest {
        version: 1,
        entries: Vec::new(),
        has_webview_cookies: false,
    };

    {
        let mut zip = ZipWriter::new(Cursor::new(&mut buf));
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
            add_profile_root_to_zip(&mut zip, &p_dir, &prefix, opts, &options, &mut file_count)?;

            let raw_cookies = webview_cookies
                .get(&(p.provider, p.id.clone()))
                .or_else(|| webview_cookies.get(&(p.provider, p.id.to_ascii_lowercase())));
            if let Some(list) = raw_cookies {
                let clean: Vec<PortableWebviewCookie> =
                    list.iter().filter_map(sanitize_portable_cookie).collect();
                if !clean.is_empty() {
                    let cookie_path =
                        format!("webview-cookies/{}/{}.json", p.provider.as_slug(), p.id);
                    let cookie_bytes = serde_json::to_vec(&clean).map_err(|e| {
                        HubError::Internal(format!("Serialize cookie WebView lỗi: {e}"))
                    })?;
                    zip.start_file(&cookie_path, opts)
                        .map_err(|e| HubError::Internal(format!("Lỗi ghi '{cookie_path}': {e}")))?;
                    zip.write_all(&cookie_bytes)?;
                    file_count += 1;
                    webview_cookie_count += clean.len();
                    manifest.has_webview_cookies = true;
                }
            }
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
    let tag = cipher
        .encrypt_in_place_detached(Nonce::from_slice(&nonce_bytes), b"", &mut buf)
        .map_err(|e| HubError::Internal(format!("Mã hóa `.codexprofiles` thất bại: {e}")))?;

    let header_len = BUNDLE_MAGIC.len() + BUNDLE_SALT_LEN + BUNDLE_NONCE_LEN;
    let ct_len = buf.len();
    buf.resize(header_len + ct_len + tag.len(), 0);
    buf.copy_within(..ct_len, header_len);
    buf[..BUNDLE_MAGIC.len()].copy_from_slice(BUNDLE_MAGIC);
    buf[BUNDLE_MAGIC.len()..BUNDLE_MAGIC.len() + BUNDLE_SALT_LEN].copy_from_slice(&salt);
    buf[BUNDLE_MAGIC.len() + BUNDLE_SALT_LEN..header_len].copy_from_slice(&nonce_bytes);
    buf[header_len + ct_len..].copy_from_slice(tag.as_slice());

    Ok(BundleExportResult {
        profile_count: manifest.entries.len(),
        file_count,
        webview_cookie_count,
        encrypted_bytes: buf,
    })
}

/// Đóng gói và mã hóa các profile trong `hub_home` (tùy chọn kèm cookie Native WebView) thành bytes `.codexprofiles`.
pub fn export_profiles_bundle_with_cookies(
    hub_home: &Path,
    filter_provider: Option<ProviderId>,
    filter_profile_id: Option<&str>,
    password: &str,
    webview_cookies: &HashMap<(ProviderId, String), Vec<PortableWebviewCookie>>,
) -> Result<BundleExportResult, HubError> {
    export_profiles_bundle_with_options(
        hub_home,
        filter_provider,
        filter_profile_id,
        password,
        webview_cookies,
        BundleExportOptions::default(),
    )
}

/// Đóng gói và mã hóa các profile trong `hub_home` thành bytes `.codexprofiles`.
pub fn export_profiles_bundle(
    hub_home: &Path,
    filter_provider: Option<ProviderId>,
    filter_profile_id: Option<&str>,
    password: &str,
) -> Result<BundleExportResult, HubError> {
    export_profiles_bundle_with_cookies(
        hub_home,
        filter_provider,
        filter_profile_id,
        password,
        &HashMap::new(),
    )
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

fn decrypt_bundle_zip_bytes(encrypted_bytes: &[u8], password: &str) -> Result<Vec<u8>, HubError> {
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
    cipher
        .decrypt(Nonce::from_slice(nonce_bytes), ciphertext)
        .map_err(|_| {
            HubError::InvalidRequest(
                "Không thể giải mã `.codexprofiles` (sai mật khẩu hoặc tệp đã bị thay đổi)."
                    .to_string(),
            )
        })
}

fn read_bundle_manifest(
    archive: &mut ZipArchive<Cursor<Vec<u8>>>,
) -> Result<BundleManifest, HubError> {
    let manifest_raw = {
        let mut mf = archive.by_name("manifest.json").map_err(|_| {
            HubError::InvalidRequest("Gói `.codexprofiles` thiếu manifest.json".to_string())
        })?;
        let mut buf = String::new();
        mf.read_to_string(&mut buf)?;
        buf
    };
    serde_json::from_str(&manifest_raw)
        .map_err(|e| HubError::InvalidRequest(format!("manifest.json không hợp lệ: {e}")))
}

/// Giải mã và xem trước danh sách profile bên trong gói `.codexprofiles` hoàn toàn trong RAM (không ghi ra đĩa).
pub fn inspect_profiles_bundle(
    hub_home: &Path,
    encrypted_bytes: &[u8],
    password: &str,
) -> Result<BundleInspectResult, HubError> {
    let zip_bytes = decrypt_bundle_zip_bytes(encrypted_bytes, password)?;
    let mut archive = ZipArchive::new(Cursor::new(zip_bytes))
        .map_err(|e| HubError::InvalidRequest(format!("Gói ZIP bên trong không hợp lệ: {e}")))?;
    let manifest = read_bundle_manifest(&mut archive)?;

    let store = ProfileStore::new(hub_home);
    let mut profiles: Vec<BundleInspectProfile> = Vec::with_capacity(manifest.entries.len());
    let mut prefix_to_idx: HashMap<String, usize> = HashMap::new();
    let mut cookie_to_idx: HashMap<String, usize> = HashMap::new();

    for entry in &manifest.entries {
        let Some(provider) = ProviderId::parse_slug(&entry.provider) else {
            return Err(HubError::InvalidRequest(format!(
                "Provider không hợp lệ trong bundle: '{}'",
                entry.provider
            )));
        };
        validate_profile_id(&entry.profile_id)?;
        let exists = store.profile_dir(provider, &entry.profile_id)?.exists();
        let idx = profiles.len();
        prefix_to_idx.insert(
            format!("profiles/{}/{}/", provider.as_slug(), entry.profile_id),
            idx,
        );
        cookie_to_idx.insert(
            format!(
                "webview-cookies/{}/{}.json",
                provider.as_slug(),
                entry.profile_id
            ),
            idx,
        );
        profiles.push(BundleInspectProfile {
            provider: provider.as_slug().to_string(),
            profile_id: entry.profile_id.clone(),
            exists,
            file_count: 0,
            webview_cookie_count: 0,
            has_chrome_user_data: false,
        });
    }

    let mut total_files = 0usize;
    let mut total_webview_cookies = 0usize;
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
        if let Some(&idx) = cookie_to_idx.get(&rel_posix) {
            let mut raw = Vec::new();
            file.read_to_end(&mut raw)?;
            if let Ok(parsed) = serde_json::from_slice::<Vec<PortableWebviewCookie>>(&raw) {
                let valid_count = parsed
                    .iter()
                    .filter(|c| sanitize_portable_cookie(c).is_some())
                    .count();
                profiles[idx].webview_cookie_count += valid_count;
                total_webview_cookies += valid_count;
            }
            continue;
        }
        if let Some((prefix, &idx)) = prefix_to_idx
            .iter()
            .find(|(prefix, _)| rel_posix.starts_with(prefix.as_str()))
        {
            profiles[idx].file_count += 1;
            total_files += 1;
            let rest = &rel_posix[prefix.len()..];
            if rest.starts_with("user-data/") {
                profiles[idx].has_chrome_user_data = true;
            }
        }
    }

    Ok(BundleInspectResult {
        version: manifest.version,
        has_webview_cookies: manifest.has_webview_cookies || total_webview_cookies > 0,
        profiles,
        total_files,
        total_webview_cookies,
    })
}

/// Giải mã và nhập gói `.codexprofiles` vào `hub_home` với tùy chọn chỉ nhập một tập profile cụ thể.
pub fn import_profiles_bundle_with_options(
    hub_home: &Path,
    encrypted_bytes: &[u8],
    password: &str,
    overwrite: bool,
    selected_profiles: Option<&[(ProviderId, String)]>,
) -> Result<(BundleImportSummary, ImportedWebviewCookieBatch), HubError> {
    if let Some(selected) = selected_profiles {
        if selected.is_empty() {
            return Err(HubError::InvalidRequest(
                "Hãy chọn ít nhất 1 profile để nhập.".to_string(),
            ));
        }
    }

    let zip_bytes = decrypt_bundle_zip_bytes(encrypted_bytes, password)?;
    let mut archive = ZipArchive::new(Cursor::new(zip_bytes))
        .map_err(|e| HubError::InvalidRequest(format!("Gói ZIP bên trong không hợp lệ: {e}")))?;
    let manifest = read_bundle_manifest(&mut archive)?;

    let store = ProfileStore::new(hub_home);
    let mut allowed_profiles = Vec::new();
    let mut allowed_cookie_entries: HashMap<String, (ProviderId, String)> = HashMap::new();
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
        if let Some(selected) = selected_profiles {
            let wanted = selected
                .iter()
                .any(|(sp, sid)| *sp == provider && sid.eq_ignore_ascii_case(&entry.profile_id));
            if !wanted {
                continue;
            }
        }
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
        allowed_cookie_entries.insert(
            format!(
                "webview-cookies/{}/{}.json",
                provider.as_slug(),
                entry.profile_id
            ),
            (provider, entry.profile_id.clone()),
        );
        imported_profiles.push(key_str);
    }

    let mut files_written = 0usize;
    let mut cookie_batches: ImportedWebviewCookieBatch = Vec::new();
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
        if let Some((provider, profile_id)) = allowed_cookie_entries.get(&rel_posix) {
            let mut raw = Vec::new();
            file.read_to_end(&mut raw)?;
            let parsed: Vec<PortableWebviewCookie> = serde_json::from_slice(&raw).map_err(|e| {
                HubError::InvalidRequest(format!(
                    "Dữ liệu cookie WebView '{rel_posix}' không hợp lệ: {e}"
                ))
            })?;
            let clean: Vec<PortableWebviewCookie> =
                parsed.iter().filter_map(sanitize_portable_cookie).collect();
            if !clean.is_empty() {
                cookie_batches.push((*provider, profile_id.clone(), clean));
            }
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

    Ok((
        BundleImportSummary {
            imported_profiles,
            skipped_profiles,
            files_written,
            webview_cookies_imported: 0,
        },
        cookie_batches,
    ))
}

/// Giải mã và nhập gói `.codexprofiles` vào `hub_home`, tách riêng cookie WebView trong RAM (không ghi plaintext ra đĩa).
pub fn import_profiles_bundle_with_cookies(
    hub_home: &Path,
    encrypted_bytes: &[u8],
    password: &str,
    overwrite: bool,
) -> Result<(BundleImportSummary, ImportedWebviewCookieBatch), HubError> {
    import_profiles_bundle_with_options(hub_home, encrypted_bytes, password, overwrite, None)
}

/// Giải mã và nhập gói `.codexprofiles` vào `hub_home` (chống Zip-Slip, quyền `0700`/`0600`).
pub fn import_profiles_bundle(
    hub_home: &Path,
    encrypted_bytes: &[u8],
    password: &str,
    overwrite: bool,
) -> Result<BundleImportSummary, HubError> {
    let (summary, _batches) =
        import_profiles_bundle_with_cookies(hub_home, encrypted_bytes, password, overwrite)?;
    Ok(summary)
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

    #[test]
    fn round_trips_webview_cookies_without_writing_plaintext_to_disk() {
        let src = std::env::temp_dir().join(format!("codex-hub-wv-src-{}", Uuid::new_v4()));
        let dst = std::env::temp_dir().join(format!("codex-hub-wv-dst-{}", Uuid::new_v4()));
        let store = ProfileStore::new(&src);
        store
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("create");

        let mut cookie_map = HashMap::new();
        cookie_map.insert(
            (ProviderId::Gemini, "main".to_string()),
            vec![
                PortableWebviewCookie {
                    name: "SID".to_string(),
                    value: "synthetic-token".to_string(),
                    domain: ".google.com".to_string(),
                    path: "/".to_string(),
                    expires_unix: Some(1_900_000_000),
                    secure: true,
                    http_only: true,
                    same_site: Some("lax".to_string()),
                },
                PortableWebviewCookie {
                    name: "LOCAL".to_string(),
                    value: "skip-me".to_string(),
                    domain: "tauri.localhost".to_string(),
                    path: "/".to_string(),
                    expires_unix: None,
                    secure: false,
                    http_only: false,
                    same_site: None,
                },
            ],
        );

        let exported =
            export_profiles_bundle_with_cookies(&src, None, None, "secret123", &cookie_map)
                .expect("export with cookies");
        assert_eq!(exported.profile_count, 1);
        assert_eq!(exported.webview_cookie_count, 1);

        let (summary, batches) = import_profiles_bundle_with_cookies(
            &dst,
            &exported.encrypted_bytes,
            "secret123",
            false,
        )
        .expect("import with cookies");
        assert_eq!(summary.imported_profiles, vec!["gemini/main"]);
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].0, ProviderId::Gemini);
        assert_eq!(batches[0].1, "main");
        assert_eq!(batches[0].2.len(), 1);
        assert_eq!(batches[0].2[0].name, "SID");
        assert!(batches[0].2[0].http_only);
        assert!(batches[0].2[0].secure);
        assert_eq!(batches[0].2[0].same_site.as_deref(), Some("lax"));
        assert!(!dst.join("webview-cookies").exists());

        // Khi profile đã tồn tại và overwrite = false thì bỏ qua cả cookie batch.
        let (summary2, batches2) = import_profiles_bundle_with_cookies(
            &dst,
            &exported.encrypted_bytes,
            "secret123",
            false,
        )
        .expect("second import");
        assert!(summary2.imported_profiles.is_empty());
        assert_eq!(summary2.skipped_profiles, vec!["gemini/main"]);
        assert!(batches2.is_empty());

        let _ = fs::remove_dir_all(&src);
        let _ = fs::remove_dir_all(&dst);
    }

    #[test]
    fn sanitizes_invalid_and_localhost_cookies() {
        let base = PortableWebviewCookie {
            name: "SID".to_string(),
            value: "v".to_string(),
            domain: ".example.com".to_string(),
            path: "".to_string(),
            expires_unix: None,
            secure: true,
            http_only: true,
            same_site: Some("STRICT".to_string()),
        };
        let cleaned = sanitize_portable_cookie(&base).expect("valid cookie");
        assert_eq!(cleaned.path, "/");
        assert_eq!(cleaned.same_site.as_deref(), Some("strict"));

        for bad_domain in [
            "",
            "localhost",
            "127.0.0.1",
            "::1",
            "tauri.localhost",
            "app.tauri.localhost",
        ] {
            let mut c = base.clone();
            c.domain = bad_domain.to_string();
            assert!(
                sanitize_portable_cookie(&c).is_none(),
                "domain={bad_domain}"
            );
        }
        let mut no_name = base;
        no_name.name = "  ".to_string();
        assert!(sanitize_portable_cookie(&no_name).is_none());
    }

    #[test]
    fn allowlist_skips_chrome_bloat_and_oversized_files() {
        let src = std::env::temp_dir().join(format!("codex-hub-bloat-src-{}", Uuid::new_v4()));
        let dst = std::env::temp_dir().join(format!("codex-hub-bloat-dst-{}", Uuid::new_v4()));
        let store = ProfileStore::new(&src);
        store
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("create");
        let ud = store
            .profile_dir(ProviderId::Gemini, "main")
            .expect("dir")
            .join("user-data");
        // Các file/thư mục session cần giữ lại
        fs::create_dir_all(ud.join("Default/Network")).expect("net");
        fs::create_dir_all(ud.join("Default/Local Storage/leveldb")).expect("ls");
        fs::write(ud.join("Local State"), b"local-state").expect("ls file");
        fs::write(ud.join("Default/Cookies"), b"cookies-v1").expect("cookies");
        fs::write(ud.join("Default/Network/Cookies"), b"cookies-net").expect("net cookies");
        fs::write(ud.join("Default/Preferences"), b"{}").expect("prefs");
        fs::write(ud.join("Default/Local Storage/leveldb/000001.ldb"), b"ldb").expect("ldb");
        // Các component/rác cần bỏ qua
        for junk_dir in [
            "optimization_guide_model_store",
            "WasmTtsEngine",
            "Safe Browsing",
            "CertificateRevocation",
            "OnDeviceHeadSuggestModel",
            "Default/Extensions",
            "Default/Service Worker",
            "Default/IndexedDB",
            "Default/Storage",
        ] {
            fs::create_dir_all(ud.join(junk_dir)).expect("junk dir");
            fs::write(ud.join(junk_dir).join("blob.bin"), b"junk-data").expect("junk file");
        }
        fs::write(ud.join("BrowserMetrics-spare.pma"), b"metrics").expect("metrics");
        // File vượt ngưỡng 16 MiB trong thư mục allowlist cũng bị bỏ qua
        let big = fs::File::create(ud.join("Default/Local Storage/leveldb/huge.ldb")).expect("big");
        big.set_len(MAX_CHROME_PROFILE_FILE_BYTES + 1)
            .expect("set_len");

        let exported =
            export_profiles_bundle(&src, None, None, "secret123").expect("export filtered");
        import_profiles_bundle(&dst, &exported.encrypted_bytes, "secret123", false)
            .expect("import filtered");

        let dst_ud = dst.join("profiles/gemini/main/user-data");
        assert!(dst_ud.join("Local State").exists());
        assert!(dst_ud.join("Default/Cookies").exists());
        assert!(dst_ud.join("Default/Network/Cookies").exists());
        assert!(dst_ud.join("Default/Preferences").exists());
        assert!(dst_ud
            .join("Default/Local Storage/leveldb/000001.ldb")
            .exists());
        assert!(!dst_ud
            .join("Default/Local Storage/leveldb/huge.ldb")
            .exists());
        assert!(!dst_ud.join("BrowserMetrics-spare.pma").exists());
        for junk_dir in [
            "optimization_guide_model_store",
            "WasmTtsEngine",
            "Safe Browsing",
            "CertificateRevocation",
            "OnDeviceHeadSuggestModel",
            "Default/Extensions",
            "Default/Service Worker",
            "Default/IndexedDB",
            "Default/Storage",
        ] {
            assert!(!dst_ud.join(junk_dir).exists(), "không được giữ {junk_dir}");
        }

        let _ = fs::remove_dir_all(&src);
        let _ = fs::remove_dir_all(&dst);
    }

    #[test]
    fn export_without_chrome_user_data_keeps_meta_and_webview_cookies_only() {
        let src = std::env::temp_dir().join(format!("codex-hub-nocdp-src-{}", Uuid::new_v4()));
        let dst = std::env::temp_dir().join(format!("codex-hub-nocdp-dst-{}", Uuid::new_v4()));
        let store = ProfileStore::new(&src);
        store
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("create");
        let ud = store
            .profile_dir(ProviderId::Gemini, "main")
            .expect("dir")
            .join("user-data");
        fs::create_dir_all(ud.join("Default")).expect("default");
        fs::write(ud.join("Default/Cookies"), b"chrome-cookie").expect("cookies");

        let mut cookie_map = HashMap::new();
        cookie_map.insert(
            (ProviderId::Gemini, "main".to_string()),
            vec![PortableWebviewCookie {
                name: "SID".to_string(),
                value: "wv-token".to_string(),
                domain: ".google.com".to_string(),
                path: "/".to_string(),
                expires_unix: None,
                secure: true,
                http_only: true,
                same_site: None,
            }],
        );

        let exported = export_profiles_bundle_with_options(
            &src,
            None,
            None,
            "secret123",
            &cookie_map,
            BundleExportOptions {
                include_chrome_user_data: false,
                selected_profiles: None,
            },
        )
        .expect("export webview only");
        assert_eq!(exported.webview_cookie_count, 1);

        let (summary, batches) = import_profiles_bundle_with_cookies(
            &dst,
            &exported.encrypted_bytes,
            "secret123",
            false,
        )
        .expect("import webview only");
        assert_eq!(summary.imported_profiles, vec!["gemini/main"]);
        assert_eq!(batches.len(), 1);
        assert!(dst.join("profiles/gemini/main/meta.json").exists());
        assert!(!dst.join("profiles/gemini/main/user-data").exists());

        let _ = fs::remove_dir_all(&src);
        let _ = fs::remove_dir_all(&dst);
    }

    #[test]
    fn parses_and_exports_only_selected_profiles() {
        let src = std::env::temp_dir().join(format!("codex-hub-sel-src-{}", Uuid::new_v4()));
        let dst = std::env::temp_dir().join(format!("codex-hub-sel-dst-{}", Uuid::new_v4()));
        let store = ProfileStore::new(&src);
        store
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("gemini main");
        store
            .create_profile(ProviderId::Gemini, "alt", Some("Alt"))
            .expect("gemini alt");
        store
            .create_profile(ProviderId::Claude, "work", Some("Work"))
            .expect("claude work");

        assert!(parse_selected_profile_keys(&[]).is_err());
        assert!(parse_selected_profile_keys(&["invalid-key".to_string()]).is_err());
        assert!(parse_selected_profile_keys(&["unknown/abc".to_string()]).is_err());

        let selected = parse_selected_profile_keys(&[
            "gemini/main".to_string(),
            "GEMINI/MAIN".to_string(),
            "claude/work".to_string(),
        ])
        .expect("valid selected keys");
        assert_eq!(selected.len(), 2);

        let exported = export_profiles_bundle_with_options(
            &src,
            None,
            None,
            "secret123",
            &HashMap::new(),
            BundleExportOptions {
                include_chrome_user_data: false,
                selected_profiles: Some(selected),
            },
        )
        .expect("export selected");
        assert_eq!(exported.profile_count, 2);

        let summary = import_profiles_bundle(&dst, &exported.encrypted_bytes, "secret123", false)
            .expect("import selected");
        assert_eq!(summary.imported_profiles.len(), 2);
        assert!(dst.join("profiles/gemini/main/meta.json").exists());
        assert!(dst.join("profiles/claude/work/meta.json").exists());
        assert!(!dst.join("profiles/gemini/alt").exists());

        let empty_res = export_profiles_bundle_with_options(
            &src,
            None,
            None,
            "secret123",
            &HashMap::new(),
            BundleExportOptions {
                include_chrome_user_data: false,
                selected_profiles: Some(Vec::new()),
            },
        );
        assert!(empty_res.is_err());

        let _ = fs::remove_dir_all(&src);
        let _ = fs::remove_dir_all(&dst);
    }

    #[test]
    fn inspects_bundle_and_imports_only_selected_profiles() {
        let src = std::env::temp_dir().join(format!("codex-hub-insp-src-{}", Uuid::new_v4()));
        let dst = std::env::temp_dir().join(format!("codex-hub-insp-dst-{}", Uuid::new_v4()));
        let src_store = ProfileStore::new(&src);
        src_store
            .create_profile(ProviderId::Gemini, "main", Some("Main"))
            .expect("gemini main");
        src_store
            .create_profile(ProviderId::Claude, "work", Some("Work"))
            .expect("claude work");
        let ud = src_store
            .profile_dir(ProviderId::Gemini, "main")
            .expect("dir")
            .join("user-data/Default");
        fs::create_dir_all(&ud).expect("mkdir");
        fs::write(ud.join("Cookies"), b"c").expect("cookie");

        let dst_store = ProfileStore::new(&dst);
        dst_store
            .create_profile(ProviderId::Gemini, "main", Some("Existing"))
            .expect("existing");

        let mut cookies = HashMap::new();
        cookies.insert(
            (ProviderId::Claude, "work".to_string()),
            vec![PortableWebviewCookie {
                name: "sessionKey".to_string(),
                value: "syn".to_string(),
                domain: ".claude.ai".to_string(),
                path: "/".to_string(),
                expires_unix: None,
                secure: true,
                http_only: true,
                same_site: Some("lax".to_string()),
            }],
        );
        let exported = export_profiles_bundle_with_cookies(&src, None, None, "secret123", &cookies)
            .expect("export");

        assert!(inspect_profiles_bundle(&dst, &exported.encrypted_bytes, "wrongpass").is_err());

        let preview =
            inspect_profiles_bundle(&dst, &exported.encrypted_bytes, "secret123").expect("inspect");
        assert_eq!(preview.profiles.len(), 2);
        let gem = preview
            .profiles
            .iter()
            .find(|p| p.provider == "gemini" && p.profile_id == "main")
            .expect("gemini item");
        assert!(gem.exists);
        assert!(gem.has_chrome_user_data);
        let cla = preview
            .profiles
            .iter()
            .find(|p| p.provider == "claude" && p.profile_id == "work")
            .expect("claude item");
        assert!(!cla.exists);
        assert_eq!(cla.webview_cookie_count, 1);

        let selected = vec![(ProviderId::Claude, "work".to_string())];
        let (summary, batches) = import_profiles_bundle_with_options(
            &dst,
            &exported.encrypted_bytes,
            "secret123",
            false,
            Some(&selected),
        )
        .expect("selective import");
        assert_eq!(summary.imported_profiles, vec!["claude/work"]);
        assert!(summary.skipped_profiles.is_empty());
        assert_eq!(batches.len(), 1);
        assert!(dst.join("profiles/claude/work/meta.json").exists());

        assert!(import_profiles_bundle_with_options(
            &dst,
            &exported.encrypted_bytes,
            "secret123",
            false,
            Some(&[]),
        )
        .is_err());

        let _ = fs::remove_dir_all(&src);
        let _ = fs::remove_dir_all(&dst);
    }

    #[test]
    fn sanitize_portable_cookie_preserves_dot_domain_and_drops_insecure_samesite_none() {
        let dot_insecure = PortableWebviewCookie {
            name: "PREF".to_string(),
            value: "v".to_string(),
            domain: ".google.com".to_string(),
            path: "/".to_string(),
            expires_unix: None,
            secure: false,
            http_only: false,
            same_site: Some("None".to_string()),
        };
        let cleaned = sanitize_portable_cookie(&dot_insecure).expect("valid");
        assert_eq!(cleaned.domain, ".google.com");
        assert_eq!(cleaned.same_site, None);

        let dot_secure = PortableWebviewCookie {
            secure: true,
            ..dot_insecure
        };
        let cleaned_secure = sanitize_portable_cookie(&dot_secure).expect("valid secure");
        assert_eq!(cleaned_secure.domain, ".google.com");
        assert_eq!(cleaned_secure.same_site.as_deref(), Some("none"));

        // RFC 6265bis: `__Host-` phải không có dấu `.` đầu domain, path="/", secure=true.
        let host_prefixed = PortableWebviewCookie {
            name: "__Host-1PLSID".to_string(),
            value: "tok".to_string(),
            domain: ".accounts.google.com".to_string(),
            path: "/app".to_string(),
            expires_unix: None,
            secure: false,
            http_only: true,
            same_site: Some("lax".to_string()),
        };
        let cleaned_host = sanitize_portable_cookie(&host_prefixed).expect("valid host prefix");
        assert_eq!(cleaned_host.domain, "accounts.google.com");
        assert_eq!(cleaned_host.path, "/");
        assert!(cleaned_host.secure);

        // RFC 6265bis: `__Secure-` phải ép secure=true.
        let secure_prefixed = PortableWebviewCookie {
            name: "__Secure-1PSID".to_string(),
            value: "sid".to_string(),
            domain: ".google.com".to_string(),
            path: "/".to_string(),
            expires_unix: None,
            secure: false,
            http_only: true,
            same_site: Some("none".to_string()),
        };
        let cleaned_sec = sanitize_portable_cookie(&secure_prefixed).expect("valid secure prefix");
        assert!(cleaned_sec.secure);
        assert_eq!(cleaned_sec.same_site.as_deref(), Some("none"));
    }
}
