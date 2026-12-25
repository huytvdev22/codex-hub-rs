//! Các bước nguyên tử (atomic turn steps) dùng chung giữa các chế độ chat của Claude Web.

use crate::model_discovery;
use crate::selectors::{
    CLAUDE_ACTION_BAR_COPY, CLAUDE_ASSISTANT_MESSAGE, CLAUDE_ASSISTANT_STREAMING, CLAUDE_COMPOSER,
    CLAUDE_FILE_INPUT, CLAUDE_NOTICES, CLAUDE_STOP_BUTTON, CLAUDE_USER_MESSAGE,
};
use crate::{
    detect_claude_limit_notice, is_claude_auth_url, select_claude_effort_level,
    submit_claude_prompt_verified, wait_for_composer, ClaudeAdapter,
};
use hub_cdp::{
    attach_in_memory_files, clear_salvaged_clipboard, install_clipboard_salvage,
    poll_salvaged_clipboard, CdpPageSession, FileAttachMode, HumanInteractionDriver, InMemoryFile,
    InsertTextOptions, JS_SCROLL_ELEMENT_TO_BOTTOM,
};
use hub_core::{
    AcquiredSurfaceDescriptor, HubError, ProviderId, TurnExecutionPhase, TurnPhaseSink,
    TurnTimingBreakdown, WebTextTurnInput, WebTextTurnOutput,
};
use hub_protocol::html_to_clean_markdown;
use std::time::{Duration, Instant};

pub(crate) struct ClaudeTurnContext<'a> {
    pub adapter: &'a ClaudeAdapter,
    pub surface: &'a AcquiredSurfaceDescriptor,
    pub session: &'a CdpPageSession,
    pub phase_sink: Option<&'a dyn TurnPhaseSink>,
    pub turn_start: Instant,
    pub cdp_connect_ms: u64,
}

impl ClaudeTurnContext<'_> {
    pub(crate) fn notify_phase(&self, phase: TurnExecutionPhase) {
        if let Some(sink) = self.phase_sink {
            sink.on_phase(phase);
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ClaudeDomBaselines {
    pub assistant_count: usize,
    pub user_count: usize,
}

pub(crate) struct ClaudeExtractedResponse {
    pub raw_response: String,
    pub extraction_source: String,
}

pub(crate) async fn read_current_url_and_verify_not_auth(
    ctx: &ClaudeTurnContext<'_>,
) -> Result<String, HubError> {
    let cur_url: String = ctx
        .session
        .eval_json("location.href", Duration::from_secs(3))
        .await
        .unwrap_or_default();
    if is_claude_auth_url(&cur_url) {
        return Err(HubError::AuthRequired {
            provider: ProviderId::Claude,
            profile_id: ctx.surface.profile_id.clone(),
            message: "Phiên Claude chưa đăng nhập hoặc đã hết hạn.".to_string(),
        });
    }
    Ok(cur_url)
}

pub(crate) async fn verify_cloudflare_and_wait_composer(
    ctx: &ClaudeTurnContext<'_>,
) -> Result<(), HubError> {
    ctx.adapter
        .check_cloudflare(ctx.session, &ctx.surface.profile_id)
        .await?;
    wait_for_composer(
        ctx.session,
        &ctx.surface.profile_id,
        Duration::from_secs(15),
    )
    .await
}

pub(crate) async fn install_salvage_step(ctx: &ClaudeTurnContext<'_>) {
    let _ = install_clipboard_salvage(
        ctx.session,
        Some(ctx.adapter.base_url()),
        true,
        Duration::from_secs(2),
    )
    .await;
}

pub(crate) async fn select_capability_step(
    ctx: &ClaudeTurnContext<'_>,
    input: &WebTextTurnInput,
) -> u64 {
    ctx.notify_phase(TurnExecutionPhase::SelectingModel);
    let model_select_ms = {
        let slug = input.model_slug.trim().to_ascii_lowercase();
        if slug.is_empty() || slug == "auto" {
            0
        } else {
            let t0 = Instant::now();
            let _ = model_discovery::select_claude_model_on_session(ctx.session, &slug).await;
            t0.elapsed().as_millis() as u64
        }
    };

    if let Some(effort) = input.reasoning_effort.as_deref() {
        let _ = select_claude_effort_level(ctx.session, effort).await;
    }

    model_select_ms
}

pub(crate) async fn attach_documents_step(
    ctx: &ClaudeTurnContext<'_>,
    input: &WebTextTurnInput,
) -> String {
    ctx.notify_phase(TurnExecutionPhase::Submitting);
    let mut prompt_to_send = input.prompt.clone();
    if !input.documents.is_empty() {
        let files: Vec<InMemoryFile> = input.documents.iter().map(InMemoryFile::from).collect();
        let attach_res = attach_in_memory_files(
            ctx.session,
            CLAUDE_FILE_INPUT,
            &files,
            FileAttachMode::DataTransfer,
            Duration::from_secs(10),
        )
        .await;
        if attach_res.is_err() {
            if let Some(fallback) = input.fallback_prompt_without_documents.clone() {
                prompt_to_send = fallback;
            }
        }
    }
    prompt_to_send
}

pub(crate) async fn read_dom_baselines(ctx: &ClaudeTurnContext<'_>) -> ClaudeDomBaselines {
    let msg_sel_json =
        serde_json::to_string(CLAUDE_ASSISTANT_MESSAGE).unwrap_or_else(|_| "\"\"".to_string());
    let user_msg_sel_json =
        serde_json::to_string(CLAUDE_USER_MESSAGE).unwrap_or_else(|_| "\"\"".to_string());
    let assistant_count: usize = ctx
        .session
        .eval_json(
            &format!("(() => document.querySelectorAll({msg_sel_json}).length)()"),
            Duration::from_secs(3),
        )
        .await
        .unwrap_or(0);
    let user_count: usize = ctx
        .session
        .eval_json(
            &format!("(() => document.querySelectorAll({user_msg_sel_json}).length)()"),
            Duration::from_secs(3),
        )
        .await
        .unwrap_or(0);
    ClaudeDomBaselines {
        assistant_count,
        user_count,
    }
}

pub(crate) async fn compose_and_submit_step(
    ctx: &ClaudeTurnContext<'_>,
    prompt_to_send: &str,
    baselines: ClaudeDomBaselines,
) -> Result<u64, HubError> {
    let driver = HumanInteractionDriver::new(ctx.adapter.config.interaction_profile);
    driver
        .insert_text(
            ctx.session,
            CLAUDE_COMPOSER,
            prompt_to_send,
            InsertTextOptions::default(),
            Duration::from_secs(10),
        )
        .await?;

    submit_claude_prompt_verified(
        ctx.session,
        &driver,
        &ctx.surface.profile_id,
        baselines.assistant_count,
        baselines.user_count,
    )
    .await?;
    Ok(ctx.turn_start.elapsed().as_millis() as u64)
}

pub(crate) async fn poll_and_extract_step(
    ctx: &ClaudeTurnContext<'_>,
    baselines: ClaudeDomBaselines,
) -> Result<ClaudeExtractedResponse, HubError> {
    ctx.notify_phase(TurnExecutionPhase::Generating);

    let msg_sel_json =
        serde_json::to_string(CLAUDE_ASSISTANT_MESSAGE).unwrap_or_else(|_| "\"\"".to_string());
    let stream_sel_json =
        serde_json::to_string(CLAUDE_ASSISTANT_STREAMING).unwrap_or_else(|_| "\"\"".to_string());
    let stop_sel_json =
        serde_json::to_string(CLAUDE_STOP_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
    let notice_sel_json =
        serde_json::to_string(CLAUDE_NOTICES).unwrap_or_else(|_| "\"\"".to_string());
    let hard_timeout = Duration::from_millis(ctx.adapter.config.hard_timeout_ms);
    let idle_timeout = Duration::from_millis(ctx.adapter.config.idle_timeout_ms);
    let mut last_activity = Instant::now();
    let mut last_len = 0usize;
    let mut stable_cycles = 0u32;
    let mut consecutive_eval_errors = 0u32;

    let raw_html = loop {
        if ctx.turn_start.elapsed() >= hard_timeout {
            return Err(HubError::BrowserHardTimeout {
                elapsed_ms: ctx.turn_start.elapsed().as_millis() as u64,
                message: "Quá thời gian tối đa chờ Claude phản hồi.".to_string(),
            });
        }
        if last_activity.elapsed() >= idle_timeout {
            return Err(HubError::BrowserIdleTimeout {
                elapsed_ms: last_activity.elapsed().as_millis() as u64,
                message: "Claude ngừng cập nhật quá thời gian chờ.".to_string(),
            });
        }
        if ctx.session.is_closed() {
            return Err(HubError::Upstream(
                "Cửa sổ/phiên trình duyệt Claude đã bị đóng giữa chừng.".to_string(),
            ));
        }
        let poll_js = format!(
            r#"(() => {{
                const isVis = (el) => {{
                    if (!el || !el.isConnected) return false;
                    const r = el.getBoundingClientRect();
                    const st = getComputedStyle(el);
                    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
                }};
                const msgs = Array.from(document.querySelectorAll({msg_sel_json}));
                const stopVisible = Array.from(document.querySelectorAll({stop_sel_json})).some(isVis);
                const streaming = Boolean(document.querySelector({stream_sel_json}) || stopVisible);
                const notice = document.querySelector({notice_sel_json});
                const noticeText = notice ? (notice.innerText || notice.textContent || '').trim() : '';
                if (msgs.length <= {baseline_count}) {{
                    return {{ count: msgs.length, streaming, html: '', len: 0, noticeText }};
                }}
                const last = msgs[msgs.length - 1];
                {JS_SCROLL_ELEMENT_TO_BOTTOM}
                __codexScrollToBottom(last);
                const len = Math.max(
                    (last.innerText || '').trim().length,
                    (last.textContent || '').trim().length
                );
                return {{ count: msgs.length, streaming, html: last.innerHTML || '', len, noticeText }};
            }})()"#,
            baseline_count = baselines.assistant_count,
        );
        let val = match ctx
            .session
            .eval_value(&poll_js, Duration::from_secs(5))
            .await
        {
            Ok(v) => {
                consecutive_eval_errors = 0;
                v
            }
            Err(err) => {
                if ctx.session.is_closed() {
                    return Err(HubError::Upstream(
                        "Cửa sổ/phiên trình duyệt Claude đã bị đóng giữa chừng.".to_string(),
                    ));
                }
                consecutive_eval_errors += 1;
                if consecutive_eval_errors >= 3 {
                    return Err(err);
                }
                serde_json::Value::Null
            }
        };
        let notice_text = val.get("noticeText").and_then(|v| v.as_str()).unwrap_or("");
        if let Some(limit_msg) = detect_claude_limit_notice(notice_text) {
            return Err(HubError::QuotaExhausted {
                provider: ProviderId::Claude,
                profile_id: ctx.surface.profile_id.clone(),
                reset_at: None,
                message: limit_msg,
            });
        }
        let count = val.get("count").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let streaming = val
            .get("streaming")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let len = val.get("len").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        if streaming || len != last_len {
            last_activity = Instant::now();
            last_len = len;
            stable_cycles = 0;
        } else if count > baselines.assistant_count && len > 0 {
            stable_cycles += 1;
            if stable_cycles >= 3 {
                break val
                    .get("html")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
            }
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    };

    let copy_sel_json =
        serde_json::to_string(CLAUDE_ACTION_BAR_COPY).unwrap_or_else(|_| "\"\"".to_string());
    ctx.notify_phase(TurnExecutionPhase::Extracting);
    let _ = clear_salvaged_clipboard(ctx.session, Duration::from_millis(500)).await;
    let clicked_copy: bool = ctx
        .session
        .eval_json(
            &format!(
                r#"(() => {{
                    const btns = Array.from(document.querySelectorAll({copy_sel_json}));
                    if (!btns.length) return false;
                    const btn = btns[btns.length - 1];
                    try {{ btn.scrollIntoView({{ block: 'center', behavior: 'instant' }}); }} catch {{}}
                    btn.click();
                    return true;
                }})()"#
            ),
            Duration::from_secs(2),
        )
        .await
        .unwrap_or(false);

    let (raw_response, extraction_source) = if clicked_copy {
        if let Some(clip) = poll_salvaged_clipboard(ctx.session, Duration::from_millis(1_500)).await
        {
            (clip, "clipboard-copy".to_string())
        } else {
            (
                html_to_clean_markdown(&raw_html),
                "dom-markdown".to_string(),
            )
        }
    } else {
        (
            html_to_clean_markdown(&raw_html),
            "dom-markdown".to_string(),
        )
    };

    Ok(ClaudeExtractedResponse {
        raw_response,
        extraction_source,
    })
}

pub(crate) fn build_turn_output(
    ctx: &ClaudeTurnContext<'_>,
    extracted: ClaudeExtractedResponse,
    conversation_id: Option<String>,
    model_select_ms: u64,
    time_to_submit_ms: u64,
) -> WebTextTurnOutput {
    WebTextTurnOutput {
        raw_response: extracted.raw_response,
        conversation_id,
        extraction_source: extracted.extraction_source,
        elapsed_ms: ctx.turn_start.elapsed().as_millis() as u64,
        timing: TurnTimingBreakdown {
            cdp_connect_ms: ctx.cdp_connect_ms,
            model_select_ms,
            time_to_submit_ms,
        },
    }
}
