//! Các bước nguyên tử (atomic turn steps) dùng chung giữa các chế độ chat của ChatGPT Web.

use crate::selectors::{
    CHATGPT_ASSISTANT_MESSAGE, CHATGPT_COMPOSER, CHATGPT_COPY_ASSISTANT_BUTTON,
    CHATGPT_DOCUMENT_FILE_INPUT, CHATGPT_ERROR_BANNER, CHATGPT_STOP_BUTTON, CHATGPT_USER_MESSAGE,
};
use crate::{
    detect_chatgpt_limit_message, is_chatgpt_auth_url, select_preferred_chatgpt_response,
    submit_chatgpt_prompt_verified, wait_for_composer, ChatGptAdapter,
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

pub(crate) struct ChatGptTurnContext<'a> {
    pub adapter: &'a ChatGptAdapter,
    pub surface: &'a AcquiredSurfaceDescriptor,
    pub session: &'a CdpPageSession,
    pub phase_sink: Option<&'a dyn TurnPhaseSink>,
    pub turn_start: Instant,
    pub cdp_connect_ms: u64,
}

impl ChatGptTurnContext<'_> {
    pub(crate) fn notify_phase(&self, phase: TurnExecutionPhase) {
        if let Some(sink) = self.phase_sink {
            sink.on_phase(phase);
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ChatGptDomBaselines {
    pub assistant_count: usize,
    pub user_count: usize,
}

pub(crate) struct ChatGptExtractedResponse {
    pub raw_response: String,
    pub extraction_source: String,
}

pub(crate) async fn read_current_url_and_verify_not_auth(
    ctx: &ChatGptTurnContext<'_>,
) -> Result<String, HubError> {
    let cur_url: String = ctx
        .session
        .eval_json("location.href", Duration::from_secs(3))
        .await
        .unwrap_or_default();
    if is_chatgpt_auth_url(&cur_url) {
        return Err(HubError::AuthRequired {
            provider: ProviderId::ChatGpt,
            profile_id: ctx.surface.profile_id.clone(),
            message: "Phiên ChatGPT chưa đăng nhập hoặc đã hết hạn.".to_string(),
        });
    }
    Ok(cur_url)
}

pub(crate) async fn verify_cloudflare_and_wait_composer(
    ctx: &ChatGptTurnContext<'_>,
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

pub(crate) async fn install_salvage_step(ctx: &ChatGptTurnContext<'_>) {
    let _ = install_clipboard_salvage(
        ctx.session,
        Some(ctx.adapter.base_url()),
        true,
        Duration::from_secs(2),
    )
    .await;
}

pub(crate) async fn select_capability_step(
    ctx: &ChatGptTurnContext<'_>,
    input: &WebTextTurnInput,
) -> u64 {
    ctx.notify_phase(TurnExecutionPhase::SelectingModel);
    ctx.adapter
        .select_capability_if_needed(
            ctx.session,
            &input.model_slug,
            input.reasoning_effort.as_deref(),
        )
        .await
}

pub(crate) async fn attach_documents_step(
    ctx: &ChatGptTurnContext<'_>,
    input: &WebTextTurnInput,
    doc_cache_key: Option<&str>,
) -> String {
    ctx.notify_phase(TurnExecutionPhase::Submitting);
    let mut prompt_to_send = input.prompt.clone();
    if !input.documents.is_empty() {
        let files: Vec<InMemoryFile> = if let Some(cid) = doc_cache_key {
            let mut cache = ctx.adapter.doc_cache.lock().await;
            cache.filter_uncached(cid, &input.documents)
        } else {
            input.documents.iter().map(InMemoryFile::from).collect()
        };
        if !files.is_empty() {
            let attach_res = attach_in_memory_files(
                ctx.session,
                CHATGPT_DOCUMENT_FILE_INPUT,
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
    }
    prompt_to_send
}

pub(crate) async fn read_dom_baselines(ctx: &ChatGptTurnContext<'_>) -> ChatGptDomBaselines {
    let msg_sel_json =
        serde_json::to_string(CHATGPT_ASSISTANT_MESSAGE).unwrap_or_else(|_| "\"\"".to_string());
    let user_msg_sel_json =
        serde_json::to_string(CHATGPT_USER_MESSAGE).unwrap_or_else(|_| "\"\"".to_string());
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
    ChatGptDomBaselines {
        assistant_count,
        user_count,
    }
}

pub(crate) async fn compose_and_submit_step(
    ctx: &ChatGptTurnContext<'_>,
    prompt_to_send: &str,
    baselines: ChatGptDomBaselines,
) -> Result<u64, HubError> {
    let driver = HumanInteractionDriver::new(ctx.adapter.config.interaction_profile);
    driver
        .insert_text(
            ctx.session,
            CHATGPT_COMPOSER,
            prompt_to_send,
            InsertTextOptions::default(),
            Duration::from_secs(10),
        )
        .await?;

    submit_chatgpt_prompt_verified(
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
    ctx: &ChatGptTurnContext<'_>,
    baselines: ChatGptDomBaselines,
) -> Result<ChatGptExtractedResponse, HubError> {
    ctx.notify_phase(TurnExecutionPhase::Generating);

    let msg_sel_json =
        serde_json::to_string(CHATGPT_ASSISTANT_MESSAGE).unwrap_or_else(|_| "\"\"".to_string());
    let stop_sel_json =
        serde_json::to_string(CHATGPT_STOP_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
    let err_sel_json =
        serde_json::to_string(CHATGPT_ERROR_BANNER).unwrap_or_else(|_| "\"\"".to_string());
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
                message: "Quá thời gian tối đa chờ ChatGPT phản hồi.".to_string(),
            });
        }
        if last_activity.elapsed() >= idle_timeout {
            return Err(HubError::BrowserIdleTimeout {
                elapsed_ms: last_activity.elapsed().as_millis() as u64,
                message: "ChatGPT ngừng cập nhật quá thời gian chờ.".to_string(),
            });
        }
        if ctx.session.is_closed() {
            return Err(HubError::Upstream(
                "Cửa sổ/phiên trình duyệt ChatGPT đã bị đóng giữa chừng.".to_string(),
            ));
        }
        let poll_js = format!(
            r#"(() => {{
                const msgs = Array.from(document.querySelectorAll({msg_sel_json}));
                const generating = Boolean(document.querySelector({stop_sel_json}));
                const errEl = document.querySelector({err_sel_json});
                const errText = errEl ? (errEl.innerText || errEl.textContent || '').trim() : '';
                if (msgs.length <= {baseline_count}) {{
                    return {{ count: msgs.length, generating, html: '', len: 0, errText }};
                }}
                const last = msgs[msgs.length - 1];
                {JS_SCROLL_ELEMENT_TO_BOTTOM}
                __codexScrollToBottom(last);
                const html = last.innerHTML || '';
                const txt = last.innerText || last.textContent || '';
                return {{ count: msgs.length, generating, html, len: txt.length, errText }};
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
                        "Cửa sổ/phiên trình duyệt ChatGPT đã bị đóng giữa chừng.".to_string(),
                    ));
                }
                consecutive_eval_errors += 1;
                if consecutive_eval_errors >= 3 {
                    return Err(err);
                }
                serde_json::Value::Null
            }
        };
        let err_text = val.get("errText").and_then(|v| v.as_str()).unwrap_or("");
        if let Some(limit_msg) = detect_chatgpt_limit_message(err_text) {
            return Err(HubError::QuotaExhausted {
                provider: ProviderId::ChatGpt,
                profile_id: ctx.surface.profile_id.clone(),
                reset_at: None,
                message: limit_msg,
            });
        }
        let count = val.get("count").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let generating = val
            .get("generating")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let len = val.get("len").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        if generating || len != last_len {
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
        serde_json::to_string(CHATGPT_COPY_ASSISTANT_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
    ctx.notify_phase(TurnExecutionPhase::Extracting);
    install_salvage_step(ctx).await;
    let _ = clear_salvaged_clipboard(ctx.session, Duration::from_millis(500)).await;
    let clicked_copy: bool = ctx
        .session
        .eval_json(
            &format!(
                r#"(() => {{
                    const isVis = (el) => {{
                        if (!el || !el.isConnected) return false;
                        const r = el.getBoundingClientRect();
                        return r.width > 0 && r.height > 0;
                    }};
                    const primary = Array.from(document.querySelectorAll('button[data-testid="copy-turn-action-button"]'))
                        .filter((el) => isVis(el) && !el.closest('[data-message-author-role="user"]'));
                    const fallback = Array.from(document.querySelectorAll({copy_sel_json}))
                        .filter((el) => isVis(el) && !el.closest('[data-message-author-role="user"], pre, code-block'));
                    const btns = primary.length ? primary : fallback;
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

    let dom_markdown = html_to_clean_markdown(&raw_html);
    let copied = if clicked_copy {
        poll_salvaged_clipboard(ctx.session, Duration::from_millis(1_500)).await
    } else {
        None
    };
    let (raw_response, extraction_source) =
        select_preferred_chatgpt_response(copied.as_deref(), &dom_markdown);

    Ok(ChatGptExtractedResponse {
        raw_response,
        extraction_source: extraction_source.to_string(),
    })
}

pub(crate) fn build_turn_output(
    ctx: &ChatGptTurnContext<'_>,
    extracted: ChatGptExtractedResponse,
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
