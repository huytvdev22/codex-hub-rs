//! Quan sát DOM câu trả lời Gemini Web kèm loại bỏ khối suy nghĩ, cứu hộ clipboard & fallback Markdown.

use crate::selectors::{
    GEMINI_ASSISTANT_MESSAGE, GEMINI_ASSISTANT_RESPONSE, GEMINI_CODE_BLOCK,
    GEMINI_CODE_COPY_BUTTON, GEMINI_ERROR_BANNER, GEMINI_FOOTER_COPY_BUTTON, GEMINI_REDO_BUTTON,
    GEMINI_STOP_BUTTON, GEMINI_THINKING_ACTIVITY, GEMINI_THINKING_CONTAINERS,
    GEMINI_USAGE_LIMIT_BANNER, GEMINI_USAGE_LIMIT_BANNER_SR_TEXT, GEMINI_USAGE_LIMIT_BANNER_TEXT,
};
use crate::url::detect_gemini_signed_out_dom;
use crate::usage_limit::{detect_gemini_limit_reached_error, extract_reset_at_hint};
use hub_cdp::{
    clear_salvaged_clipboard, read_salvaged_clipboard, CdpPageSession, GenerationNetworkTracker,
};
use hub_core::{HubError, ProviderId};
use hub_protocol::html_to_clean_markdown;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Chuẩn hóa văn bản lấy được từ nút Copy của Gemini (bỏ escape dư và đảm bảo fence đúng chuẩn).
pub fn normalize_copied_gemini_snippet(raw: &str) -> String {
    static ESCAPED_WRAP: OnceLock<Regex> = OnceLock::new();
    static ESCAPED_TAG: OnceLock<Regex> = OnceLock::new();
    let esc_wrap = ESCAPED_WRAP.get_or_init(|| Regex::new(r"(?i)\\`").expect("static regex"));
    let esc_tag =
        ESCAPED_TAG.get_or_init(|| Regex::new(r"(?i)\\(</?webResponse>)").expect("static regex"));

    let mut trimmed = raw.trim().to_string();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.starts_with("\\````markdown")
        || trimmed.contains("\\<webResponse>")
        || trimmed.contains("\\</webResponse>")
    {
        trimmed = esc_wrap.replace_all(&trimmed, "`").to_string();
        trimmed = esc_tag.replace_all(&trimmed, "$1").to_string();
    }

    if let Some(rest) = trimmed.strip_prefix("markdown\n") {
        if rest.trim_start().starts_with("<webResponse") {
            let inner = rest.trim();
            return format!("````markdown\n{inner}\n````");
        }
    }
    if let Some(rest) = trimmed.strip_prefix("markdown\r\n") {
        if rest.trim_start().starts_with("<webResponse") {
            let inner = rest.trim();
            return format!("````markdown\n{inner}\n````");
        }
    }
    if trimmed.starts_with("<webResponse") {
        return format!("````markdown\n{trimmed}\n````");
    }
    trimmed
}

/// Chọn nguồn tốt nhất giữa kết quả clipboard salvage và Markdown bóc từ DOM
/// (theo chuẩn `gemini-clipboard-salvage.ts`: nếu `dom_markdown` chứa đủ `<webResponse>...</webResponse>`
/// mà `clipboard` bị mất/cụt thì ưu tiên `dom-markdown`).
pub fn select_preferred_gemini_response(
    copied_markdown: Option<&str>,
    dom_markdown: &str,
) -> (String, &'static str) {
    let clean_copied = copied_markdown
        .map(normalize_copied_gemini_snippet)
        .unwrap_or_default();
    let clean_dom = normalize_copied_gemini_snippet(dom_markdown);
    if clean_copied.trim().is_empty() {
        return (clean_dom, "dom-markdown");
    }

    let dom_has_envelope =
        clean_dom.contains("<webResponse>") && clean_dom.contains("</webResponse>");
    let copied_has_envelope =
        clean_copied.contains("<webResponse>") && clean_copied.contains("</webResponse>");

    if dom_has_envelope && !copied_has_envelope {
        return (clean_dom, "dom-markdown");
    }

    (clean_copied, "clipboard-copy")
}

/// Dựng script chọn nút Copy an toàn cho phản hồi cuối cùng (tách riêng `codeCopyBtn` và `footerCopyBtn`,
/// lọc `isVisible` thật, chỉ dùng `codeCopyBtn` khi có đúng 1 code block ngoài cùng và không có SVG preview).
pub(crate) fn build_copy_click_js() -> String {
    let resp_sel = serde_json::to_string(GEMINI_ASSISTANT_RESPONSE).unwrap_or_default();
    let code_block_sel = serde_json::to_string(GEMINI_CODE_BLOCK).unwrap_or_default();
    let code_copy_sel = serde_json::to_string(GEMINI_CODE_COPY_BUTTON).unwrap_or_default();
    let footer_copy_sel = serde_json::to_string(GEMINI_FOOTER_COPY_BUTTON).unwrap_or_default();

    format!(
        r#"(() => {{
  const isVisible = (el) => {{
    if (!el) return false;
    const rect = el.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return false;
    const st = getComputedStyle(el);
    return st.display !== 'none' && st.visibility !== 'hidden' && st.opacity !== '0';
  }};

  const responses = Array.from(document.querySelectorAll({resp_sel}));
  const latestResp = responses.length > 0 ? responses[responses.length - 1] : null;
  if (!latestResp) return {{ clicked: false, usedCodeCopy: false, singleCodeBlock: false }};

  const panel = latestResp.querySelector('message-content .markdown-main-panel')
    || latestResp.querySelector('message-content')
    || latestResp.querySelector('[data-model-response-turn-id]')
    || latestResp;

  const outerCodeBlocks = Array.from(panel.querySelectorAll({code_block_sel}))
    .filter((el) => !el.parentElement || !el.parentElement.closest('code-block, div[data-testid="code-block"]'));
  const hasSvgPreview = Array.from(panel.querySelectorAll('svg')).some((s) => {{
    if (s.closest('button, mat-icon, gem-icon-button')) return false;
    return s.getBoundingClientRect().width >= 20;
  }}) || Boolean(panel.querySelector('.svg-preview, iframe'));
  const singleCodeBlock = outerCodeBlocks.length === 1 && !hasSvgPreview;

  const visibleCodeBtns = Array.from(panel.querySelectorAll({code_copy_sel})).filter(isVisible);
  const visibleFooterBtns = Array.from(latestResp.querySelectorAll({footer_copy_sel}))
    .filter((btn) => isVisible(btn) && !btn.closest('code-block, div[data-testid="code-block"], pre'));

  let target = null;
  let usedCodeCopy = false;
  if (singleCodeBlock && visibleCodeBtns.length > 0) {{
    target = visibleCodeBtns[visibleCodeBtns.length - 1];
    usedCodeCopy = true;
  }} else if (visibleFooterBtns.length > 0) {{
    target = visibleFooterBtns[visibleFooterBtns.length - 1];
  }} else if (visibleCodeBtns.length > 0) {{
    target = visibleCodeBtns[visibleCodeBtns.length - 1];
    usedCodeCopy = true;
  }}

  if (target && typeof target.click === 'function') {{
    target.click();
    return {{ clicked: true, usedCodeCopy, singleCodeBlock, codeBlocks: outerCodeBlocks.length, hasSvgPreview }};
  }}
  return {{ clicked: false, usedCodeCopy: false, singleCodeBlock, codeBlocks: outerCodeBlocks.length, hasSvgPreview }};
}})()"#
    )
}

/// Ảnh chụp trạng thái DOM trước khi gửi prompt để nhận diện chính xác câu trả lời mới.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiResponseBaseline {
    pub response_count: usize,
    pub latest_text: String,
}

/// Kết quả quan sát câu trả lời hoàn tất.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeminiObservedOutput {
    pub raw_response: String,
    pub extraction_source: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DomStatusSnapshot {
    response_count: usize,
    is_generating: bool,
    is_busy: bool,
    is_thinking: bool,
    thought_signature: String,
    has_copy_control: bool,
    raw_html: String,
    raw_text: String,
    limit_banner_text: Option<String>,
    error_banner_text: Option<String>,
}

/// Chụp baseline trước khi nhấn Send.
pub async fn capture_response_baseline(
    session: &CdpPageSession,
) -> Result<GeminiResponseBaseline, HubError> {
    let snap = read_dom_status(session).await?;
    Ok(GeminiResponseBaseline {
        response_count: snap.response_count,
        latest_text: snap.raw_text,
    })
}

/// Theo dõi DOM cho tới khi Gemini hoàn tất câu trả lời (hoặc phát hiện limit / auth / timeout).
pub async fn observe_gemini_response(
    session: &CdpPageSession,
    baseline: &GeminiResponseBaseline,
    network_tracker: &GenerationNetworkTracker,
    idle_timeout: Duration,
    hard_timeout: Duration,
    profile_id: &str,
) -> Result<GeminiObservedOutput, HubError> {
    let hard_start = Instant::now();
    let mut last_activity = Instant::now();
    let mut last_text = String::new();
    let mut last_thought_sig = String::new();
    let mut stable_cycles = 0u8;
    let mut seen_generating = false;

    loop {
        let hard_elapsed = hard_start.elapsed();
        if hard_elapsed >= hard_timeout {
            return Err(HubError::BrowserHardTimeout {
                elapsed_ms: hard_elapsed.as_millis() as u64,
                message: "Gemini vượt quá thời gian tối đa cho phép của turn".to_string(),
            });
        }

        let snap = read_dom_status(session).await?;

        // 1. Kiểm tra sớm banner hết hạn mức.
        if let Some(limit_text) = snap
            .limit_banner_text
            .as_deref()
            .and_then(detect_gemini_limit_reached_error)
            .or_else(|| {
                snap.error_banner_text
                    .as_deref()
                    .and_then(detect_gemini_limit_reached_error)
            })
        {
            return Err(HubError::QuotaExhausted {
                provider: ProviderId::Gemini,
                profile_id: profile_id.to_string(),
                reset_at: extract_reset_at_hint(&limit_text),
                message: limit_text,
            });
        }

        // 2. Kiểm tra mất phiên đăng nhập giữa chừng.
        if detect_gemini_signed_out_dom(session).await.unwrap_or(false) {
            return Err(HubError::AuthRequired {
                provider: ProviderId::Gemini,
                profile_id: profile_id.to_string(),
                message: "Phiên Gemini bị đăng xuất trong lúc chờ câu trả lời.".to_string(),
            });
        }

        let net_in_flight = network_tracker.has_in_flight();
        let has_new_response = snap.response_count > baseline.response_count
            || (!snap.raw_text.is_empty() && snap.raw_text != baseline.latest_text);

        if snap.is_generating || snap.is_busy || net_in_flight {
            seen_generating = true;
            last_activity = Instant::now();
        }
        if snap.is_thinking || snap.thought_signature != last_thought_sig {
            last_thought_sig = snap.thought_signature.clone();
            last_activity = Instant::now();
        }

        if has_new_response && snap.raw_text != last_text {
            last_text = snap.raw_text.clone();
            last_activity = Instant::now();
            stable_cycles = 0;
        } else if has_new_response && !snap.is_generating && !snap.is_busy && !net_in_flight {
            stable_cycles = stable_cycles.saturating_add(1);
        }

        let done_by_stability = has_new_response
            && !snap.is_generating
            && !snap.is_busy
            && !net_in_flight
            && !last_text.trim().is_empty()
            && (snap.has_copy_control
                || stable_cycles >= 2
                || (seen_generating && stable_cycles >= 1));

        if done_by_stability {
            // Ưu tiên 1: kiểm tra xem nội dung cuối có phải thông báo limit ngắn không.
            if let Some(limit_msg) = detect_gemini_limit_reached_error(&last_text) {
                return Err(HubError::QuotaExhausted {
                    provider: ProviderId::Gemini,
                    profile_id: profile_id.to_string(),
                    reset_at: extract_reset_at_hint(&limit_msg),
                    message: limit_msg,
                });
            }

            // Ưu tiên 2 & 3: lấy đồng thời `dom-markdown` và `clipboard-copy` rồi chọn bản đầy đủ hơn.
            let dom_md = if !snap.raw_html.trim().is_empty() {
                html_to_clean_markdown(&snap.raw_html)
            } else {
                String::new()
            };
            let copied = if snap.has_copy_control {
                try_copy_latest_response(session).await
            } else {
                None
            };
            let (selected, source) = select_preferred_gemini_response(copied.as_deref(), &dom_md);

            let has_envelope =
                selected.contains("<webResponse>") && selected.contains("</webResponse>");
            if !has_envelope && snap.raw_html.len() > 200 {
                tracing::warn!(
                    raw_html_len = snap.raw_html.len(),
                    copied_len = copied.as_ref().map(|s| s.len()).unwrap_or(0),
                    dom_md_len = dom_md.len(),
                    selected_source = source,
                    "Gemini response dài nhưng thiếu <webResponse>...</webResponse> ở cả clipboard lẫn dom-markdown"
                );
            }

            if !selected.trim().is_empty() {
                return Ok(GeminiObservedOutput {
                    raw_response: selected,
                    extraction_source: source.to_string(),
                });
            }

            return Ok(GeminiObservedOutput {
                raw_response: last_text,
                extraction_source: "dom-text".to_string(),
            });
        }

        let idle_elapsed = last_activity.elapsed();
        if idle_elapsed >= idle_timeout {
            return Err(HubError::BrowserIdleTimeout {
                elapsed_ms: idle_elapsed.as_millis() as u64,
                message: format!(
                    "Quá thời gian chờ phản hồi mới từ Gemini Web (response_count={}, baseline={}, is_generating={}, is_busy={}, net_in_flight={}, last_text_len={})",
                    snap.response_count,
                    baseline.response_count,
                    snap.is_generating,
                    snap.is_busy,
                    net_in_flight,
                    last_text.chars().count()
                ),
            });
        }

        tokio::time::sleep(Duration::from_millis(160)).await;
    }
}

pub(crate) async fn try_copy_latest_response(session: &CdpPageSession) -> Option<String> {
    let _ = clear_salvaged_clipboard(session, Duration::from_millis(500)).await;
    let click_js = build_copy_click_js();
    let click_res: serde_json::Value = session.eval_read_state(&click_js).await.ok()?;
    let clicked = click_res
        .get("clicked")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    if !clicked {
        return None;
    }
    let used_code_copy = click_res
        .get("usedCodeCopy")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);

    // Poll ngắn mỗi 40ms trong tối đa 2.2s thay vì sleep(80ms) cứng.
    let deadline = Instant::now() + Duration::from_millis(2_200);
    loop {
        if let Ok(Some(text)) = read_salvaged_clipboard(session, Duration::from_millis(400)).await {
            if !text.trim().is_empty() {
                return Some(if used_code_copy {
                    normalize_copied_gemini_snippet(&text)
                } else {
                    text
                });
            }
        }
        if Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    None
}

async fn read_dom_status(session: &CdpPageSession) -> Result<DomStatusSnapshot, HubError> {
    let resp_sel = serde_json::to_string(GEMINI_ASSISTANT_RESPONSE).unwrap_or_default();
    let msg_sel = serde_json::to_string(GEMINI_ASSISTANT_MESSAGE).unwrap_or_default();
    let stop_sel = serde_json::to_string(GEMINI_STOP_BUTTON).unwrap_or_default();
    let think_box_sel = serde_json::to_string(GEMINI_THINKING_CONTAINERS).unwrap_or_default();
    let think_act_sel = serde_json::to_string(GEMINI_THINKING_ACTIVITY).unwrap_or_default();
    let copy_sel = serde_json::to_string(GEMINI_FOOTER_COPY_BUTTON).unwrap_or_default();
    let code_copy_sel = serde_json::to_string(GEMINI_CODE_COPY_BUTTON).unwrap_or_default();
    let redo_sel = serde_json::to_string(GEMINI_REDO_BUTTON).unwrap_or_default();
    let err_sel = serde_json::to_string(GEMINI_ERROR_BANNER).unwrap_or_default();
    let lim_sel = serde_json::to_string(GEMINI_USAGE_LIMIT_BANNER).unwrap_or_default();
    let lim_sr_sel = serde_json::to_string(GEMINI_USAGE_LIMIT_BANNER_SR_TEXT).unwrap_or_default();
    let lim_txt_sel = serde_json::to_string(GEMINI_USAGE_LIMIT_BANNER_TEXT).unwrap_or_default();

    let js = format!(
        r#"(() => {{
  const isVisible = (el) => {{
    if (!el) return false;
    const rect = el.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return false;
    const st = getComputedStyle(el);
    return st.display !== 'none' && st.visibility !== 'hidden';
  }};

  const responses = Array.from(document.querySelectorAll({resp_sel}));
  const latestResp = responses.length > 0 ? responses[responses.length - 1] : null;
  const msgScope = latestResp || document;
  const msgs = Array.from(msgScope.querySelectorAll({msg_sel}));
  const latestMsg = msgs.length > 0 ? msgs[msgs.length - 1] : null;

  let rawHtml = '';
  let rawText = '';
  if (latestMsg) {{
    const clone = latestMsg.cloneNode(true);
    clone.querySelectorAll({think_box_sel} + ', .code-block-decoration').forEach((n) => n.remove());
    rawHtml = clone.innerHTML || '';
    rawText = (clone.innerText || clone.textContent || '').trim();
  }}

  const isGenerating = Array.from(document.querySelectorAll({stop_sel})).some(isVisible);
  const isBusy = Boolean(latestMsg && latestMsg.getAttribute('aria-busy') === 'true');

  const thoughtScope = latestResp || document;
  const thoughtNodes = Array.from(thoughtScope.querySelectorAll({think_act_sel}));
  const isThinking = thoughtNodes.some(isVisible) && !rawText;
  const thoughtSignature = thoughtNodes.map((n) => (n.textContent || '').slice(0, 120)).join('|');

  const footerScope = latestResp || document;
  const hasCopyControl = Array.from(footerScope.querySelectorAll({copy_sel})).some(isVisible)
    || Array.from(footerScope.querySelectorAll({code_copy_sel})).some(isVisible)
    || Array.from(footerScope.querySelectorAll({redo_sel})).some(isVisible);

  let limitBannerText = null;
  for (const b of document.querySelectorAll({lim_sel})) {{
    if (!isVisible(b)) continue;
    const sr = b.querySelector({lim_sr_sel})?.textContent?.trim();
    const vis = b.querySelector({lim_txt_sel})?.textContent?.trim();
    const txt = (sr || vis || b.innerText || b.textContent || '').trim();
    if (txt) {{
      limitBannerText = txt.slice(0, 400);
      break;
    }}
  }}

  let errorBannerText = null;
  for (const b of document.querySelectorAll({err_sel})) {{
    if (!isVisible(b)) continue;
    const txt = (b.innerText || b.textContent || '').trim();
    if (txt) {{
      errorBannerText = txt.slice(0, 400);
      break;
    }}
  }}

  return {{
    responseCount: responses.length,
    isGenerating,
    isBusy,
    isThinking,
    thoughtSignature,
    hasCopyControl,
    rawHtml,
    rawText,
    limitBannerText,
    errorBannerText,
  }};
}})()"#
    );

    session.eval_read_state(&js).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_copied_gemini_snippets() {
        assert_eq!(
            normalize_copied_gemini_snippet("<webResponse>\n<final>ok</final>\n</webResponse>"),
            "````markdown\n<webResponse>\n<final>ok</final>\n</webResponse>\n````"
        );
        assert_eq!(
            normalize_copied_gemini_snippet("markdown\n<webResponse>hi</webResponse>"),
            "````markdown\n<webResponse>hi</webResponse>\n````"
        );
        assert_eq!(
            normalize_copied_gemini_snippet(
                r"\````markdown\n\<webResponse>ok\</webResponse>\n\````"
            ),
            r"````markdown\n<webResponse>ok</webResponse>\n````"
        );
    }

    #[test]
    fn prefers_dom_markdown_when_clipboard_lacks_envelope() {
        let svg_clip =
            "```svg\n<svg viewBox=\"0 0 32 32\"><circle cx=\"16\" cy=\"16\" r=\"14\"/></svg>\n```";
        let dom_full = "````markdown\n<webResponse>\n<custom_tool_call name=\"apply_patch\">\n*** Begin Patch\n*** End Patch\n</custom_tool_call>\n</webResponse>\n````";
        let (chosen, source) = select_preferred_gemini_response(Some(svg_clip), dom_full);
        assert_eq!(source, "dom-markdown");
        assert!(chosen.contains("<webResponse>") && chosen.contains("</webResponse>"));

        let (chosen_clip, source_clip) =
            select_preferred_gemini_response(Some(dom_full), "plain text");
        assert_eq!(source_clip, "clipboard-copy");
        assert!(chosen_clip.contains("<webResponse>"));

        let (chosen_empty, source_empty) = select_preferred_gemini_response(Some(""), dom_full);
        assert_eq!(source_empty, "dom-markdown");
        assert!(chosen_empty.contains("<webResponse>"));
    }
}
