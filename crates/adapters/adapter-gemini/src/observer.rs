//! Quan sát DOM câu trả lời Gemini Web kèm loại bỏ khối suy nghĩ, cứu hộ clipboard & fallback Markdown.

use crate::selectors::{
    GEMINI_ASSISTANT_RESPONSE, GEMINI_CODE_BLOCK, GEMINI_CODE_COPY_BUTTON, GEMINI_ERROR_BANNER,
    GEMINI_FOOTER_COPY_BUTTON, GEMINI_REDO_BUTTON, GEMINI_STOP_BUTTON, GEMINI_THINKING_ACTIVITY,
    GEMINI_THINKING_CONTAINERS, GEMINI_USAGE_LIMIT_BANNER, GEMINI_USAGE_LIMIT_BANNER_SR_TEXT,
    GEMINI_USAGE_LIMIT_BANNER_TEXT,
};
use crate::url::detect_gemini_signed_out_dom;
use crate::usage_limit::{detect_gemini_limit_reached_error, extract_reset_at_hint};
use hub_cdp::{
    clear_salvaged_clipboard, poll_salvaged_clipboard, CdpPageSession, GenerationNetworkTracker,
    JS_SCROLL_ELEMENT_TO_BOTTOM,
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

/// Dựng đoạn JS helper dùng chung để nhận diện ID, panel nội dung, dọn rác UI và tìm phản hồi mới.
fn js_response_helpers() -> String {
    let think_box_sel = serde_json::to_string(GEMINI_THINKING_CONTAINERS).unwrap_or_default();
    format!(
        r#"const __getResponseId = (resp) => {{
    if (!resp) return null;
    return resp.querySelector('.markdown-main-panel')?.id
      || resp.querySelector('[data-model-response-turn-id]')?.getAttribute('data-model-response-turn-id')
      || resp.closest('[data-testid="latest-turn-exchange"]')?.id
      || resp.getAttribute('data-response-id')
      || null;
  }};
  const __getAnswerPanel = (resp) => {{
    if (!resp) return null;
    return resp.querySelector('message-content .markdown-main-panel')
      || resp.querySelector('message-content')
      || resp.querySelector('[data-model-response-turn-id]')
      || null;
  }};
  const __cleanResponseClone = (panel) => {{
    const clone = panel.cloneNode(true);
    clone.querySelectorAll({think_box_sel} + ', [data-testid="chat-response-action-bar"], .code-block-decoration, button, [aria-hidden="true"]').forEach((n) => n.remove());
    for (const cb of Array.from(clone.querySelectorAll('code-block'))) {{
      const headerSpan = cb.querySelector('.code-block-decoration span');
      const lang = (headerSpan?.textContent || '').trim().toLowerCase().replace(/[^a-z0-9_+-]/g, '');
      const pre = cb.querySelector('pre');
      if (pre) {{
        const code = pre.querySelector('code');
        if (code && lang && !/\blanguage-/.test(code.className)) {{
          code.classList.add('language-' + lang);
        }}
        cb.replaceWith(pre);
      }}
    }}
    for (const cb of Array.from(clone.querySelectorAll('div[data-testid="code-block"]'))) {{
      const pre = cb.querySelector('pre');
      if (!pre) continue;
      const headerChildren = Array.from(cb.children).filter((child) => !child.contains(pre));
      const rawHeader = headerChildren.map((child) => child.textContent || '').join(' ').trim();
      const lang = rawHeader.toLowerCase().replace(/[^a-z0-9_+-]/g, '');
      for (const headerChild of headerChildren) {{
        headerChild.remove();
      }}
      const code = pre.querySelector('code');
      if (code && lang && !/\blanguage-/.test(code.className)) {{
        code.classList.add('language-' + lang);
      }}
      cb.replaceWith(pre);
    }}
    return clone;
  }};
  const __readCleanText = (resp) => {{
    if (!resp) return '';
    const panel = __getAnswerPanel(resp) || resp;
    const clone = __cleanResponseClone(panel);
    return (clone.textContent || '').trim();
  }};
  const __findNewResponse = (responses, baselineIds, baselineCount, baselineLatestText) => {{
    const knownIds = new Set(Array.isArray(baselineIds) ? baselineIds : []);
    const newResponses = responses.filter((resp, index) => {{
      const respId = __getResponseId(resp);
      return respId ? !knownIds.has(respId) : index >= baselineCount;
    }});
    if (newResponses.length > 0) {{
      return {{ resp: newResponses[newResponses.length - 1], matchedByIdOrCount: true }};
    }}
    if (responses.length > 0) {{
      const latestExisting = responses[responses.length - 1];
      const existingText = __readCleanText(latestExisting);
      if (existingText && existingText !== baselineLatestText) {{
        return {{ resp: latestExisting, matchedByIdOrCount: false }};
      }}
    }}
    return {{ resp: null, matchedByIdOrCount: false }};
  }};"#
    )
}

/// Dựng script chọn nút Copy an toàn cho phản hồi mới khớp `baseline` (tách riêng `codeCopyBtn` và `footerCopyBtn`,
/// lọc `isVisible` thật, chỉ dùng `codeCopyBtn` khi có đúng 1 code block ngoài cùng và không có SVG preview).
pub(crate) fn build_copy_click_js_for_baseline(baseline: &GeminiResponseBaseline) -> String {
    let resp_sel = serde_json::to_string(GEMINI_ASSISTANT_RESPONSE).unwrap_or_default();
    let code_block_sel = serde_json::to_string(GEMINI_CODE_BLOCK).unwrap_or_default();
    let code_copy_sel = serde_json::to_string(GEMINI_CODE_COPY_BUTTON).unwrap_or_default();
    let footer_copy_sel = serde_json::to_string(GEMINI_FOOTER_COPY_BUTTON).unwrap_or_default();
    let baseline_ids =
        serde_json::to_string(&baseline.response_ids).unwrap_or_else(|_| "[]".into());
    let baseline_count = baseline.response_count;
    let baseline_text =
        serde_json::to_string(&baseline.latest_text).unwrap_or_else(|_| "\"\"".into());
    let helpers = js_response_helpers();

    format!(
        r#"(() => {{
  const isVisible = (el) => {{
    if (!el) return false;
    const rect = el.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return false;
    const st = getComputedStyle(el);
    return st.display !== 'none' && st.visibility !== 'hidden' && st.opacity !== '0';
  }};
  {helpers}

  {JS_SCROLL_ELEMENT_TO_BOTTOM}
  const responses = Array.from(document.querySelectorAll({resp_sel}));
  const found = __findNewResponse(responses, {baseline_ids}, {baseline_count}, {baseline_text});
  const latestResp = found.resp;
  if (!latestResp) return {{ clicked: false, usedCodeCopy: false, singleCodeBlock: false }};

  __codexScrollToBottom(latestResp);
  const panel = __getAnswerPanel(latestResp) || latestResp;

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
    try {{ target.scrollIntoView({{ block: 'center', behavior: 'instant' }}); }} catch {{}}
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
    #[serde(default)]
    pub response_ids: Vec<String>,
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
    has_new_response: bool,
    matched_by_id_or_count: bool,
    #[allow(dead_code)]
    response_id: Option<String>,
    is_generating: bool,
    is_busy: bool,
    is_thinking: bool,
    thought_signature: String,
    has_copy_control: bool,
    raw_html: String,
    raw_text: String,
    single_code_block_text: Option<String>,
    limit_banner_text: Option<String>,
    error_banner_text: Option<String>,
}

/// Chụp baseline ngay trước khi nhấn Send.
pub async fn capture_response_baseline(
    session: &CdpPageSession,
) -> Result<GeminiResponseBaseline, HubError> {
    let resp_sel = serde_json::to_string(GEMINI_ASSISTANT_RESPONSE).unwrap_or_default();
    let helpers = js_response_helpers();
    let js = format!(
        r#"(() => {{
  {helpers}
  const responses = Array.from(document.querySelectorAll({resp_sel}));
  const responseIds = responses.map(__getResponseId).filter((v) => Boolean(v));
  const latest = responses.length > 0 ? responses[responses.length - 1] : null;
  const latestText = latest ? __readCleanText(latest) : '';
  return {{
    responseIds,
    responseCount: responses.length,
    latestText,
  }};
}})()"#
    );
    session.eval_read_state(&js).await
}

/// Hàm thuần quyết định phản hồi mới có hợp lệ để cập nhật/chốt hay không.
fn is_valid_new_response(
    has_new_response: bool,
    matched_by_id_or_count: bool,
    raw_text: &str,
    baseline_latest_text: &str,
    seen_generating: bool,
    net_seen: bool,
) -> bool {
    if !has_new_response {
        return false;
    }
    let has_activity_signal = seen_generating || net_seen;
    if !matched_by_id_or_count && !has_activity_signal {
        return false;
    }
    if !baseline_latest_text.is_empty() && raw_text == baseline_latest_text && !has_activity_signal
    {
        return false;
    }
    true
}

/// Hàm thuần quyết định phản hồi mới đã ổn định và hoàn tất hay chưa.
fn is_response_completed(
    has_valid_new: bool,
    effective_generating: bool,
    has_copy_control: bool,
    candidate_text: &str,
    stable_cycles: u8,
    seen_generating_or_net: bool,
) -> bool {
    if !has_valid_new || effective_generating || candidate_text.trim().is_empty() {
        return false;
    }
    let has_unclosed_envelope =
        candidate_text.contains("<webResponse>") && !candidate_text.contains("</webResponse>");
    if has_unclosed_envelope {
        return false;
    }
    let completed_with_copy = has_copy_control && stable_cycles >= 1;
    let required_stability = if seen_generating_or_net { 3 } else { 6 };
    let completed_by_stability = stable_cycles >= required_stability;
    completed_with_copy || completed_by_stability
}

/// Chống kẹt trạng thái trên `WKWebView` chạy ẩn đối với phản hồi rất dài (vd `.srt` 19KB+):
/// chỉ cho phép chốt khi đã có nút Copy ở footer, không còn request `StreamGenerate` đang bay,
/// không có `<webResponse>` mở dở và nội dung đã đứng im liên tục >= `threshold`.
fn is_stale_generating_with_copy_settled(
    has_valid_new: bool,
    has_copy_control: bool,
    net_in_flight: bool,
    candidate_text: &str,
    quiet_elapsed: Duration,
    threshold: Duration,
) -> bool {
    if !has_valid_new || !has_copy_control || net_in_flight || candidate_text.trim().is_empty() {
        return false;
    }
    let has_unclosed_envelope =
        candidate_text.contains("<webResponse>") && !candidate_text.contains("</webResponse>");
    if has_unclosed_envelope {
        return false;
    }
    quiet_elapsed >= threshold
}

/// Khi Gemini đã thực sự ngừng sinh (`!effective_generating`), có nút Copy, không còn request mạng
/// đang bay và nội dung đứng im >= `threshold` nhưng DOM bị nuốt mất `</webResponse>` (ví dụ do
/// nested 3-backtick đóng sớm khối ngoài khiến trình duyệt coi `</webResponse>` là thẻ HTML rỗng),
/// vẫn phải cho phép bấm Copy để lấy trọn bản Markdown gốc từ clipboard.
fn is_swallowed_close_ready_to_copy(
    has_valid_new: bool,
    effective_generating: bool,
    has_copy_control: bool,
    net_in_flight: bool,
    candidate_text: &str,
    quiet_elapsed: Duration,
    threshold: Duration,
) -> bool {
    if !has_valid_new
        || effective_generating
        || !has_copy_control
        || net_in_flight
        || candidate_text.trim().is_empty()
    {
        return false;
    }
    let missing_close =
        candidate_text.contains("<webResponse>") && !candidate_text.contains("</webResponse>");
    missing_close && quiet_elapsed >= threshold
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
    let mut quiet_with_copy_since: Option<Instant> = None;

    // Nhịp mở đầu tương ứng `shouldDelayFirstObservation()` ở bản cũ: cho Gemini thời gian
    // khởi phát `StreamGenerate` / mount trạng thái generating trước vòng poll đầu tiên.
    tokio::time::sleep(Duration::from_millis(180)).await;

    loop {
        let hard_elapsed = hard_start.elapsed();
        if hard_elapsed >= hard_timeout {
            return Err(HubError::BrowserHardTimeout {
                elapsed_ms: hard_elapsed.as_millis() as u64,
                message: "Gemini vượt quá thời gian tối đa cho phép của turn".to_string(),
            });
        }

        let snap = read_dom_status(session, baseline).await?;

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

        let net_snap = network_tracker.snapshot();
        let net_in_flight = net_snap.in_flight_count > 0;
        let net_seen = net_snap.total_seen > 0;
        let effective_generating = snap.is_generating || snap.is_busy || net_in_flight;

        if effective_generating {
            seen_generating = true;
            last_activity = Instant::now();
        }
        if snap.is_thinking || snap.thought_signature != last_thought_sig {
            last_thought_sig = snap.thought_signature.clone();
            last_activity = Instant::now();
        }

        let has_valid_new = is_valid_new_response(
            snap.has_new_response,
            snap.matched_by_id_or_count,
            &snap.raw_text,
            &baseline.latest_text,
            seen_generating,
            net_seen,
        );

        let candidate_text = if has_valid_new {
            if let Some(code_only) = snap
                .single_code_block_text
                .as_deref()
                .filter(|s| !s.trim().is_empty())
            {
                normalize_copied_gemini_snippet(code_only)
            } else if !snap.raw_html.trim().is_empty() {
                let md = html_to_clean_markdown(&snap.raw_html);
                normalize_copied_gemini_snippet(if md.trim().is_empty() {
                    &snap.raw_text
                } else {
                    &md
                })
            } else {
                normalize_copied_gemini_snippet(&snap.raw_text)
            }
        } else {
            String::new()
        };

        if !candidate_text.is_empty() && candidate_text != last_text {
            last_text = candidate_text.clone();
            last_activity = Instant::now();
            stable_cycles = 0;
            quiet_with_copy_since = None;
        } else if effective_generating || candidate_text.is_empty() {
            stable_cycles = 0;
            if has_valid_new
                && snap.has_copy_control
                && !net_in_flight
                && !candidate_text.is_empty()
            {
                quiet_with_copy_since.get_or_insert_with(Instant::now);
            } else {
                quiet_with_copy_since = None;
            }
        } else if has_valid_new {
            stable_cycles = stable_cycles.saturating_add(1);
            if snap.has_copy_control && !net_in_flight && !candidate_text.is_empty() {
                quiet_with_copy_since.get_or_insert_with(Instant::now);
            } else {
                quiet_with_copy_since = None;
            }
        }

        let done_by_stability = is_response_completed(
            has_valid_new,
            effective_generating,
            snap.has_copy_control,
            &candidate_text,
            stable_cycles,
            seen_generating || net_seen,
        );
        let stale_with_copy_settled = quiet_with_copy_since
            .map(|since| {
                is_stale_generating_with_copy_settled(
                    has_valid_new,
                    snap.has_copy_control,
                    net_in_flight,
                    &candidate_text,
                    since.elapsed(),
                    Duration::from_secs(6),
                )
            })
            .unwrap_or(false);
        let swallowed_close_settled = quiet_with_copy_since
            .map(|since| {
                is_swallowed_close_ready_to_copy(
                    has_valid_new,
                    effective_generating,
                    snap.has_copy_control,
                    net_in_flight,
                    &candidate_text,
                    since.elapsed(),
                    Duration::from_secs(3),
                )
            })
            .unwrap_or(false);

        if done_by_stability || stale_with_copy_settled || swallowed_close_settled {
            // Ưu tiên 1: kiểm tra xem nội dung cuối có phải thông báo limit ngắn không.
            if let Some(limit_msg) = detect_gemini_limit_reached_error(&candidate_text) {
                return Err(HubError::QuotaExhausted {
                    provider: ProviderId::Gemini,
                    profile_id: profile_id.to_string(),
                    reset_at: extract_reset_at_hint(&limit_msg),
                    message: limit_msg,
                });
            }

            // Ưu tiên 2 & 3: chỉ copy từ phản hồi mới khớp baseline, chọn bản đầy đủ hơn.
            let copied = if snap.has_copy_control {
                try_copy_new_response(session, baseline).await
            } else {
                None
            };
            let (selected, source) =
                select_preferred_gemini_response(copied.as_deref(), &candidate_text);

            let has_envelope =
                selected.contains("<webResponse>") && selected.contains("</webResponse>");
            if !has_envelope && snap.raw_html.len() > 200 {
                tracing::warn!(
                    raw_html_len = snap.raw_html.len(),
                    copied_len = copied.as_ref().map(|s| s.len()).unwrap_or(0),
                    dom_md_len = candidate_text.len(),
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
                raw_response: snap.raw_text,
                extraction_source: "dom-text".to_string(),
            });
        }

        let idle_elapsed = last_activity.elapsed();
        if idle_elapsed >= idle_timeout {
            return Err(HubError::BrowserIdleTimeout {
                elapsed_ms: idle_elapsed.as_millis() as u64,
                message: format!(
                    "Quá thời gian chờ phản hồi mới từ Gemini Web (response_count={}, baseline={}, has_new={}, matched_by_id={}, net_seen={}, is_generating={}, is_busy={}, net_in_flight={}, last_text_len={})",
                    snap.response_count,
                    baseline.response_count,
                    snap.has_new_response,
                    snap.matched_by_id_or_count,
                    net_seen,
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

pub(crate) async fn try_copy_new_response(
    session: &CdpPageSession,
    baseline: &GeminiResponseBaseline,
) -> Option<String> {
    let _ = clear_salvaged_clipboard(session, Duration::from_millis(500)).await;
    let click_js = build_copy_click_js_for_baseline(baseline);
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

    // Poll ngắn mỗi 40ms trong tối đa 2.2s thay vì sleep cứng.
    let text = poll_salvaged_clipboard(session, Duration::from_millis(2_200)).await?;
    Some(if used_code_copy {
        normalize_copied_gemini_snippet(&text)
    } else {
        text
    })
}

#[cfg(test)]
pub(crate) async fn try_copy_latest_response(session: &CdpPageSession) -> Option<String> {
    try_copy_new_response(session, &GeminiResponseBaseline::default()).await
}

async fn read_dom_status(
    session: &CdpPageSession,
    baseline: &GeminiResponseBaseline,
) -> Result<DomStatusSnapshot, HubError> {
    let resp_sel = serde_json::to_string(GEMINI_ASSISTANT_RESPONSE).unwrap_or_default();
    let stop_sel = serde_json::to_string(GEMINI_STOP_BUTTON).unwrap_or_default();
    let think_act_sel = serde_json::to_string(GEMINI_THINKING_ACTIVITY).unwrap_or_default();
    let copy_sel = serde_json::to_string(GEMINI_FOOTER_COPY_BUTTON).unwrap_or_default();
    let code_copy_sel = serde_json::to_string(GEMINI_CODE_COPY_BUTTON).unwrap_or_default();
    let redo_sel = serde_json::to_string(GEMINI_REDO_BUTTON).unwrap_or_default();
    let err_sel = serde_json::to_string(GEMINI_ERROR_BANNER).unwrap_or_default();
    let lim_sel = serde_json::to_string(GEMINI_USAGE_LIMIT_BANNER).unwrap_or_default();
    let lim_sr_sel = serde_json::to_string(GEMINI_USAGE_LIMIT_BANNER_SR_TEXT).unwrap_or_default();
    let lim_txt_sel = serde_json::to_string(GEMINI_USAGE_LIMIT_BANNER_TEXT).unwrap_or_default();
    let baseline_ids =
        serde_json::to_string(&baseline.response_ids).unwrap_or_else(|_| "[]".into());
    let baseline_count = baseline.response_count;
    let baseline_text =
        serde_json::to_string(&baseline.latest_text).unwrap_or_else(|_| "\"\"".into());
    let helpers = js_response_helpers();

    let js = format!(
        r#"(() => {{
  const isVisible = (el) => {{
    if (!el) return false;
    const rect = el.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return false;
    const st = getComputedStyle(el);
    return st.display !== 'none' && st.visibility !== 'hidden';
  }};
  {helpers}

  const responses = Array.from(document.querySelectorAll({resp_sel}));
  const found = __findNewResponse(responses, {baseline_ids}, {baseline_count}, {baseline_text});
  const latestResp = found.resp;
  const stopVisible = Array.from(document.querySelectorAll({stop_sel})).some(isVisible);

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
    if (b.closest({resp_sel})) continue;
    if (!isVisible(b)) continue;
    const txt = (b.innerText || b.textContent || '').trim();
    if (txt) {{
      errorBannerText = txt.slice(0, 400);
      break;
    }}
  }}

  if (!latestResp) {{
    const thoughtNodes = Array.from(document.querySelectorAll({think_act_sel}));
    const isThinking = stopVisible && thoughtNodes.some(isVisible);
    const thoughtSignature = stopVisible
      ? thoughtNodes.map((n) => (n.textContent || '').slice(0, 120)).join('|')
      : '';
    return {{
      responseCount: responses.length,
      hasNewResponse: false,
      matchedByIdOrCount: false,
      responseId: null,
      isGenerating: stopVisible,
      isBusy: false,
      isThinking,
      thoughtSignature,
      hasCopyControl: false,
      rawHtml: '',
      rawText: '',
      singleCodeBlockText: null,
      limitBannerText,
      errorBannerText,
    }};
  }}

  const answerPanel = __getAnswerPanel(latestResp);
  {JS_SCROLL_ELEMENT_TO_BOTTOM}
  __codexScrollToBottom(latestResp);
  const panel = answerPanel || latestResp;
  const responseId = __getResponseId(latestResp);
  const turnStatus = latestResp.getAttribute('data-turn-status');
  const isBusy = panel.getAttribute('aria-busy') === 'true'
    || (turnStatus !== null && turnStatus !== 'settled');
  const isGenerating = stopVisible || isBusy;

  const clone = __cleanResponseClone(panel);
  let singleCodeBlockText = null;
  const preBlocks = Array.from(clone.querySelectorAll('pre'));
  if (preBlocks.length === 1) {{
    const singlePre = preBlocks[0];
    const codeEl = singlePre.querySelector('code') || singlePre;
    const extractedCode = (codeEl.textContent || '').trim();
    const outsideClone = clone.cloneNode(true);
    for (const blk of outsideClone.querySelectorAll('pre')) {{
      blk.remove();
    }}
    const outsideText = (outsideClone.textContent || '').trim();
    if (!outsideText && extractedCode) {{
      singleCodeBlockText = extractedCode;
    }}
  }}
  const rawHtml = (clone.innerHTML || '').trim();
  const rawText = (clone.innerText || clone.textContent || '').trim();

  const thoughtNodes = Array.from(latestResp.querySelectorAll({think_act_sel}));
  const isThinking = isGenerating && thoughtNodes.some(isVisible) && !rawText;
  const thoughtSignature = thoughtNodes.map((n) => (n.textContent || '').slice(0, 120)).join('|');

  const hasCopyControl = Array.from(latestResp.querySelectorAll({copy_sel})).some(isVisible)
    || Array.from(latestResp.querySelectorAll({code_copy_sel})).some(isVisible)
    || Array.from(latestResp.querySelectorAll({redo_sel})).some(isVisible);

  return {{
    responseCount: responses.length,
    hasNewResponse: true,
    matchedByIdOrCount: found.matchedByIdOrCount,
    responseId,
    isGenerating,
    isBusy,
    isThinking,
    thoughtSignature,
    hasCopyControl,
    rawHtml,
    rawText,
    singleCodeBlockText,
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

    #[test]
    fn rejects_stale_in_place_text_without_generation_signal() {
        assert!(!is_valid_new_response(
            true,
            false,
            "old text slightly changed",
            "old text",
            false,
            false
        ));
        assert!(is_valid_new_response(
            true,
            false,
            "new streamed text",
            "old text",
            true,
            false
        ));
        assert!(is_valid_new_response(
            true,
            false,
            "new streamed text",
            "old text",
            false,
            true
        ));
        assert!(!is_valid_new_response(
            true,
            true,
            "same text as old",
            "same text as old",
            false,
            false
        ));
        assert!(is_valid_new_response(
            true,
            true,
            "fresh reply",
            "old reply",
            false,
            false
        ));
    }

    #[test]
    fn requires_stability_and_closed_envelope_before_completion() {
        assert!(!is_response_completed(
            true,
            false,
            true,
            "<webResponse>hi</webResponse>",
            0,
            false
        ));
        assert!(is_response_completed(
            true,
            false,
            true,
            "<webResponse>hi</webResponse>",
            1,
            false
        ));
        assert!(!is_response_completed(
            true,
            false,
            true,
            "<webResponse>streaming...",
            5,
            true
        ));
        assert!(!is_response_completed(true, false, false, "hi", 2, true));
        assert!(is_response_completed(true, false, false, "hi", 3, true));
        assert!(!is_response_completed(true, false, false, "hi", 5, false));
        assert!(is_response_completed(true, false, false, "hi", 6, false));
    }

    #[test]
    fn copy_click_js_scrolls_to_bottom_and_target_into_view() {
        let js = build_copy_click_js_for_baseline(&GeminiResponseBaseline::default());
        assert!(js.contains("__codexScrollToBottom"));
        assert!(js.contains("scrollIntoView"));
    }

    #[test]
    fn stale_generating_settles_only_with_copy_idle_net_and_closed_envelope() {
        let six_sec = Duration::from_secs(6);
        assert!(!is_stale_generating_with_copy_settled(
            true, true, true, "done", six_sec, six_sec
        ));
        assert!(!is_stale_generating_with_copy_settled(
            true, false, false, "done", six_sec, six_sec
        ));
        assert!(!is_stale_generating_with_copy_settled(
            true,
            true,
            false,
            "<webResponse>open",
            six_sec,
            six_sec
        ));
        assert!(!is_stale_generating_with_copy_settled(
            true,
            true,
            false,
            "done",
            Duration::from_secs(3),
            six_sec
        ));
        assert!(is_stale_generating_with_copy_settled(
            true, true, false, "done", six_sec, six_sec
        ));
    }

    #[test]
    fn swallowed_close_triggers_copy_only_when_idle_with_copy_and_not_generating() {
        let incomplete = "```markdown\n<webResponse>\nNoi dung bi nuot the dong";
        assert!(!is_swallowed_close_ready_to_copy(
            true,
            true, // vẫn đang generating
            true,
            false,
            incomplete,
            Duration::from_secs(10),
            Duration::from_secs(3),
        ));
        assert!(!is_swallowed_close_ready_to_copy(
            true,
            false,
            true,
            true, // vẫn còn request đang bay
            incomplete,
            Duration::from_secs(10),
            Duration::from_secs(3),
        ));
        assert!(!is_swallowed_close_ready_to_copy(
            true,
            false,
            true,
            false,
            incomplete,
            Duration::from_secs(2), // chưa đủ 3s ổn định
            Duration::from_secs(3),
        ));
        assert!(is_swallowed_close_ready_to_copy(
            true,
            false,
            true,
            false,
            incomplete,
            Duration::from_secs(3),
            Duration::from_secs(3),
        ));
    }
}
