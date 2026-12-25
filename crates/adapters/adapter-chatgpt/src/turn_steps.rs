//! Các bước nguyên tử (atomic turn steps) dùng chung giữa các chế độ chat của ChatGPT Web.

use crate::selectors::{
    CHATGPT_ASSISTANT_MESSAGE, CHATGPT_ASSISTANT_ROLE_MESSAGE, CHATGPT_COMPOSER,
    CHATGPT_COPY_ASSISTANT_BUTTON, CHATGPT_DOCUMENT_FILE_INPUT, CHATGPT_ERROR_BANNER,
    CHATGPT_SEND_BUTTON, CHATGPT_STOP_BUTTON, CHATGPT_USER_MESSAGE,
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

#[derive(Debug, Clone, Default)]
pub(crate) struct ChatGptDomBaselines {
    pub assistant_count: usize,
    pub user_count: usize,
    pub last_assistant_message_id: String,
    pub last_assistant_text_sig: String,
}

pub(crate) fn js_query_chatgpt_assistant_messages(
    role_sel_json: &str,
    fallback_sel_json: &str,
) -> String {
    format!(
        r#"const __codexChatGptAssistantMessages = () => {{
            const roleNodes = Array.from(document.querySelectorAll({role_sel_json}));
            if (roleNodes.length > 0) return roleNodes;
            return Array.from(document.querySelectorAll({fallback_sel_json}));
        }};"#
    )
}

#[allow(clippy::too_many_arguments)]
pub fn is_chatgpt_new_assistant_message(
    count: usize,
    user_count: usize,
    last_msg_id: &str,
    last_text_sig: &str,
    baseline_assistant_count: usize,
    baseline_user_count: usize,
    baseline_msg_id: &str,
    baseline_text_sig: &str,
) -> bool {
    if count > baseline_assistant_count {
        return true;
    }
    if !last_msg_id.is_empty() && last_msg_id != baseline_msg_id {
        return true;
    }
    count > 0
        && user_count > baseline_user_count
        && !last_text_sig.is_empty()
        && last_text_sig != baseline_text_sig
}

pub fn is_chatgpt_poll_generating(
    stop_visible: bool,
    send_visible_enabled: bool,
    last_turn_has_copy_action: bool,
) -> bool {
    stop_visible && !send_visible_enabled && !last_turn_has_copy_action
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
    let role_sel_json = serde_json::to_string(CHATGPT_ASSISTANT_ROLE_MESSAGE)
        .unwrap_or_else(|_| "\"\"".to_string());
    let msg_sel_json =
        serde_json::to_string(CHATGPT_ASSISTANT_MESSAGE).unwrap_or_else(|_| "\"\"".to_string());
    let user_msg_sel_json =
        serde_json::to_string(CHATGPT_USER_MESSAGE).unwrap_or_else(|_| "\"\"".to_string());
    let query_assistant = js_query_chatgpt_assistant_messages(&role_sel_json, &msg_sel_json);
    let js = format!(
        r#"(() => {{
            {query_assistant}
            const msgs = __codexChatGptAssistantMessages();
            const userCount = document.querySelectorAll({user_msg_sel_json}).length;
            if (!msgs.length) {{
                return {{ assistantCount: 0, userCount, lastMsgId: '', lastTextSig: '' }};
            }}
            const last = msgs[msgs.length - 1];
            const msgHolder = last.closest('[data-message-id]');
            const lastMsgId = String(
                last.getAttribute('data-message-id')
                || (msgHolder && msgHolder.getAttribute('data-message-id'))
                || ''
            ).trim();
            const inner = String(last.innerText || '').trim();
            const text = String(last.textContent || '').trim();
            const best = text.length > inner.length ? text : inner;
            const lastTextSig = best.length > 0
                ? `${{best.length}}:${{best.slice(0, 64)}}:${{best.slice(-64)}}`
                : '';
            return {{ assistantCount: msgs.length, userCount, lastMsgId, lastTextSig }};
        }})()"#
    );
    let val = ctx
        .session
        .eval_value(&js, Duration::from_secs(3))
        .await
        .unwrap_or(serde_json::Value::Null);
    ChatGptDomBaselines {
        assistant_count: val
            .get("assistantCount")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize,
        user_count: val.get("userCount").and_then(|v| v.as_u64()).unwrap_or(0) as usize,
        last_assistant_message_id: val
            .get("lastMsgId")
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
    ctx: &ChatGptTurnContext<'_>,
    prompt_to_send: &str,
    baselines: &ChatGptDomBaselines,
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
    baselines: &ChatGptDomBaselines,
) -> Result<ChatGptExtractedResponse, HubError> {
    ctx.notify_phase(TurnExecutionPhase::Generating);

    let role_sel_json = serde_json::to_string(CHATGPT_ASSISTANT_ROLE_MESSAGE)
        .unwrap_or_else(|_| "\"\"".to_string());
    let msg_sel_json =
        serde_json::to_string(CHATGPT_ASSISTANT_MESSAGE).unwrap_or_else(|_| "\"\"".to_string());
    let user_sel_json =
        serde_json::to_string(CHATGPT_USER_MESSAGE).unwrap_or_else(|_| "\"\"".to_string());
    let stop_sel_json =
        serde_json::to_string(CHATGPT_STOP_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
    let send_sel_json =
        serde_json::to_string(CHATGPT_SEND_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
    let copy_sel_json =
        serde_json::to_string(CHATGPT_COPY_ASSISTANT_BUTTON).unwrap_or_else(|_| "\"\"".to_string());
    let err_sel_json =
        serde_json::to_string(CHATGPT_ERROR_BANNER).unwrap_or_else(|_| "\"\"".to_string());
    let query_assistant = js_query_chatgpt_assistant_messages(&role_sel_json, &msg_sel_json);
    let hard_timeout = Duration::from_millis(ctx.adapter.config.hard_timeout_ms);
    let idle_timeout = Duration::from_millis(ctx.adapter.config.idle_timeout_ms);
    let mut last_activity = Instant::now();
    let mut last_len = 0usize;
    let mut last_was_generating = true;
    let mut last_len_changed = true;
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
        let should_scroll = last_len == 0 || last_was_generating || last_len_changed;
        let poll_js = format!(
            r#"(() => {{
                {query_assistant}
                const isVis = (el) => {{
                    if (!el || !el.isConnected) return false;
                    const r = el.getBoundingClientRect();
                    const st = getComputedStyle(el);
                    return r.width > 0 && r.height > 0 && st.display !== 'none' && st.visibility !== 'hidden';
                }};
                const msgs = __codexChatGptAssistantMessages();
                const userCount = document.querySelectorAll({user_sel_json}).length;
                const stopVisible = Array.from(document.querySelectorAll({stop_sel_json})).some(isVis);
                const sendBtn = Array.from(document.querySelectorAll({send_sel_json})).find(isVis);
                const sendVisibleEnabled = Boolean(
                    sendBtn && !sendBtn.disabled && sendBtn.getAttribute('aria-disabled') !== 'true'
                );
                const errEl = Array.from(document.querySelectorAll({err_sel_json})).find(isVis);
                const errText = errEl ? (errEl.innerText || errEl.textContent || '').trim() : '';
                if (!msgs.length) {{
                    return {{
                        count: 0,
                        userCount,
                        lastMsgId: '',
                        lastTextSig: '',
                        stopVisible,
                        sendVisibleEnabled,
                        lastTurnHasCopyAction: false,
                        html: '',
                        len: 0,
                        errText
                    }};
                }}
                const last = msgs[msgs.length - 1];
                const msgHolder = last.closest('[data-message-id]');
                const lastMsgId = String(
                    last.getAttribute('data-message-id')
                    || (msgHolder && msgHolder.getAttribute('data-message-id'))
                    || ''
                ).trim();
                const findTurnContainer = (node) => {{
                    const direct = node.closest('article, [data-testid^="conversation-turn-"]');
                    if (direct) return direct;
                    let cur = node.parentElement;
                    for (let i = 0; i < 6 && cur && cur !== document.body; i++) {{
                        if (cur.querySelector('button[data-testid="copy-turn-action-button"]')) return cur;
                        cur = cur.parentElement;
                    }}
                    return node.parentElement || node;
                }};
                const turnContainer = findTurnContainer(last);
                const isTurnCopyBtn = (el) => isVis(el)
                    && !el.closest('[data-message-author-role="user"], pre, code-block, .cm-editor, .contain-inline-size');
                const hasCopyPrimary = Array.from(turnContainer.querySelectorAll('button[data-testid="copy-turn-action-button"]'))
                    .some(isTurnCopyBtn);
                const hasCopyFallback = Array.from(turnContainer.querySelectorAll({copy_sel_json}))
                    .some(isTurnCopyBtn);
                const lastTurnHasCopyAction = hasCopyPrimary || hasCopyFallback;
                if ({should_scroll}) {{
                    {JS_SCROLL_ELEMENT_TO_BOTTOM}
                    __codexScrollToBottom(last);
                }}
                const serializeHtmlPreservingCodeMirror = (root) => {{
                    const cmNodes = Array.from(root.querySelectorAll('.cm-content'));
                    if (!cmNodes.length) return root.innerHTML || '';
                    const clone = root.cloneNode(true);
                    Array.from(clone.querySelectorAll('.cm-content')).forEach((cm) => {{
                        const lines = Array.from(cm.querySelectorAll('.cm-line')).map((l) => l.textContent || '');
                        const codeText = lines.length ? lines.join('\n') : (cm.textContent || '');
                        const pre = document.createElement('pre');
                        const code = document.createElement('code');
                        code.className = 'language-markdown';
                        code.textContent = codeText;
                        pre.appendChild(code);
                        const host = cm.closest('pre') || cm.closest('.cm-editor') || cm;
                        host.replaceWith(pre);
                    }});
                    return clone.innerHTML || '';
                }};
                const mdSelector = '[data-markdown-text-style="assistant-message"], .markdown';
                const mdNodes = Array.from(last.querySelectorAll(mdSelector))
                    .filter((el) => {{
                        if (el.closest('[data-testid*="thought" i], [data-testid*="reasoning" i]')) return false;
                        const parentMd = el.parentElement && el.parentElement.closest(mdSelector);
                        return !parentMd || !last.contains(parentMd);
                    }});
                const html = mdNodes.length > 0
                    ? mdNodes.map((n) => serializeHtmlPreservingCodeMirror(n)).join('\n\n')
                    : serializeHtmlPreservingCodeMirror(last);
                const inner = String(last.innerText || '').trim();
                const text = String(last.textContent || '').trim();
                const best = text.length > inner.length ? text : inner;
                const lastTextSig = best.length > 0
                    ? `${{best.length}}:${{best.slice(0, 64)}}:${{best.slice(-64)}}`
                    : '';
                return {{
                    count: msgs.length,
                    userCount,
                    lastMsgId,
                    lastTextSig,
                    stopVisible,
                    sendVisibleEnabled,
                    lastTurnHasCopyAction,
                    html,
                    len: Math.max(inner.length, text.length),
                    errText
                }};
            }})()"#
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
        let user_count = val.get("userCount").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let last_msg_id = val.get("lastMsgId").and_then(|v| v.as_str()).unwrap_or("");
        let last_text_sig = val
            .get("lastTextSig")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let stop_visible = val
            .get("stopVisible")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let send_visible_enabled = val
            .get("sendVisibleEnabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let last_turn_has_copy_action = val
            .get("lastTurnHasCopyAction")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let generating = is_chatgpt_poll_generating(
            stop_visible,
            send_visible_enabled,
            last_turn_has_copy_action,
        );
        let is_new = is_chatgpt_new_assistant_message(
            count,
            user_count,
            last_msg_id,
            last_text_sig,
            baselines.assistant_count,
            baselines.user_count,
            &baselines.last_assistant_message_id,
            &baselines.last_assistant_text_sig,
        );
        let len = val.get("len").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let len_changed = len != last_len;
        last_was_generating = generating;
        last_len_changed = len_changed;
        if generating || len_changed {
            last_activity = Instant::now();
            last_len = len;
            stable_cycles = 0;
        } else if is_new && len > 0 {
            stable_cycles += 1;
            let required_cycles = if last_turn_has_copy_action { 2 } else { 3 };
            if stable_cycles >= required_cycles {
                break val
                    .get("html")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
            }
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    };

    ctx.notify_phase(TurnExecutionPhase::Extracting);
    install_salvage_step(ctx).await;
    let _ = clear_salvaged_clipboard(ctx.session, Duration::from_millis(500)).await;
    let clicked_copy: bool = ctx
        .session
        .eval_json(
            &format!(
                r#"(() => {{
                    {query_assistant}
                    const isVis = (el) => {{
                        if (!el || !el.isConnected) return false;
                        const r = el.getBoundingClientRect();
                        return r.width > 0 && r.height > 0;
                    }};
                    const msgs = __codexChatGptAssistantMessages();
                    const last = msgs.length ? msgs[msgs.length - 1] : null;
                    const findTurnContainer = (node) => {{
                        if (!node) return document;
                        const direct = node.closest('article, [data-testid^="conversation-turn-"]');
                        if (direct) return direct;
                        let cur = node.parentElement;
                        for (let i = 0; i < 6 && cur && cur !== document.body; i++) {{
                            if (cur.querySelector('button[data-testid="copy-turn-action-button"]')) return cur;
                            cur = cur.parentElement;
                        }}
                        return node.parentElement || document;
                    }};
                    const turnContainer = findTurnContainer(last);
                    const isTurnCopyBtn = (el) => isVis(el)
                        && !el.closest('[data-message-author-role="user"], pre, code-block, .cm-editor, .contain-inline-size');
                    const scopedPrimary = Array.from(turnContainer.querySelectorAll('button[data-testid="copy-turn-action-button"]'))
                        .filter(isTurnCopyBtn);
                    const scopedFallback = Array.from(turnContainer.querySelectorAll({copy_sel_json}))
                        .filter(isTurnCopyBtn);
                    const primary = scopedPrimary.length
                        ? scopedPrimary
                        : Array.from(document.querySelectorAll('button[data-testid="copy-turn-action-button"]'))
                            .filter(isTurnCopyBtn);
                    const fallback = scopedFallback.length
                        ? scopedFallback
                        : Array.from(document.querySelectorAll({copy_sel_json}))
                            .filter(isTurnCopyBtn);
                    const btns = primary.length ? primary : fallback;
                    if (!btns.length) return false;
                    const btn = btns[btns.length - 1];
                    try {{ btn.scrollIntoView({{ block: 'center', behavior: 'instant' }}); }} catch {{}}
                    const r = btn.getBoundingClientRect();
                    const opts = {{ bubbles: true, cancelable: true, view: window, button: 0, pointerId: 1, isPrimary: true, clientX: r.left + r.width / 2, clientY: r.top + r.height / 2 }};
                    try {{ btn.dispatchEvent(new PointerEvent('pointerdown', {{ ...opts, buttons: 1 }})); }} catch {{}}
                    try {{ btn.dispatchEvent(new MouseEvent('mousedown', {{ ...opts, buttons: 1 }})); }} catch {{}}
                    try {{ btn.dispatchEvent(new PointerEvent('pointerup', {{ ...opts, buttons: 0 }})); }} catch {{}}
                    try {{ btn.dispatchEvent(new MouseEvent('mouseup', {{ ...opts, buttons: 0 }})); }} catch {{}}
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_new_chatgpt_assistant_message_via_count_id_or_sig() {
        // Tăng số lượng assistant message
        assert!(is_chatgpt_new_assistant_message(
            2, 2, "id-1", "sig-1", 1, 1, "id-1", "sig-1"
        ));
        // Số lượng giữ nguyên nhưng đổi data-message-id (Thinking gập lại / DOM virtualized)
        assert!(is_chatgpt_new_assistant_message(
            1, 2, "id-2", "sig-1", 1, 1, "id-1", "sig-1"
        ));
        // Số lượng & id giữ nguyên/trống nhưng user tăng + chữ ký text đổi
        assert!(is_chatgpt_new_assistant_message(
            1,
            2,
            "",
            "20:hello:world",
            1,
            1,
            "",
            "10:old:text"
        ));
        // Không có tín hiệu mới
        assert!(!is_chatgpt_new_assistant_message(
            1, 1, "id-1", "sig-1", 1, 1, "id-1", "sig-1"
        ));
        assert!(!is_chatgpt_new_assistant_message(
            0, 1, "", "", 0, 0, "", ""
        ));
    }

    #[test]
    fn poll_generating_ignores_hidden_or_stale_stop_button() {
        // Chỉ coi là đang sinh khi Stop hiển thị, Send chưa bật và turn cuối chưa có nút Copy
        assert!(is_chatgpt_poll_generating(true, false, false));
        assert!(!is_chatgpt_poll_generating(false, false, false));
        assert!(!is_chatgpt_poll_generating(true, true, false));
        assert!(!is_chatgpt_poll_generating(true, false, true));
    }
}
