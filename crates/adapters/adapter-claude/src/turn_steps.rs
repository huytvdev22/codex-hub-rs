//! Các bước nguyên tử (atomic turn steps) dùng chung giữa các chế độ chat của Claude Web.

use crate::model_discovery;
use crate::selectors::{
    CLAUDE_ACTION_BAR_COPY, CLAUDE_ASSISTANT_MESSAGE, CLAUDE_ASSISTANT_STREAMING, CLAUDE_COMPOSER,
    CLAUDE_FILE_INPUT, CLAUDE_STOP_BUTTON, CLAUDE_USER_MESSAGE,
};
use crate::{
    check_claude_limit_on_session, clean_claude_limit_summary, detect_claude_limit_notice,
    extract_claude_reset_hint, is_claude_auth_url, js_claude_limit_probe_helpers,
    select_claude_effort_level, submit_claude_prompt_verified, wait_for_composer, ClaudeAdapter,
};
use hub_cdp::{
    attach_in_memory_files, clear_salvaged_clipboard, eval_poll_json_object,
    install_clipboard_salvage, is_new_assistant_response, poll_dom_response,
    poll_salvaged_clipboard, CdpPageSession, DomPollConfig, DomPollProbeOutcome, DomPollStep,
    DomTurnBaseline, DomTurnProgress, EvalPollError, FileAttachMode, HumanInteractionDriver,
    InMemoryFile, InsertTextOptions, JS_SCROLL_ELEMENT_TO_BOTTOM,
};
use hub_core::{
    AcquiredSurfaceDescriptor, HubError, ProviderId, TurnExecutionPhase, TurnPhaseSink,
    TurnTimingBreakdown, WebTextTurnInput, WebTextTurnOutput,
};
use hub_protocol::{
    build_long_prompt_attachment, count_non_image_documents, html_to_clean_markdown,
};
use std::time::{Duration, Instant};

const CLAUDE_LONG_PROMPT_ATTACH_THRESHOLD_CHARS: usize = 24_000;
const CLAUDE_MAX_DOCUMENT_ATTACHMENTS: usize = 2;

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

pub(crate) type ClaudeDomBaselines = DomTurnBaseline;

fn js_claude_assistant_dom_helpers(msg_sel_json: &str) -> String {
    format!(
        r#"const __codexClaudeNodeText = (node) => {{
            if (!node) return '';
            const inner = String(node.innerText || '').trim();
            const text = String(node.textContent || '').trim();
            return text.length > inner.length ? text : inner;
        }};
        const __codexClaudeFindTurnContainer = (node) => {{
            if (!node) return document;
            return node.closest('[data-testid^="conversation-turn"], [data-test-render-count], article')
                || node.parentElement
                || node;
        }};
        const __codexClaudeAnalyzeDom = () => {{
            const msgs = Array.from(document.querySelectorAll({msg_sel_json}));
            const nonEmpty = msgs.filter((m) => __codexClaudeNodeText(m).length > 0);
            const turnSet = new Set(msgs.map((m) => __codexClaudeFindTurnContainer(m)));
            const last = nonEmpty.length > 0
                ? nonEmpty[nonEmpty.length - 1]
                : (msgs.length > 0 ? msgs[msgs.length - 1] : null);
            if (!last) {{
                return {{
                    count: msgs.length,
                    nonEmptyCount: nonEmpty.length,
                    turnCount: turnSet.size,
                    last: null,
                    turnContainer: document,
                    lastMsgId: '',
                    lastTurnId: '',
                    lastTextSig: '',
                    len: 0
                }};
            }}
            const turnContainer = __codexClaudeFindTurnContainer(last);
            const lastMsgId = String(
                last.getAttribute('data-message-id')
                || last.getAttribute('data-uuid')
                || ''
            ).trim();
            const lastTurnId = turnContainer && typeof turnContainer.getAttribute === 'function'
                ? String(
                    turnContainer.getAttribute('data-testid')
                    || turnContainer.getAttribute('data-test-render-count')
                    || turnContainer.getAttribute('data-turn-id')
                    || ''
                ).trim()
                : '';
            const best = __codexClaudeNodeText(last);
            const lastTextSig = best.length > 0
                ? `${{best.length}}:${{best.slice(0, 64)}}:${{best.slice(-64)}}`
                : '';
            return {{
                count: msgs.length,
                nonEmptyCount: nonEmpty.length,
                turnCount: turnSet.size,
                last,
                turnContainer,
                lastMsgId,
                lastTurnId,
                lastTextSig,
                len: best.length
            }};
        }};"#
    )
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
    .await?;
    check_claude_limit_on_session(ctx.session, &ctx.surface.profile_id).await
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
    let mut non_image_docs_attached = 0usize;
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
        match attach_res {
            Ok(n) if n > 0 => {
                non_image_docs_attached = count_non_image_documents(&input.documents);
            }
            _ => {
                if let Some(fallback) = input.fallback_prompt_without_documents.clone() {
                    prompt_to_send = fallback;
                }
            }
        }
    }

    let prompt_chars = prompt_to_send.chars().count();
    if prompt_chars > CLAUDE_LONG_PROMPT_ATTACH_THRESHOLD_CHARS
        && non_image_docs_attached < CLAUDE_MAX_DOCUMENT_ATTACHMENTS
    {
        let pkg = build_long_prompt_attachment(&prompt_to_send);
        let files = [InMemoryFile::from(&pkg.document)];
        match attach_in_memory_files(
            ctx.session,
            CLAUDE_FILE_INPUT,
            &files,
            FileAttachMode::DataTransfer,
            Duration::from_secs(10),
        )
        .await
        {
            Ok(n) if n > 0 => {
                tokio::time::sleep(Duration::from_millis(400)).await;
                tracing::info!(
                    profile_id = %ctx.surface.profile_id,
                    prompt_chars,
                    attached_files = n,
                    file_name = %pkg.document.name,
                    kind = ?pkg.kind,
                    "Đã đóng gói prompt dài Claude thành tệp đính kèm"
                );
                prompt_to_send = pkg.short_prompt;
            }
            Ok(_) => {
                tracing::warn!(
                    profile_id = %ctx.surface.profile_id,
                    prompt_chars,
                    file_name = %pkg.document.name,
                    "Claude nhận 0 tệp đính kèm prompt dài; tiếp tục thử chèn trực tiếp"
                );
            }
            Err(err) => {
                tracing::warn!(
                    profile_id = %ctx.surface.profile_id,
                    prompt_chars,
                    file_name = %pkg.document.name,
                    error = %err,
                    "Không đính kèm được tệp prompt dài trên Claude; tiếp tục thử chèn trực tiếp"
                );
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
    let helpers = js_claude_assistant_dom_helpers(&msg_sel_json);
    let js = format!(
        r#"(() => {{
            {helpers}
            const a = __codexClaudeAnalyzeDom();
            return {{
                assistantCount: a.count,
                nonEmptyCount: a.nonEmptyCount,
                turnCount: a.turnCount,
                userCount: document.querySelectorAll({user_msg_sel_json}).length,
                lastMsgId: a.lastMsgId,
                lastTurnId: a.lastTurnId,
                lastTextSig: a.lastTextSig
            }};
        }})()"#
    );
    let val = ctx
        .session
        .eval_value(&js, Duration::from_secs(3))
        .await
        .unwrap_or(serde_json::Value::Null);
    ClaudeDomBaselines {
        assistant_count: val
            .get("assistantCount")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize,
        non_empty_assistant_count: val
            .get("nonEmptyCount")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize,
        assistant_turn_count: val.get("turnCount").and_then(|v| v.as_u64()).unwrap_or(0) as usize,
        user_count: val.get("userCount").and_then(|v| v.as_u64()).unwrap_or(0) as usize,
        last_assistant_message_id: val
            .get("lastMsgId")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        last_turn_id: val
            .get("lastTurnId")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        last_assistant_text_sig: val
            .get("lastTextSig")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
    }
}

pub(crate) async fn compose_and_submit_step(
    ctx: &ClaudeTurnContext<'_>,
    prompt_to_send: &str,
    baselines: &ClaudeDomBaselines,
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
    baselines: &ClaudeDomBaselines,
) -> Result<ClaudeExtractedResponse, HubError> {
    ctx.notify_phase(TurnExecutionPhase::Generating);

    let msg_sel_json =
        serde_json::to_string(CLAUDE_ASSISTANT_MESSAGE).unwrap_or_else(|_| "\"\"".to_string());
    let user_sel_json =
        serde_json::to_string(CLAUDE_USER_MESSAGE).unwrap_or_else(|_| "\"\"".to_string());
    let stream_sel_json =
        serde_json::to_string(CLAUDE_ASSISTANT_STREAMING).unwrap_or_else(|_| "\"\"".to_string());
    let stop_sel_json =
        serde_json::to_string(CLAUDE_STOP_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
    let copy_sel_json =
        serde_json::to_string(CLAUDE_ACTION_BAR_COPY).unwrap_or_else(|_| "\"\"".to_string());
    let helpers = js_claude_assistant_dom_helpers(&msg_sel_json);
    let limit_helpers = js_claude_limit_probe_helpers();
    let poll_config = {
        let mut cfg = DomPollConfig::new(
            "Claude",
            ctx.surface.profile_id.clone(),
            ctx.turn_start,
            Duration::from_millis(ctx.adapter.config.hard_timeout_ms),
            Duration::from_millis(ctx.adapter.config.idle_timeout_ms),
        );
        cfg.stale_generating_with_copy_timeout = Some(Duration::from_secs(6));
        cfg
    };

    let raw_html = poll_dom_response(ctx.session, poll_config, |hints| {
        let helpers = helpers.as_str();
        let limit_helpers = limit_helpers.as_str();
        let user_sel_json = user_sel_json.as_str();
        let stream_sel_json = stream_sel_json.as_str();
        let stop_sel_json = stop_sel_json.as_str();
        let copy_sel_json = copy_sel_json.as_str();
        async move {
            let should_scroll =
                hints.last_len == 0 || hints.last_was_generating || hints.last_len_changed;
            let poll_js = format!(
                r#"(() => {{
                    {helpers}
                    {limit_helpers}
                    const isVis = (el) => {{
                        if (!el || !el.isConnected) return false;
                        const r = el.getBoundingClientRect();
                        const st = getComputedStyle(el);
                        return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
                    }};
                    const a = __codexClaudeAnalyzeDom();
                    const userCount = document.querySelectorAll({user_sel_json}).length;
                    const stopVisible = Array.from(document.querySelectorAll({stop_sel_json})).some(isVis);
                    const streamVisible = Array.from(document.querySelectorAll({stream_sel_json})).some(isVis);
                    const streaming = stopVisible || streamVisible;
                    const limitProbe = __codexClaudeProbeLimit();
                    const limitBlocked = Boolean(limitProbe && limitProbe.blocked);
                    const limitText = String((limitProbe && limitProbe.text) || '');
                    if (!a.last) {{
                        return {{
                            count: a.count,
                            nonEmptyCount: a.nonEmptyCount,
                            turnCount: a.turnCount,
                            userCount,
                            lastMsgId: '',
                            lastTurnId: '',
                            lastTextSig: '',
                            streaming,
                            hasCopy: false,
                            html: '',
                            len: 0,
                            limitBlocked,
                            limitText
                        }};
                    }}
                    const hasCopy = Array.from((a.turnContainer || document).querySelectorAll({copy_sel_json})).some(isVis);
                    if ({should_scroll}) {{
                        {JS_SCROLL_ELEMENT_TO_BOTTOM}
                        __codexScrollToBottom(a.last);
                    }}
                    return {{
                        count: a.count,
                        nonEmptyCount: a.nonEmptyCount,
                        turnCount: a.turnCount,
                        userCount,
                        lastMsgId: a.lastMsgId,
                        lastTurnId: a.lastTurnId,
                        lastTextSig: a.lastTextSig,
                        streaming,
                        hasCopy,
                        html: a.last.innerHTML || '',
                        len: a.len,
                        limitBlocked,
                        limitText
                    }};
                }})()"#
            );
            let val =
                match eval_poll_json_object(ctx.session, &poll_js, Duration::from_secs(5), "Claude")
                    .await
                {
                    Ok(v) => v,
                    Err(EvalPollError::Closed(err)) => return DomPollProbeOutcome::FatalError(err),
                    Err(EvalPollError::Transient(err)) => {
                        return DomPollProbeOutcome::TransientError(err);
                    }
                };
            let limit_blocked = val
                .get("limitBlocked")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let limit_text = val.get("limitText").and_then(|v| v.as_str()).unwrap_or("");
            if limit_blocked || detect_claude_limit_notice(limit_text).is_some() {
                let clean = detect_claude_limit_notice(limit_text).unwrap_or_else(|| {
                    let c = clean_claude_limit_summary(limit_text);
                    if c.is_empty() {
                        "Đã chạm giới hạn gửi tin nhắn trên Claude".to_string()
                    } else {
                        c
                    }
                });
                let reset_at = extract_claude_reset_hint(&clean);
                return DomPollProbeOutcome::FatalError(HubError::QuotaExhausted {
                    provider: ProviderId::Claude,
                    profile_id: ctx.surface.profile_id.clone(),
                    reset_at,
                    message: clean,
                });
            }
            let count = val.get("count").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let non_empty_count = val
                .get("nonEmptyCount")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as usize;
            let turn_count = val.get("turnCount").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let user_count = val.get("userCount").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let last_msg_id = val.get("lastMsgId").and_then(|v| v.as_str()).unwrap_or("");
            let last_turn_id = val.get("lastTurnId").and_then(|v| v.as_str()).unwrap_or("");
            let last_text_sig = val
                .get("lastTextSig")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let streaming = val
                .get("streaming")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let has_copy = val
                .get("hasCopy")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let len = val.get("len").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let html = val
                .get("html")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let is_new = is_new_assistant_response(
                &DomTurnProgress {
                    count,
                    non_empty_count,
                    turn_count,
                    user_count,
                    last_msg_id,
                    last_turn_id,
                    last_text_sig,
                },
                baselines,
            );
            let diag = format!(
                "count={count}/{}, nonEmpty={non_empty_count}/{}, turns={turn_count}/{}, user={user_count}/{}, isNew={is_new}, len={len}, lastLen={}, streaming={streaming}, hasCopy={has_copy}",
                baselines.assistant_count,
                baselines.non_empty_assistant_count,
                baselines.assistant_turn_count,
                baselines.user_count,
                hints.last_len,
            );
            DomPollProbeOutcome::Sample(DomPollStep {
                is_new,
                generating: streaming,
                text_len: len,
                extra_activity_metric: 0,
                has_copy_action: has_copy,
                can_finalize: true,
                required_stable_cycles: if has_copy { 2 } else { 3 },
                payload: html,
                diag,
            })
        }
    })
    .await?;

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
