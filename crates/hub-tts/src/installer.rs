//! Tải on-demand, xác thực SHA-256 và giải nén an toàn sidecar `VieNeu-TTS-Rust`.

use futures_util::StreamExt;
use hub_core::{HubError, TtsVoiceInfo};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use tokio::io::AsyncWriteExt;

/// Phiên bản release chính thức của `vuisme/VieNeu-TTS-Rust` đã kiểm chứng SHA-256.
pub const VIENEU_RELEASE_TAG: &str = "v0.2.8";

/// Mô tả tệp release theo từng hệ điều hành / kiến trúc CPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlatformAsset {
    pub os: &'static str,
    pub arch: &'static str,
    pub file_name: &'static str,
    pub sha256_hex: &'static str,
    pub is_zip: bool,
}

pub const SUPPORTED_ASSETS: &[PlatformAsset] = &[
    PlatformAsset {
        os: "macos",
        arch: "aarch64",
        file_name: "vieneu-macos-arm64.tar.gz",
        sha256_hex: "3b3bfd1f91216053a8e8fc42df4d4283537ec5fc56fd5cd152c68b287b3ba000",
        is_zip: false,
    },
    PlatformAsset {
        os: "macos",
        arch: "x86_64",
        file_name: "vieneu-macos-x86_64.tar.gz",
        sha256_hex: "8a7a3c345bd61aaf1d4e90129efab9a9d4277ab6084730c21cdac445d0b4fc89",
        is_zip: false,
    },
    PlatformAsset {
        os: "windows",
        arch: "x86_64",
        file_name: "vieneu-windows-x86_64.zip",
        sha256_hex: "423584f9bcc2980082a29f7d098656a8e3cd611370a0b3bd26f3bf688db1f360",
        is_zip: true,
    },
    PlatformAsset {
        os: "linux",
        arch: "x86_64",
        file_name: "vieneu-linux-x86_64.tar.gz",
        sha256_hex: "1388cd14ff746dd03c66ecc4c476dfe82ece663bac98a085bf3e64e357c6e9b0",
        is_zip: false,
    },
    PlatformAsset {
        os: "linux",
        arch: "aarch64",
        file_name: "vieneu-linux-arm64.tar.gz",
        sha256_hex: "8ef62e2daf77f5139ab1fd66a20347827ae634af3768cdca79c414889d80d241",
        is_zip: false,
    },
];

pub fn current_platform_asset() -> Result<PlatformAsset, HubError> {
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    SUPPORTED_ASSETS
        .iter()
        .copied()
        .find(|a| a.os == os && a.arch == arch)
        .ok_or_else(|| {
            HubError::InvalidRequest(format!(
                "VieNeu-TTS-Rust {VIENEU_RELEASE_TAG} chưa có bản build dựng sẵn cho {os}/{arch}."
            ))
        })
}

pub fn asset_download_url(asset: &PlatformAsset) -> String {
    format!(
        "https://github.com/vuisme/VieNeu-TTS-Rust/releases/download/{VIENEU_RELEASE_TAG}/{}",
        asset.file_name
    )
}

/// Thư mục gốc chứa binary + model TTS cục bộ: `<hub_home>/tts/vieneu`.
pub fn tts_root_dir(hub_home: &Path) -> PathBuf {
    hub_home.join("tts").join("vieneu")
}

/// Đường dẫn tệp thực thi `vieneu` bên trong `<tts_dir>`.
pub fn vieneu_binary_path(tts_dir: &Path) -> PathBuf {
    if cfg!(windows) {
        tts_dir.join("vieneu.exe")
    } else {
        tts_dir.join("vieneu")
    }
}

/// Chuẩn hóa tên biến thể model (`q8` | `base` | `nano`).
pub fn normalize_tts_model(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "base" | "fp32" | "turbo" => "base".to_string(),
        "nano" | "v3nano" | "v3-nano" => "nano".to_string(),
        _ => "q8".to_string(),
    }
}

pub fn is_binary_installed(tts_dir: &Path) -> bool {
    let bin = vieneu_binary_path(tts_dir);
    bin.is_file()
        && fs::metadata(&bin)
            .map(|m| m.len() > 1024 * 100)
            .unwrap_or(false)
}

pub fn read_installed_version(tts_dir: &Path) -> Option<String> {
    let marker = tts_dir.join(".installed-version");
    fs::read_to_string(marker)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| is_binary_installed(tts_dir).then(|| VIENEU_RELEASE_TAG.to_string()))
}

/// Kiểm tra tệp model tương ứng đã tồn tại trong `<tts_dir>/models/`.
pub fn is_model_installed(tts_dir: &Path, model: &str) -> bool {
    let models_dir = tts_dir.join("models");
    if !models_dir.is_dir() {
        return false;
    }
    let norm = normalize_tts_model(model);
    match norm.as_str() {
        "q8" => dir_contains_ext(&models_dir, "gguf"),
        "base" => dir_contains_ext(&models_dir.join("vieneu-tts-v3-turbo"), "safetensors"),
        "nano" => dir_contains_ext(&models_dir.join("vieneu-tts-v3-nano"), "onnx"),
        _ => false,
    }
}

fn dir_contains_ext(dir: &Path, ext: &str) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if dir_contains_ext(&path, ext) {
                return true;
            }
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case(ext))
            && fs::metadata(&path).map(|m| m.len() > 1024).unwrap_or(false)
        {
            return true;
        }
    }
    false
}

/// Tổng dung lượng đĩa đang dùng bởi `<hub_home>/tts/` (byte).
pub fn compute_tts_disk_bytes(hub_home: &Path) -> u64 {
    dir_size_bytes(&hub_home.join("tts"))
}

fn dir_size_bytes(path: &Path) -> u64 {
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
        total = total.saturating_add(dir_size_bytes(&entry.path()));
    }
    total
}

/// Chống path-traversal (`..`, đường dẫn tuyệt đối, prefix ổ đĩa) khi giải nén archive.
pub fn validate_safe_archive_rel_path(raw: &Path) -> Option<PathBuf> {
    let mut clean = PathBuf::new();
    for comp in raw.components() {
        match comp {
            Component::Normal(seg) => clean.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    (!clean.as_os_str().is_empty()).then_some(clean)
}

/// Xác thực mã băm SHA-256 của tệp archive với giá trị mong đợi (hex, không phân biệt hoa/thường).
pub fn verify_sha256_hex(actual_hex: &str, expected_hex: &str) -> Result<(), HubError> {
    if actual_hex.eq_ignore_ascii_case(expected_hex.trim()) {
        Ok(())
    } else {
        Err(HubError::Upstream(format!(
            "Sai SHA-256 khi tải VieNeu-TTS-Rust: thực tế={actual_hex}, mong đợi={expected_hex}"
        )))
    }
}

fn to_hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

/// Tải binary (nếu chưa đúng version) + model (`q8` | `base` | `nano`) và báo tiến độ qua callback.
pub async fn install_binary_and_model<F>(
    tts_dir: &Path,
    model: &str,
    client: &reqwest::Client,
    mut on_progress: F,
) -> Result<(bool, bool, u64), HubError>
where
    F: FnMut(&'static str, u8, String),
{
    let norm_model = normalize_tts_model(model);
    fs::create_dir_all(tts_dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(tts_dir, fs::Permissions::from_mode(0o700));
    }

    let mut binary_downloaded = false;
    let mut bytes_written = 0u64;

    let need_binary = !is_binary_installed(tts_dir)
        || read_installed_version(tts_dir).as_deref() != Some(VIENEU_RELEASE_TAG);

    if need_binary {
        let asset = current_platform_asset()?;
        let url = asset_download_url(&asset);
        on_progress(
            "downloading_binary",
            5,
            format!("Đang tải {}...", asset.file_name),
        );

        let resp = client
            .get(&url)
            .header(reqwest::header::USER_AGENT, "codex-hub-rs")
            .send()
            .await
            .map_err(|e| HubError::Upstream(format!("Không tải được VieNeu binary: {e}")))?;
        if !resp.status().is_success() {
            return Err(HubError::Upstream(format!(
                "GitHub trả mã lỗi {} khi tải {}",
                resp.status(),
                asset.file_name
            )));
        }

        let total_expected = resp.content_length().unwrap_or(0);
        let tmp_archive = tts_dir.join(format!(".{}.tmp", asset.file_name));
        let mut file = tokio::fs::File::create(&tmp_archive).await?;
        let mut hasher = Sha256::new();
        let mut downloaded = 0u64;
        let mut stream = resp.bytes_stream();

        while let Some(chunk_res) = stream.next().await {
            let chunk = chunk_res
                .map_err(|e| HubError::Upstream(format!("Lỗi nhận dữ liệu binary VieNeu: {e}")))?;
            hasher.update(&chunk);
            file.write_all(&chunk).await?;
            downloaded = downloaded.saturating_add(chunk.len() as u64);
            if let Some(ratio) = (downloaded * 35).checked_div(total_expected) {
                let pct = 5u8.saturating_add(ratio.min(35) as u8);
                on_progress(
                    "downloading_binary",
                    pct,
                    format!(
                        "Đang tải {} ({:.1}/{:.1} MB)",
                        asset.file_name,
                        downloaded as f64 / 1_048_576.0,
                        total_expected as f64 / 1_048_576.0
                    ),
                );
            }
        }
        file.flush().await?;
        drop(file);

        let actual_sha = to_hex_lower(&hasher.finalize());
        if let Err(err) = verify_sha256_hex(&actual_sha, asset.sha256_hex) {
            let _ = tokio::fs::remove_file(&tmp_archive).await;
            return Err(err);
        }

        on_progress(
            "extracting_binary",
            44,
            "Đang giải nén VieNeu-TTS-Rust...".to_string(),
        );

        let archive_clone = tmp_archive.clone();
        let dest_clone = tts_dir.to_path_buf();
        let is_zip = asset.is_zip;
        tokio::task::spawn_blocking(move || {
            extract_archive_safe(&archive_clone, &dest_clone, is_zip)
        })
        .await
        .map_err(|e| HubError::Internal(format!("Lỗi tác vụ giải nén VieNeu: {e}")))??;
        let _ = tokio::fs::remove_file(&tmp_archive).await;

        let bin_path = vieneu_binary_path(tts_dir);
        if !bin_path.is_file() {
            return Err(HubError::Upstream(format!(
                "Không tìm thấy tệp thực thi {} sau khi giải nén.",
                bin_path.display()
            )));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&bin_path, fs::Permissions::from_mode(0o755));
        }
        fs::write(tts_dir.join(".installed-version"), VIENEU_RELEASE_TAG)?;
        bytes_written = bytes_written.saturating_add(downloaded);
        binary_downloaded = true;
    }

    let mut model_downloaded = false;
    if !is_model_installed(tts_dir, &norm_model) {
        on_progress(
            "downloading_model",
            52,
            format!("Đang tải model VieNeu ({norm_model}) từ HuggingFace..."),
        );

        let before = dir_size_bytes(&tts_dir.join("models"));
        let bin = vieneu_binary_path(tts_dir);
        let mut cmd = tokio::process::Command::new(&bin);
        cmd.arg("download")
            .arg("--home")
            .arg(tts_dir)
            .arg("--model")
            .arg(&norm_model)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        #[cfg(target_os = "windows")]
        {
            cmd.creation_flags(hub_core::CREATE_NO_WINDOW);
        }

        let output = cmd
            .output()
            .await
            .map_err(|e| HubError::Upstream(format!("Không chạy được vieneu download: {e}")))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            let tail: String = format!("{stderr}\n{stdout}")
                .lines()
                .rev()
                .take(8)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join("\n");
            return Err(HubError::Upstream(format!(
                "Tải model VieNeu ({norm_model}) thất bại: {}",
                tail.trim()
            )));
        }

        let after = dir_size_bytes(&tts_dir.join("models"));
        bytes_written = bytes_written.saturating_add(after.saturating_sub(before));
        model_downloaded = true;
    }

    on_progress("ready", 100, "Sẵn sàng.".to_string());
    Ok((binary_downloaded, model_downloaded, bytes_written))
}

/// Giải nén `.tar.gz` hoặc `.zip` vào `dest`, chặn mọi đường dẫn thoát khỏi `dest`.
fn extract_archive_safe(archive_path: &Path, dest: &Path, is_zip: bool) -> Result<(), HubError> {
    if is_zip {
        let f = File::open(archive_path)?;
        let mut archive = zip::ZipArchive::new(f)
            .map_err(|e| HubError::Upstream(format!("Archive ZIP không hợp lệ: {e}")))?;
        for i in 0..archive.len() {
            let mut entry = archive
                .by_index(i)
                .map_err(|e| HubError::Upstream(format!("Lỗi đọc entry ZIP: {e}")))?;
            let raw_path = entry
                .enclosed_name()
                .ok_or_else(|| HubError::Upstream("ZIP chứa đường dẫn không an toàn.".into()))?;
            let rel = strip_single_top_dir(&raw_path);
            let Some(safe_rel) = validate_safe_archive_rel_path(&rel) else {
                continue;
            };
            let out_path = dest.join(safe_rel);
            if entry.is_dir() {
                fs::create_dir_all(&out_path)?;
                continue;
            }
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out_file = File::create(&out_path)?;
            io::copy(&mut entry, &mut out_file)?;
            out_file.flush()?;
        }
        return Ok(());
    }

    let f = File::open(archive_path)?;
    let gz = flate2::read::GzDecoder::new(f);
    let mut archive = tar::Archive::new(gz);
    for entry_res in archive
        .entries()
        .map_err(|e| HubError::Upstream(format!("Archive tar.gz không hợp lệ: {e}")))?
    {
        let mut entry =
            entry_res.map_err(|e| HubError::Upstream(format!("Lỗi đọc entry tar.gz: {e}")))?;
        let raw_path = entry
            .path()
            .map_err(|e| HubError::Upstream(format!("Đường dẫn entry tar lỗi: {e}")))?
            .into_owned();
        let entry_type = entry.header().entry_type();
        let rel = strip_single_top_dir(&raw_path);
        let Some(safe_rel) = validate_safe_archive_rel_path(&rel) else {
            continue;
        };
        let out_path = dest.join(&safe_rel);
        if entry_type.is_dir() {
            fs::create_dir_all(&out_path)?;
        } else if entry_type.is_file() {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out_file = File::create(&out_path)?;
            io::copy(&mut entry, &mut out_file)?;
            out_file.flush()?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(mode) = entry.header().mode() {
                    let _ =
                        fs::set_permissions(&out_path, fs::Permissions::from_mode(mode & 0o755));
                }
            }
        } else if entry_type.is_symlink() {
            // Chỉ giữ symlink dylib cục bộ bên trong `runtime/` để không làm hỏng loader macOS/Linux.
            #[cfg(unix)]
            if safe_rel.starts_with("runtime") {
                if let Ok(Some(target)) = entry.link_name() {
                    let is_relative_safe = !target.is_absolute()
                        && !target
                            .components()
                            .any(|c| matches!(c, Component::ParentDir));
                    if is_relative_safe {
                        if let Some(parent) = out_path.parent() {
                            fs::create_dir_all(parent)?;
                        }
                        let _ = fs::remove_file(&out_path);
                        let _ = std::os::unix::fs::symlink(target, &out_path);
                    }
                }
            }
        }
    }
    Ok(())
}

/// Bỏ thư mục cấp cao nhất nếu archive đóng gói dạng `vieneu-macos-arm64/vieneu`.
fn strip_single_top_dir(path: &Path) -> PathBuf {
    let mut comps = path.components();
    let first = comps.next();
    match first {
        Some(Component::Normal(top)) => {
            let top_str = top.to_string_lossy();
            let rest: PathBuf = comps.collect();
            if top_str.starts_with("vieneu-") && !rest.as_os_str().is_empty() {
                rest
            } else {
                path.to_path_buf()
            }
        }
        _ => path.to_path_buf(),
    }
}

#[derive(Deserialize)]
struct VoicesCatalogFile {
    #[serde(default)]
    presets: BTreeMap<String, VoicePresetMeta>,
}

#[derive(Deserialize)]
struct VoicePresetMeta {
    #[serde(default)]
    description: String,
    #[serde(default)]
    gender: String,
    #[serde(default)]
    region: String,
    #[serde(default)]
    style: String,
    #[serde(default)]
    featured: Option<u32>,
}

/// Đọc metadata nhẹ của danh mục giọng từ `<tts_dir>/assets/voices_v3_turbo.json`.
pub fn load_voices_catalog(tts_dir: &Path) -> Vec<TtsVoiceInfo> {
    let path = tts_dir.join("assets").join("voices_v3_turbo.json");
    let Ok(raw) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    parse_voices_catalog_json(&raw)
}

pub fn parse_voices_catalog_json(raw: &str) -> Vec<TtsVoiceInfo> {
    let Ok(file) = serde_json::from_str::<VoicesCatalogFile>(raw) else {
        return Vec::new();
    };
    let mut list: Vec<TtsVoiceInfo> = file
        .presets
        .into_iter()
        .map(|(name, m)| TtsVoiceInfo {
            id: name.clone(),
            name,
            gender: m.gender,
            region: m.region,
            style: m.style,
            description: m.description,
            featured: m.featured,
            is_custom: false,
        })
        .collect();
    list.sort_by(|a, b| match (a.featured, b.featured) {
        (Some(fa), Some(fb)) => fa.cmp(&fb).then_with(|| a.name.cmp(&b.name)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.name.cmp(&b.name),
    });
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_sha256_and_rejects_mismatch() {
        assert!(verify_sha256_hex("ABC123", "abc123").is_ok());
        assert!(verify_sha256_hex("deadbeef", "abc123").is_err());
    }

    #[test]
    fn rejects_archive_path_traversal() {
        assert!(validate_safe_archive_rel_path(Path::new("../evil")).is_none());
        assert!(validate_safe_archive_rel_path(Path::new("/etc/passwd")).is_none());
        assert!(validate_safe_archive_rel_path(Path::new("assets/../../evil")).is_none());
        assert_eq!(
            validate_safe_archive_rel_path(Path::new("./assets/voices.json")),
            Some(PathBuf::from("assets/voices.json"))
        );
    }

    #[test]
    fn parses_voices_catalog_and_orders_featured_first() {
        let json = r#"{
            "meta": {"count": 2},
            "default_voice": "Hải Đăng",
            "presets": {
                "Zebra": {"description": "Nam · Nam", "gender": "male", "region": "Nam", "style": "tu_nhien"},
                "Hải Đăng": {"description": "Nam · Bắc", "gender": "male", "region": "Bắc", "style": "tu_nhien", "featured": 1}
            }
        }"#;
        let voices = parse_voices_catalog_json(json);
        assert_eq!(voices.len(), 2);
        assert_eq!(voices[0].name, "Hải Đăng");
        assert_eq!(voices[0].featured, Some(1));
        assert_eq!(voices[1].name, "Zebra");
    }
}
