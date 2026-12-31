//! Quản lý tải, giải nén atomic, liệt kê và xóa gói model STT tại `~/.codex-hub/models/asr/`.

use flate2::read::GzDecoder;
use hub_core::{ensure_private_dir, HubError, SttModelPackInfo};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Thư mục con chứa model ASR dưới `~/.codex-hub/`.
pub const STT_MODELS_REL_DIR: &str = "models/asr";
pub const PACK_CORE: &str = "core";
pub const PACK_VI: &str = "vi";
pub const PACK_EN: &str = "en";

pub const FILE_SILERO_VAD: &str = "silero_vad.onnx";
pub const FILE_TINYLID: &str = "tinylid.bin";
pub const FILE_TINYPAR: &str = "tinypar.tpar";
pub const FILE_VI_MODEL: &str = "vi.tzf";
pub const FILE_EN_MODEL: &str = "en-es-it-pt.tzf";

/// Các gói model tải mặc định khi người dùng kích hoạt STT lần đầu.
pub const DEFAULT_STT_PACKS: &[&str] = &[PACK_CORE, PACK_VI, PACK_EN];

const HF_BASE_URL: &str = "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main";
const GH_RAW_BASE_URL: &str = "https://raw.githubusercontent.com/dkaraush/tinyasr/main/models";

#[derive(Debug, Clone)]
pub struct ModelPackSpec {
    pub id: &'static str,
    pub display_name: &'static str,
    pub languages: &'static [&'static str],
    pub required: bool,
    pub estimated_download_mb: u32,
    pub files: &'static [&'static str],
}

pub const STT_MODEL_PACKS: &[ModelPackSpec] = &[
    ModelPackSpec {
        id: PACK_CORE,
        display_name: "Core (Silero VAD + TinyLID + TinyPar)",
        languages: &[],
        required: true,
        estimated_download_mb: 7,
        files: &[FILE_SILERO_VAD, FILE_TINYLID, FILE_TINYPAR],
    },
    ModelPackSpec {
        id: PACK_VI,
        display_name: "Tiếng Việt (vi.tzf)",
        languages: &["vi"],
        required: false,
        estimated_download_mb: 36,
        files: &[FILE_VI_MODEL],
    },
    ModelPackSpec {
        id: PACK_EN,
        display_name: "Tiếng Anh / ES / IT / PT (en-es-it-pt.tzf)",
        languages: &["en", "es", "it", "pt"],
        required: false,
        estimated_download_mb: 31,
        files: &[FILE_EN_MODEL],
    },
];

/// Đường dẫn thư mục lưu model STT (`<hub_home>/models/asr`).
pub fn stt_models_dir(hub_home: &Path) -> PathBuf {
    hub_home.join(STT_MODELS_REL_DIR)
}

/// Tìm đặc tả gói model theo `id`.
pub fn find_pack_spec(pack_id: &str) -> Option<&'static ModelPackSpec> {
    let key = pack_id.trim().to_ascii_lowercase();
    STT_MODEL_PACKS.iter().find(|p| p.id == key)
}

/// Tìm gói model phục vụ cho một mã ngôn ngữ (`vi`, `en`, `es`, `it`, `pt`).
pub fn find_pack_for_language(lang: &str) -> Option<&'static ModelPackSpec> {
    let key = lang.trim().to_ascii_lowercase();
    let base = key.split(['-', '_']).next().unwrap_or(key.as_str());
    STT_MODEL_PACKS
        .iter()
        .find(|p| !p.required && p.languages.iter().any(|l| l.eq_ignore_ascii_case(base)))
}

/// Tính tổng dung lượng ổ đĩa (bytes) của `<hub_home>/models/asr/`.
pub fn compute_stt_models_disk_bytes(hub_home: &Path) -> u64 {
    let dir = stt_models_dir(hub_home);
    if !dir.is_dir() {
        return 0;
    }
    let Ok(entries) = fs::read_dir(&dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter_map(|e| e.metadata().ok())
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .sum()
}

/// Kiểm kê trạng thái cài đặt của toàn bộ gói model STT.
pub fn inspect_model_packs(hub_home: &Path) -> Vec<SttModelPackInfo> {
    let dir = stt_models_dir(hub_home);
    STT_MODEL_PACKS
        .iter()
        .map(|spec| {
            let mut installed = true;
            let mut size_bytes = 0u64;
            for f in spec.files {
                let p = dir.join(f);
                match fs::metadata(&p) {
                    Ok(meta) if meta.is_file() && meta.len() > 0 => {
                        size_bytes = size_bytes.saturating_add(meta.len());
                    }
                    _ => {
                        installed = false;
                    }
                }
            }
            SttModelPackInfo {
                id: spec.id.to_string(),
                display_name: spec.display_name.to_string(),
                languages: spec.languages.iter().map(|s| (*s).to_string()).collect(),
                required: spec.required,
                installed,
                size_bytes,
                estimated_download_mb: spec.estimated_download_mb,
                files: spec.files.iter().map(|s| (*s).to_string()).collect(),
            }
        })
        .collect()
}

/// Kiểm tra đã đủ tối thiểu gói lõi (`silero_vad` + `tinylid`) và ít nhất 1 gói ngôn ngữ chưa.
pub fn is_stt_ready(hub_home: &Path) -> bool {
    let dir = stt_models_dir(hub_home);
    let vad_ok = dir.join(FILE_SILERO_VAD).is_file();
    let lid_ok = dir.join(FILE_TINYLID).is_file();
    if !vad_ok || !lid_ok {
        return false;
    }
    STT_MODEL_PACKS.iter().any(|spec| {
        !spec.required
            && spec
                .files
                .iter()
                .all(|f| fs::metadata(dir.join(f)).is_ok_and(|m| m.is_file() && m.len() > 0))
    })
}

/// Danh sách các ngôn ngữ đã cài sẵn trên đĩa.
pub fn installed_languages(hub_home: &Path) -> Vec<String> {
    let mut langs = Vec::new();
    for info in inspect_model_packs(hub_home) {
        if info.installed && !info.required {
            for l in info.languages {
                if !langs.contains(&l) {
                    langs.push(l);
                }
            }
        }
    }
    langs
}

/// Tải một tệp `.gz` từ HuggingFace (fallback GitHub raw) và giải nén atomic ra `<models_dir>/<file_name>`.
pub async fn download_and_extract_model_file(
    client: &reqwest::Client,
    models_dir: &Path,
    file_name: &str,
) -> Result<u64, HubError> {
    ensure_private_dir(models_dir)?;
    let dest = models_dir.join(file_name);
    if fs::metadata(&dest).is_ok_and(|m| m.is_file() && m.len() > 0) {
        return Ok(0);
    }

    let urls = [
        format!("{HF_BASE_URL}/{file_name}.gz"),
        format!("{GH_RAW_BASE_URL}/{file_name}.gz"),
    ];
    let mut last_err = String::new();
    for url in &urls {
        match fetch_bytes(client, url).await {
            Ok(gz_bytes) => {
                let dest_clone = dest.clone();
                let written =
                    tokio::task::spawn_blocking(move || gunzip_atomic(&gz_bytes, &dest_clone))
                        .await
                        .map_err(|e| {
                            HubError::Internal(format!("Lỗi join giải nén model: {e}"))
                        })??;
                return Ok(written);
            }
            Err(err) => {
                last_err = format!("{url}: {err}");
                tracing::warn!("Tải model STT từ {url} thất bại, thử nguồn dự phòng: {err}");
            }
        }
    }
    Err(HubError::Upstream(format!(
        "Không thể tải model STT '{file_name}': {last_err}"
    )))
}

async fn fetch_bytes(client: &reqwest::Client, url: &str) -> Result<Vec<u8>, String> {
    let resp = client
        .get(url)
        .timeout(Duration::from_secs(180))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
    if bytes.is_empty() {
        return Err("Phản hồi rỗng (0 byte)".to_string());
    }
    Ok(bytes.to_vec())
}

fn gunzip_atomic(gz_bytes: &[u8], dest: &Path) -> Result<u64, HubError> {
    let parent = dest.parent().ok_or_else(|| {
        HubError::InvalidRequest("Đường dẫn lưu model STT không hợp lệ.".to_string())
    })?;
    ensure_private_dir(parent)?;
    let tmp_name = format!(
        ".{}.{}.tmp",
        dest.file_name().and_then(|n| n.to_str()).unwrap_or("model"),
        uuid::Uuid::new_v4().simple()
    );
    let tmp_path = parent.join(tmp_name);

    let mut decoder = GzDecoder::new(gz_bytes);
    let mut out = File::create(&tmp_path).map_err(|e| {
        HubError::Io(io::Error::new(
            e.kind(),
            format!("Không tạo được tệp tạm {}: {e}", tmp_path.display()),
        ))
    })?;
    let mut total = 0u64;
    let mut buf = [0u8; 64 * 1024];
    loop {
        match decoder.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                out.write_all(&buf[..n]).map_err(|e| {
                    let _ = fs::remove_file(&tmp_path);
                    HubError::Io(io::Error::new(
                        e.kind(),
                        format!("Lỗi ghi giải nén {}: {e}", tmp_path.display()),
                    ))
                })?;
                total = total.saturating_add(n as u64);
            }
            Err(e) => {
                let _ = fs::remove_file(&tmp_path);
                return Err(HubError::Upstream(format!(
                    "Lỗi giải nén gzip cho {}: {e}",
                    dest.display()
                )));
            }
        }
    }
    if let Err(e) = out.flush() {
        let _ = fs::remove_file(&tmp_path);
        return Err(HubError::Io(io::Error::new(
            e.kind(),
            format!("Lỗi flush model tạm: {e}"),
        )));
    }
    drop(out);

    if total == 0 {
        let _ = fs::remove_file(&tmp_path);
        return Err(HubError::Upstream(format!(
            "Tệp model giải nén rỗng: {}",
            dest.display()
        )));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600));
    }

    fs::rename(&tmp_path, dest).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        if e.kind() == io::ErrorKind::PermissionDenied {
            HubError::Io(io::Error::new(
                e.kind(),
                format!("Không có quyền ghi model STT {}: {e}", dest.display()),
            ))
        } else {
            HubError::Io(io::Error::new(
                e.kind(),
                format!("Không đổi tên atomic {}: {e}", dest.display()),
            ))
        }
    })?;
    Ok(total)
}

/// Xóa toàn bộ tệp của một gói model. Trả về `true` nếu có ít nhất 1 tệp đã được xóa.
pub fn delete_model_pack(hub_home: &Path, pack_id: &str) -> Result<bool, HubError> {
    let spec = find_pack_spec(pack_id).ok_or_else(|| {
        HubError::InvalidRequest(format!("Gói model STT '{pack_id}' không hợp lệ."))
    })?;
    let dir = stt_models_dir(hub_home);
    let mut removed = false;
    for f in spec.files {
        let p = dir.join(f);
        if p.is_file() {
            fs::remove_file(&p)?;
            removed = true;
        }
    }
    Ok(removed)
}
