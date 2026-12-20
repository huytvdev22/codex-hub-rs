//! Quan sát DOM câu trả lời Gemini Web kèm loại bỏ khối suy nghĩ, cứu hộ clipboard & fallback Markdown.

use crate::selectors::{
    GEMINI_ASSISTANT_MESSAGE, GEMINI_ASSISTANT_RESPONSE, GEMINI_COPY_ASSISTANT_RESPONSE_BUTTON,
    GEMINI_ERROR_BANNER, GEMINI_REDO_BUTTON, GEMINI_STOP_BUTTON, GEMINI_THINKING_ACTIVITY,
    GEMINI_THINKING_CONTAINERS, GEMINI_USAGE_LIMIT_BANNER, GEMINI_USAGE_LIMIT_BANNER_SR_TEXT,
    GEMINI_USAGE_LIMIT_BANNER_TEXT,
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

            // Ưu tiên 2: thử bấm nút Copy của câu trả lời cuối và đọc clipboard salvage (cô lập OS).
            if snap.has_copy_control {
                if let Some(copied) = try_copy_latest_response(session).await {
                    let normalized = normalize_copied_gemini_snippet(&copied);
                    if !normalized.is_empty() {
                        return Ok(GeminiObservedOutput {
                            raw_response: normalized,
                            extraction_source: "clipboard-copy".to_string(),
                        });
                    }
                }
            }

            // Ưu tiên 3: chuyển HTML sang Markdown sạch qua `htmd`.
            if !snap.raw_html.trim().is_empty() {
                let md = html_to_clean_markdown(&snap.raw_html);
                if !md.trim().is_empty() {
                    return Ok(GeminiObservedOutput {
                        raw_response: md,
                        extraction_source: "dom-markdown".to_string(),
                    });
                }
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

async fn try_copy_latest_response(session: &CdpPageSession) -> Option<String> {
    let _ = clear_salvaged_clipboard(session, Duration::from_millis(500)).await;
    let resp_sel = serde_json::to_string(GEMINI_ASSISTANT_RESPONSE).unwrap_or_default();
    let copy_sel = serde_json::to_string(GEMINI_COPY_ASSISTANT_RESPONSE_BUTTON).unwrap_or_default();

    let click_js = format!(
        r#"(() => {{
  const responses = Array.from(document.querySelectorAll({resp_sel}));
  const latest = responses[responses.length - 1];
  const scope = latest || document;
  const btns = Array.from(scope.querySelectorAll({copy_sel}));
  const btn = btns[btns.length - 1];
  if (btn && typeof btn.click === 'function') {{
    btn.click();
    return true;
  }}
  return false;
}})()"#
    );

    let clicked: bool = session.eval_read_state(&click_js).await.unwrap_or(false);
    if !clicked {
        return None;
    }
    tokio::time::sleep(Duration::from_millis(80)).await;
    read_salvaged_clipboard(session, Duration::from_millis(800))
        .await
        .ok()
        .flatten()
}

async fn read_dom_status(session: &CdpPageSession) -> Result<DomStatusSnapshot, HubError> {
    let resp_sel = serde_json::to_string(GEMINI_ASSISTANT_RESPONSE).unwrap_or_default();
    let msg_sel = serde_json::to_string(GEMINI_ASSISTANT_MESSAGE).unwrap_or_default();
    let stop_sel = serde_json::to_string(GEMINI_STOP_BUTTON).unwrap_or_default();
    let think_box_sel = serde_json::to_string(GEMINI_THINKING_CONTAINERS).unwrap_or_default();
    let think_act_sel = serde_json::to_string(GEMINI_THINKING_ACTIVITY).unwrap_or_default();
    let copy_sel = serde_json::to_string(GEMINI_COPY_ASSISTANT_RESPONSE_BUTTON).unwrap_or_default();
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
}
