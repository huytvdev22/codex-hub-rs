//! Đính kèm ảnh và tệp tài liệu trong lượt text turn trên Gemini Web, kèm chờ upload settle.

use crate::selectors::{
    GEMINI_ANY_FILE_INPUT, GEMINI_ATTACHMENT_LOADING, GEMINI_ATTACHMENT_PREVIEW,
    GEMINI_DOCUMENT_FILE_INPUT, GEMINI_ERROR_BANNER, GEMINI_IMAGE_FILE_INPUT,
    GEMINI_OPEN_MENU_OVERLAY, GEMINI_SEND_BUTTON, GEMINI_UPLOAD_AND_TOOLS_BUTTON,
};
use hub_cdp::{
    attach_in_memory_files, CdpPageSession, FileAttachMode, HumanInteractionDriver, InMemoryFile,
};
use hub_core::{HubError, NormalizedDocumentAttachment};
use regex::Regex;
use serde::Deserialize;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const MAX_GEMINI_IMAGES: usize = 3;
const MAX_GEMINI_DOCUMENTS: usize = 2;
const INPUT_MOUNT_WAIT_TIMEOUT: Duration = Duration::from_millis(2_500);
const DEFAULT_UPLOAD_SETTLEMENT_TIMEOUT: Duration = Duration::from_secs(30);
const UPLOAD_PREVIEW_GRACE_TIMEOUT: Duration = Duration::from_millis(2_500);

/// Kết quả đính kèm tệp/ảnh cho một text turn Gemini.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AttachmentOutcome {
    pub images_attached: usize,
    pub documents_attached: usize,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UploadSettlementSnapshot {
    has_preview: bool,
    preview_count: usize,
    still_loading: bool,
    send_disabled: bool,
    fatal_error: Option<String>,
}

fn is_image_attachment(doc: &NormalizedDocumentAttachment) -> bool {
    doc.kind.as_deref() == Some("input_image")
        || doc
            .mime_type
            .trim()
            .to_ascii_lowercase()
            .starts_with("image/")
}

fn is_upload_error_message(text: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(
            r"(?i)error|fail|unable|unsupported|too large|limit|exceed|lỗi|thất bại|không thể|quá lớn|vượt quá",
        )
        .expect("static regex valid")
    });
    re.is_match(text)
}

/// Phân tách ảnh & tài liệu trong `documents` rồi đính kèm đúng `<input type="file">`,
/// tự mở menu `Upload & tools` nếu input chưa mount và chờ trạng thái loading hoàn tất.
pub async fn attach_turn_documents(
    session: &CdpPageSession,
    driver: &HumanInteractionDriver,
    documents: &[NormalizedDocumentAttachment],
) -> Result<AttachmentOutcome, HubError> {
    if documents.is_empty() {
        return Ok(AttachmentOutcome::default());
    }

    let mut image_files: Vec<InMemoryFile> = Vec::new();
    let mut doc_files: Vec<InMemoryFile> = Vec::new();
    for doc in documents {
        if is_image_attachment(doc) {
            if image_files.len() < MAX_GEMINI_IMAGES {
                image_files.push(InMemoryFile::from(doc));
            }
        } else if doc_files.len() < MAX_GEMINI_DOCUMENTS {
            doc_files.push(InMemoryFile::from(doc));
        }
    }

    let mut outcome = AttachmentOutcome::default();

    if !image_files.is_empty() {
        let attached = attach_group(
            session,
            driver,
            GEMINI_IMAGE_FILE_INPUT,
            Some(GEMINI_ANY_FILE_INPUT),
            &image_files,
            "ảnh",
        )
        .await?;
        outcome.images_attached = attached;
    }

    if !doc_files.is_empty() {
        match attach_group(
            session,
            driver,
            GEMINI_DOCUMENT_FILE_INPUT,
            Some(GEMINI_ANY_FILE_INPUT),
            &doc_files,
            "tệp đính kèm",
        )
        .await
        {
            Ok(attached) => {
                outcome.documents_attached = attached;
            }
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "Không thể đính kèm tài liệu văn bản lên Gemini; sẽ dùng fallback prompt nếu có"
                );
            }
        }
    }

    Ok(outcome)
}

/// Đính kèm một tệp tài liệu bắt buộc (ví dụ `prompt-content.txt` cho prompt vượt ngưỡng),
/// tự fallback sang `GEMINI_ANY_FILE_INPUT` và **không nuốt lỗi** nếu upload thất bại.
pub async fn attach_required_document(
    session: &CdpPageSession,
    driver: &HumanInteractionDriver,
    doc: &NormalizedDocumentAttachment,
) -> Result<usize, HubError> {
    let files = [InMemoryFile::from(doc)];
    attach_group(
        session,
        driver,
        GEMINI_DOCUMENT_FILE_INPUT,
        Some(GEMINI_ANY_FILE_INPUT),
        &files,
        "tệp đính kèm",
    )
    .await
}

async fn attach_group(
    session: &CdpPageSession,
    driver: &HumanInteractionDriver,
    input_selector: &str,
    fallback_selector: Option<&str>,
    files: &[InMemoryFile],
    kind_label: &str,
) -> Result<usize, HubError> {
    if files.is_empty() {
        return Ok(0);
    }

    let previews_before = count_attachment_previews(session).await;
    let mut opened_menu = false;
    let mut chosen_selector = input_selector;
    if !has_input_selector(session, input_selector).await {
        if driver
            .click_selector(
                session,
                GEMINI_UPLOAD_AND_TOOLS_BUTTON,
                Duration::from_secs(3),
            )
            .await
            .is_ok()
        {
            opened_menu = true;
            let _ =
                wait_for_input_selector(session, input_selector, INPUT_MOUNT_WAIT_TIMEOUT).await;
        }
        if !has_input_selector(session, input_selector).await {
            if let Some(fb) = fallback_selector {
                if has_input_selector(session, fb).await {
                    chosen_selector = fb;
                }
            }
        }
    }

    let mut attached = match attach_in_memory_files(
        session,
        chosen_selector,
        files,
        FileAttachMode::DataTransfer,
        Duration::from_secs(5),
    )
    .await
    {
        Ok(count) => count,
        Err(err) => {
            if opened_menu || is_menu_overlay_open(session).await {
                close_menu_overlay(session).await;
            }
            return Err(err);
        }
    };

    if opened_menu || is_menu_overlay_open(session).await {
        close_menu_overlay(session).await;
    }

    if attached > 0 {
        let saw_new_preview = wait_for_upload_settlement(
            session,
            DEFAULT_UPLOAD_SETTLEMENT_TIMEOUT,
            kind_label,
            previews_before,
        )
        .await?;

        // Nếu gắn vào input có sẵn (`!opened_menu`) mà sau 2.5s không thấy preview mới tăng lên
        // (input cũ trên SPA bị stale hoặc mất listener), chủ động mở menu `Upload & tools` để mount
        // input tươi rồi gắn lại đúng 1 lần.
        if !opened_menu && !saw_new_preview {
            tracing::warn!(
                kind = kind_label,
                selector = chosen_selector,
                previews_before,
                "Không thấy preview mới sau khi gắn vào input có sẵn; mở Upload & tools để thử lại 1 lần"
            );
            let mut retry_opened = false;
            if driver
                .click_selector(
                    session,
                    GEMINI_UPLOAD_AND_TOOLS_BUTTON,
                    Duration::from_secs(3),
                )
                .await
                .is_ok()
            {
                retry_opened = true;
                let _ = wait_for_input_selector(session, input_selector, INPUT_MOUNT_WAIT_TIMEOUT)
                    .await;
            }
            let retry_selector = if has_input_selector(session, input_selector).await {
                input_selector
            } else if let Some(fb) = fallback_selector {
                if has_input_selector(session, fb).await {
                    fb
                } else {
                    chosen_selector
                }
            } else {
                chosen_selector
            };
            let retry_res = attach_in_memory_files(
                session,
                retry_selector,
                files,
                FileAttachMode::DataTransfer,
                Duration::from_secs(5),
            )
            .await;
            if retry_opened || is_menu_overlay_open(session).await {
                close_menu_overlay(session).await;
            }
            if let Ok(retry_count) = retry_res {
                attached = retry_count;
                if attached > 0 {
                    let _ = wait_for_upload_settlement(
                        session,
                        DEFAULT_UPLOAD_SETTLEMENT_TIMEOUT,
                        kind_label,
                        previews_before,
                    )
                    .await?;
                }
            }
        }
    }
    Ok(attached)
}

async fn count_attachment_previews(session: &CdpPageSession) -> usize {
    let preview_sel = serde_json::to_string(GEMINI_ATTACHMENT_PREVIEW).unwrap_or_default();
    session
        .eval_read_state::<usize>(&format!("document.querySelectorAll({preview_sel}).length"))
        .await
        .unwrap_or(0)
}

async fn has_input_selector(session: &CdpPageSession, selector: &str) -> bool {
    let sel_json = serde_json::to_string(selector).unwrap_or_default();
    session
        .eval_read_state::<bool>(&format!("Boolean(document.querySelector({sel_json}))"))
        .await
        .unwrap_or(false)
}

async fn wait_for_input_selector(
    session: &CdpPageSession,
    selector: &str,
    timeout: Duration,
) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if has_input_selector(session, selector).await {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn is_menu_overlay_open(session: &CdpPageSession) -> bool {
    let sel_json = serde_json::to_string(GEMINI_OPEN_MENU_OVERLAY).unwrap_or_default();
    session
        .eval_read_state::<bool>(&format!("Boolean(document.querySelector({sel_json}))"))
        .await
        .unwrap_or(false)
}

async fn close_menu_overlay(session: &CdpPageSession) {
    let _ = session
        .dispatch_key_event(
            "keyDown",
            "Escape",
            "Escape",
            Some(27),
            None,
            Duration::from_millis(500),
        )
        .await;
    let _ = session
        .dispatch_key_event(
            "keyUp",
            "Escape",
            "Escape",
            Some(27),
            None,
            Duration::from_millis(500),
        )
        .await;
}

/// Chờ Gemini xử lý tệp/ảnh đính kèm hoàn tất (`!still_loading && !send_disabled`).
/// Trả về `Ok(true)` nếu thấy số lượng preview tăng lên so với `previews_before` và đã settle,
/// hoặc `Ok(false)` nếu hết 2.5s grace mà không thấy preview mới nhưng UI cũng không bận.
pub async fn wait_for_upload_settlement(
    session: &CdpPageSession,
    timeout: Duration,
    kind_label: &str,
    previews_before: usize,
) -> Result<bool, HubError> {
    tokio::time::sleep(Duration::from_millis(120)).await;
    let start = Instant::now();
    let deadline = start + timeout;
    let mut last_state = UploadSettlementSnapshot {
        has_preview: false,
        preview_count: 0,
        still_loading: false,
        send_disabled: false,
        fatal_error: None,
    };

    loop {
        if let Ok(snap) = read_upload_settlement_snapshot(session).await {
            if let Some(err_text) = snap.fatal_error.as_deref() {
                if is_upload_error_message(err_text) {
                    return Err(HubError::Upstream(format!(
                        "Gemini báo lỗi khi tải {kind_label} lên: {err_text}"
                    )));
                }
            }

            let has_new_preview = snap.preview_count > previews_before;
            let settled_with_preview =
                has_new_preview && !snap.still_loading && !snap.send_disabled;
            let grace_passed_without_busy = !has_new_preview
                && !snap.still_loading
                && !snap.send_disabled
                && start.elapsed() >= UPLOAD_PREVIEW_GRACE_TIMEOUT;
            last_state = snap;
            if settled_with_preview {
                return Ok(true);
            }
            if grace_passed_without_busy {
                return Ok(false);
            }
        }

        if Instant::now() >= deadline {
            return Err(HubError::Upstream(format!(
                "Quá thời gian chờ tải {kind_label} lên Gemini (hasPreview={}, previewCount={}, previewsBefore={}, stillLoading={}, sendDisabled={})",
                last_state.has_preview,
                last_state.preview_count,
                previews_before,
                last_state.still_loading,
                last_state.send_disabled
            )));
        }

        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

async fn read_upload_settlement_snapshot(
    session: &CdpPageSession,
) -> Result<UploadSettlementSnapshot, HubError> {
    let preview_sel = serde_json::to_string(GEMINI_ATTACHMENT_PREVIEW).unwrap_or_default();
    let loading_sel = serde_json::to_string(GEMINI_ATTACHMENT_LOADING).unwrap_or_default();
    let send_sel = serde_json::to_string(GEMINI_SEND_BUTTON).unwrap_or_default();
    let err_sel = serde_json::to_string(GEMINI_ERROR_BANNER).unwrap_or_default();

    let js = format!(
        r#"(() => {{
  const isVisible = (el) => {{
    if (!el) return false;
    const r = el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) return false;
    const st = getComputedStyle(el);
    return st.display !== 'none' && st.visibility !== 'hidden';
  }};
  let fatalError = null;
  for (const node of document.querySelectorAll({err_sel})) {{
    if (!isVisible(node)) continue;
    const txt = (node.innerText || node.textContent || '').replace(/\s+/g, ' ').trim();
    if (txt) {{
      fatalError = txt.slice(0, 240);
      break;
    }}
  }}
  const previewCount = document.querySelectorAll({preview_sel}).length;
  const hasPreview = previewCount > 0;
  const stillLoading = Array.from(document.querySelectorAll({loading_sel})).some(isVisible)
    || Boolean(document.querySelector({loading_sel}));
  const sendBtn = Array.from(document.querySelectorAll({send_sel})).find(isVisible)
    || document.querySelector({send_sel});
  const sendDisabled = Boolean(
    sendBtn && (sendBtn.disabled || sendBtn.getAttribute('aria-disabled') === 'true')
  );
  return {{ hasPreview, previewCount, stillLoading, sendDisabled, fatalError }};
}})()"#
    );

    session.eval_read_state(&js).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_image_vs_document_attachments() {
        let img_by_kind = NormalizedDocumentAttachment {
            name: "shot.png".into(),
            mime_type: "application/octet-stream".into(),
            bytes: vec![1, 2, 3],
            kind: Some("input_image".into()),
            original_chars: None,
        };
        let img_by_mime = NormalizedDocumentAttachment {
            name: "pic.webp".into(),
            mime_type: "image/webp".into(),
            bytes: vec![1, 2, 3],
            kind: None,
            original_chars: None,
        };
        let txt_doc = NormalizedDocumentAttachment {
            name: "history.txt".into(),
            mime_type: "text/plain".into(),
            bytes: b"hello".to_vec(),
            kind: None,
            original_chars: Some(5),
        };
        assert!(is_image_attachment(&img_by_kind));
        assert!(is_image_attachment(&img_by_mime));
        assert!(!is_image_attachment(&txt_doc));
    }

    #[test]
    fn matches_upload_error_messages_en_and_vi() {
        assert!(is_upload_error_message("File too large to upload"));
        assert!(is_upload_error_message(
            "Không thể tải tệp lên: vượt quá giới hạn"
        ));
        assert!(!is_upload_error_message("Upload ready"));
    }

    #[test]
    fn gemini_file_inputs_exclude_folder_pickers_and_separate_image_selector() {
        assert!(!GEMINI_IMAGE_FILE_INPUT.contains(','));
        assert!(GEMINI_IMAGE_FILE_INPUT.contains("[accept*=\"image\"]"));
        for sel in [
            GEMINI_IMAGE_FILE_INPUT,
            GEMINI_DOCUMENT_FILE_INPUT,
            GEMINI_ANY_FILE_INPUT,
        ] {
            assert!(
                sel.contains(":not([webkitdirectory])"),
                "thiếu webkitdirectory: {sel}"
            );
            assert!(sel.contains(":not([directory])"), "thiếu directory: {sel}");
            assert!(
                sel.contains(":not([mozdirectory])"),
                "thiếu mozdirectory: {sel}"
            );
        }
    }
}
