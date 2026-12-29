//! Đính kèm tệp in-memory 2 lớp: `DataTransfer` thuần bộ nhớ và fallback `DOM.setFileInputFiles`.

use crate::session::CdpPageSession;
use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine};
use hub_core::{ensure_private_dir, HubError, NormalizedDocumentAttachment};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;
use uuid::Uuid;

/// Tệp đính kèm giữ trực tiếp trong bộ nhớ.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InMemoryFile {
    pub name: String,
    pub mime_type: String,
    pub bytes: Vec<u8>,
}

impl From<&NormalizedDocumentAttachment> for InMemoryFile {
    fn from(doc: &NormalizedDocumentAttachment) -> Self {
        Self {
            name: doc.name.clone(),
            mime_type: doc.mime_type.clone(),
            bytes: doc.bytes.clone(),
        }
    }
}

/// Chế độ đính kèm tệp vào `<input type="file">`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileAttachMode {
    /// Ưu tiên: tạo `File` + `DataTransfer` trực tiếp trong RAM trình duyệt (0 file trên đĩa).
    DataTransfer,
    /// Fallback: ghi file tạm quyền `0600` trong `temp_dir`, gọi `DOM.setFileInputFiles`, tự xóa ngay sau khi gắn.
    CdpFileInput { temp_dir: PathBuf },
}

struct TempAttachDirGuard {
    dir: PathBuf,
}

impl Drop for TempAttachDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Đính kèm danh sách tệp in-memory vào `<input type="file">` khớp `input_selector`.
/// Trả về số lượng file thực tế nằm trong `input.files`.
pub async fn attach_in_memory_files(
    session: &CdpPageSession,
    input_selector: &str,
    files: &[InMemoryFile],
    mode: FileAttachMode,
    timeout: Duration,
) -> Result<usize, HubError> {
    if files.is_empty() {
        return Ok(0);
    }

    if session.is_webview() {
        return attach_via_data_transfer(session, input_selector, files, timeout).await;
    }

    match mode {
        FileAttachMode::DataTransfer => {
            attach_via_data_transfer(session, input_selector, files, timeout).await
        }
        FileAttachMode::CdpFileInput { temp_dir } => {
            attach_via_cdp_file_input(session, input_selector, files, temp_dir, timeout).await
        }
    }
}

fn build_data_transfer_attach_js(sel_json: &str, payload_json: &str) -> String {
    format!(
        r#"(() => {{
  const isFolderPicker = (el) => Boolean(
    el.webkitdirectory
      || el.hasAttribute('webkitdirectory')
      || el.hasAttribute('directory')
      || el.hasAttribute('mozdirectory')
  );
  const candidates = Array.from(document.querySelectorAll({sel_json})).filter(
    (el) => el && el.isConnected && !isFolderPicker(el)
  );
  const defs = {payload_json};
  const allImages = defs.length > 0 && defs.every((d) => String(d.mimeType || '').toLowerCase().startsWith('image/'));
  let preferred = candidates;
  if (allImages) {{
    const imgInputs = candidates.filter((el) => {{
      const acc = String(el.getAttribute('accept') || '').toLowerCase();
      return acc.includes('image') && !el.hasAttribute('capture');
    }});
    if (imgInputs.length > 0) {{
      preferred = imgInputs;
    }} else {{
      const nonCapture = candidates.filter((el) => !el.hasAttribute('capture'));
      if (nonCapture.length > 0) preferred = nonCapture;
    }}
  }} else {{
    const nonCapture = candidates.filter((el) => !el.hasAttribute('capture'));
    if (nonCapture.length > 0) preferred = nonCapture;
  }}
  const input = preferred.length > 0 ? preferred[preferred.length - 1] : null;
  if (!input) return -1;
  const dt = new DataTransfer();
  for (const def of defs) {{
    const binary = atob(def.b64);
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i += 1) {{
      bytes[i] = binary.charCodeAt(i);
    }}
    const file = new File([bytes], def.name, {{ type: def.mimeType || 'application/octet-stream' }});
    dt.items.add(file);
  }}
  try {{ input.value = ''; }} catch {{}}
  input.files = dt.files;
  // Chụp số tệp đã gán TRƯỚC khi bắn `change`, vì SPA (vd Gemini) có thể đọc xong và reset `input.value = ''` đồng bộ ngay trong handler.
  const assignedCount = input.files ? input.files.length : 0;
  if (assignedCount > 0) {{
    input.dispatchEvent(new Event('input', {{ bubbles: true }}));
    input.dispatchEvent(new Event('change', {{ bubbles: true }}));
  }}
  return assignedCount;
}})()"#
    )
}

async fn attach_via_data_transfer(
    session: &CdpPageSession,
    input_selector: &str,
    files: &[InMemoryFile],
    timeout: Duration,
) -> Result<usize, HubError> {
    let sel_json = serde_json::to_string(input_selector)
        .map_err(|e| HubError::Internal(format!("Serialize selector lỗi: {e}")))?;

    let payload: Vec<Value> = files
        .iter()
        .map(|f| {
            json!({
                "name": f.name,
                "mimeType": f.mime_type,
                "b64": BASE64_STANDARD.encode(&f.bytes),
            })
        })
        .collect();
    let payload_json = serde_json::to_string(&payload)
        .map_err(|e| HubError::Internal(format!("Serialize files lỗi: {e}")))?;

    let script = build_data_transfer_attach_js(&sel_json, &payload_json);

    let attached_count: i64 = session.eval_json(&script, timeout).await?;
    if attached_count < 0 {
        return Err(HubError::Upstream(format!(
            "Không tìm thấy thẻ input file: {input_selector}"
        )));
    }
    Ok(attached_count as usize)
}

async fn attach_via_cdp_file_input(
    session: &CdpPageSession,
    input_selector: &str,
    files: &[InMemoryFile],
    base_temp_dir: PathBuf,
    timeout: Duration,
) -> Result<usize, HubError> {
    let run_dir = base_temp_dir.join(format!("attach-{}", Uuid::new_v4()));
    ensure_private_dir(&run_dir)?;
    let _guard = TempAttachDirGuard {
        dir: run_dir.clone(),
    };

    let mut temp_paths = Vec::with_capacity(files.len());
    for (idx, file) in files.iter().enumerate() {
        let safe_name = sanitize_temp_filename(&file.name, idx);
        let full_path = run_dir.join(safe_name);
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut handle = opts.open(&full_path)?;
        handle.write_all(&file.bytes)?;
        handle.sync_all()?;
        temp_paths.push(full_path.to_string_lossy().to_string());
    }

    let doc = session
        .send_with_timeout("DOM.getDocument", json!({ "depth": 1 }), timeout)
        .await?;
    let root_node_id = doc
        .get("root")
        .and_then(|r| r.get("nodeId"))
        .and_then(Value::as_u64)
        .ok_or_else(|| HubError::Upstream("DOM.getDocument thiếu root.nodeId".into()))?;

    let qres = session
        .send_with_timeout(
            "DOM.querySelector",
            json!({
                "nodeId": root_node_id,
                "selector": input_selector,
            }),
            timeout,
        )
        .await?;
    let node_id = qres
        .get("nodeId")
        .and_then(Value::as_u64)
        .filter(|&id| id > 0)
        .ok_or_else(|| {
            HubError::Upstream(format!(
                "Không tìm thấy input file qua DOM: {input_selector}"
            ))
        })?;

    session
        .send_with_timeout(
            "DOM.setFileInputFiles",
            json!({
                "nodeId": node_id,
                "files": temp_paths,
            }),
            timeout,
        )
        .await?;

    Ok(files.len())
}

fn sanitize_temp_filename(raw: &str, idx: usize) -> String {
    let base = std::path::Path::new(raw)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("attachment.bin");
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        format!("attachment-{idx}.bin")
    } else {
        format!("{idx}-{cleaned}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_traversal_in_attachment_names() {
        assert_eq!(
            sanitize_temp_filename("../../evil/file name.txt", 2),
            "2-file_name.txt"
        );
    }

    #[test]
    fn data_transfer_js_captures_assigned_count_before_change_event() {
        let js = build_data_transfer_attach_js("\"input[type=\\\"file\\\"]\"", "[]");
        let assign_idx = js.find("const assignedCount =").expect("assignedCount");
        let change_idx = js.find("new Event('change'").expect("change event");
        assert!(assign_idx < change_idx);
        assert!(js.contains("preferred[preferred.length - 1]"));
        assert!(js.contains("return assignedCount;"));
    }

    #[test]
    fn data_transfer_js_excludes_folder_pickers_and_prefers_image_accept() {
        let js = build_data_transfer_attach_js(
            "\"input[type=\\\"file\\\"]\"",
            r#"[{"name":"shot.png","mimeType":"image/png","b64":""}]"#,
        );
        assert!(js.contains("el.webkitdirectory"));
        assert!(js.contains("hasAttribute('webkitdirectory')"));
        assert!(js.contains("hasAttribute('directory')"));
        assert!(js.contains("hasAttribute('mozdirectory')"));
        assert!(js.contains("acc.includes('image')"));
        assert!(js.contains("!el.hasAttribute('capture')"));
    }
}
