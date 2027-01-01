//! Các bước nguyên tử (atomic turn steps) dùng chung giữa các chế độ chat của ChatGPT Web.

use crate::selectors::{
    CHATGPT_ANY_FILE_INPUT, CHATGPT_ASSISTANT_MESSAGE, CHATGPT_ASSISTANT_ROLE_MESSAGE,
    CHATGPT_COMPOSER, CHATGPT_COPY_ASSISTANT_BUTTON, CHATGPT_DOCUMENT_FILE_INPUT,
    CHATGPT_ERROR_BANNER, CHATGPT_SEND_BUTTON, CHATGPT_STOP_BUTTON, CHATGPT_USER_MESSAGE,
};
use crate::{
    detect_chatgpt_limit_message, is_chatgpt_auth_url, select_preferred_chatgpt_response,
    submit_chatgpt_prompt_verified, wait_for_composer, ChatGptAdapter,
    CHATGPT_LONG_PROMPT_ATTACH_THRESHOLD_CHARS, CHATGPT_MAX_DOCUMENT_ATTACHMENTS,
    CHATGPT_REACTIVE_ATTACH_MIN_CHARS,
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

pub type ChatGptDomBaselines = DomTurnBaseline;
pub type ChatGptDomProgress<'a> = DomTurnProgress<'a>;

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

pub(crate) fn js_chatgpt_assistant_dom_helpers(
    role_sel_json: &str,
    fallback_sel_json: &str,
) -> String {
    let query_msgs = js_query_chatgpt_assistant_messages(role_sel_json, fallback_sel_json);
    format!(
        r#"{query_msgs}
        const __codexChatGptFindTurnContainer = (node) => {{
            if (!node) return document;
            const direct = node.closest('article, [data-testid^="conversation-turn-"]');
            if (direct) return direct;
            let cur = node.parentElement;
            for (let i = 0; i < 6 && cur && cur !== document.body; i++) {{
                if (cur.querySelector('button[data-testid="copy-turn-action-button"]')) return cur;
                cur = cur.parentElement;
            }}
            return node.parentElement || node;
        }};
        const __codexChatGptNodeTextExcludingThoughts = (node) => {{
            if (!node) return '';
            const cmNodes = Array.from(node.querySelectorAll('.cm-content'));
            if (cmNodes.length > 0) {{
                const clone = node.cloneNode(true);
                Array.from(clone.querySelectorAll('[data-testid*="thought" i], [data-testid*="reasoning" i]')).forEach((el) => el.remove());
                Array.from(clone.querySelectorAll('.cm-content')).forEach((cm) => {{
                    const lines = Array.from(cm.querySelectorAll('.cm-line')).map((l) => l.textContent || '');
                    const codeText = lines.length ? lines.join('\n') : (cm.textContent || '');
                    const host = cm.closest('pre') || cm.closest('.cm-editor') || cm;
                    host.replaceWith(document.createTextNode(codeText));
                }});
                return String(clone.textContent || '').trim();
            }}
            const hasThought = Boolean(node.querySelector('[data-testid*="thought" i], [data-testid*="reasoning" i]'));
            if (!hasThought) {{
                const inner = String(node.innerText || '').trim();
                const text = String(node.textContent || '').trim();
                return text.length > inner.length ? text : inner;
            }}
            const clone = node.cloneNode(true);
            Array.from(clone.querySelectorAll('[data-testid*="thought" i], [data-testid*="reasoning" i]')).forEach((el) => el.remove());
            return String(clone.textContent || '').trim();
        }};
        const __codexChatGptExtractCleanText = (root) => {{
            if (!root) return '';
            const mdSelector = '[data-markdown-text-style="assistant-message"], .markdown';
            const mdNodes = Array.from(root.querySelectorAll(mdSelector))
                .filter((el) => {{
                    if (el.closest('[data-testid*="thought" i], [data-testid*="reasoning" i]')) return false;
                    const parentMd = el.parentElement && el.parentElement.closest(mdSelector);
                    return !parentMd || !root.contains(parentMd);
                }});
            if (mdNodes.length > 0) {{
                return mdNodes
                    .map((n) => __codexChatGptNodeTextExcludingThoughts(n))
                    .filter(Boolean)
                    .join('\n\n')
                    .trim();
            }}
            return __codexChatGptNodeTextExcludingThoughts(root);
        }};
        const __codexChatGptHasContent = (node) => {{
            if (!node) return false;
            if (__codexChatGptExtractCleanText(node).length > 0) return true;
            if (Math.max(String(node.innerText || '').trim().length, String(node.textContent || '').trim().length) > 0) {{
                return true;
            }}
            const cm = node.querySelector('.cm-content');
            return Boolean(cm && String(cm.textContent || '').trim().length > 0);
        }};
        const __codexChatGptAnalyzeAssistantDom = (msgs) => {{
            const nonEmptyMsgs = msgs.filter(__codexChatGptHasContent);
            const turnSet = new Set();
            for (const m of msgs) {{
                turnSet.add(__codexChatGptFindTurnContainer(m));
            }}
            const last = nonEmptyMsgs.length > 0
                ? nonEmptyMsgs[nonEmptyMsgs.length - 1]
                : (msgs.length > 0 ? msgs[msgs.length - 1] : null);
            if (!last) {{
                return {{
                    count: msgs.length,
                    nonEmptyCount: nonEmptyMsgs.length,
                    turnCount: turnSet.size,
                    last: null,
                    turnContainer: document,
                    turnAssistantNodes: [],
                    lastMsgId: '',
                    lastTurnId: '',
                    lastTextSig: '',
                    len: 0
                }};
            }}
            const turnContainer = __codexChatGptFindTurnContainer(last);
            const lastTurnId = turnContainer && typeof turnContainer.getAttribute === 'function'
                ? String(turnContainer.getAttribute('data-testid') || turnContainer.getAttribute('data-turn-id') || '').trim()
                : '';
            const msgHolder = last.closest('[data-message-id]');
            const lastMsgId = String(
                last.getAttribute('data-message-id')
                || (msgHolder && msgHolder.getAttribute('data-message-id'))
                || ''
            ).trim();
            const sameTurnNodes = nonEmptyMsgs.filter((m) => __codexChatGptFindTurnContainer(m) === turnContainer);
            const turnAssistantNodes = sameTurnNodes.length > 0 ? sameTurnNodes : [last];
            const cleanBest = turnAssistantNodes
                .map((n) => __codexChatGptExtractCleanText(n))
                .filter(Boolean)
                .join('\n\n')
                .trim();
            let rawInnerLen = 0;
            let rawTextLen = 0;
            for (const n of turnAssistantNodes) {{
                rawInnerLen += String(n.innerText || '').trim().length;
                rawTextLen += String(n.textContent || '').trim().length;
            }}
            const lastTextSig = cleanBest.length > 0
                ? `${{cleanBest.length}}:${{cleanBest.slice(0, 64)}}:${{cleanBest.slice(-64)}}`
                : '';
            return {{
                count: msgs.length,
                nonEmptyCount: nonEmptyMsgs.length,
                turnCount: turnSet.size,
                last,
                turnContainer,
                turnAssistantNodes,
                lastMsgId,
                lastTurnId,
                lastTextSig,
                len: Math.max(cleanBest.length, rawInnerLen, rawTextLen)
            }};
        }};"#
    )
}

pub fn is_chatgpt_new_assistant_message(
    cur: &ChatGptDomProgress<'_>,
    baseline: &ChatGptDomBaselines,
) -> bool {
    is_new_assistant_response(cur, baseline)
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

async fn attach_chatgpt_files(
    session: &CdpPageSession,
    files: &[InMemoryFile],
    timeout: Duration,
) -> Result<usize, HubError> {
    match attach_in_memory_files(
        session,
        CHATGPT_DOCUMENT_FILE_INPUT,
        files,
        FileAttachMode::DataTransfer,
        timeout,
    )
    .await
    {
        Ok(n) if n > 0 => Ok(n),
        _ => {
            attach_in_memory_files(
                session,
                CHATGPT_ANY_FILE_INPUT,
                files,
                FileAttachMode::DataTransfer,
                timeout,
            )
            .await
        }
    }
}

pub(crate) async fn attach_documents_step(
    ctx: &ChatGptTurnContext<'_>,
    input: &WebTextTurnInput,
    doc_cache_key: Option<&str>,
) -> (String, bool) {
    ctx.notify_phase(TurnExecutionPhase::Submitting);
    let mut prompt_to_send = input.prompt.clone();
    let mut non_image_docs_attached = 0usize;
    let mut attached_long_prompt_file = false;
    if !input.documents.is_empty() {
        let files: Vec<InMemoryFile> = if let Some(cid) = doc_cache_key {
            let mut cache = ctx.adapter.doc_cache.lock().await;
            cache.filter_uncached(cid, &input.documents)
        } else {
            input.documents.iter().map(InMemoryFile::from).collect()
        };
        if !files.is_empty() {
            let attach_res =
                attach_chatgpt_files(ctx.session, &files, Duration::from_secs(10)).await;
            if attach_res.is_err() {
                if let Some(fallback) = input.fallback_prompt_without_documents.clone() {
                    prompt_to_send = fallback;
                }
            } else {
                non_image_docs_attached = count_non_image_documents(&input.documents);
            }
        } else {
            non_image_docs_attached = count_non_image_documents(&input.documents);
        }
    }

    let prompt_chars = prompt_to_send.chars().count();
    if prompt_chars > CHATGPT_LONG_PROMPT_ATTACH_THRESHOLD_CHARS
        && non_image_docs_attached < CHATGPT_MAX_DOCUMENT_ATTACHMENTS
    {
        let pkg = build_long_prompt_attachment(&prompt_to_send);
        let files = [InMemoryFile::from(&pkg.document)];
        match attach_chatgpt_files(ctx.session, &files, Duration::from_secs(10)).await {
            Ok(n) if n > 0 => {
                tokio::time::sleep(Duration::from_millis(400)).await;
                tracing::info!(
                    profile_id = %ctx.surface.profile_id,
                    prompt_chars,
                    attached_files = n,
                    file_name = %pkg.document.name,
                    kind = ?pkg.kind,
                    "Đã đóng gói prompt dài ChatGPT thành tệp đính kèm"
                );
                prompt_to_send = pkg.short_prompt;
                attached_long_prompt_file = true;
            }
            Ok(_) => {
                tracing::warn!(
                    profile_id = %ctx.surface.profile_id,
                    prompt_chars,
                    file_name = %pkg.document.name,
                    "ChatGPT nhận 0 tệp đính kèm prompt dài; tiếp tục thử chèn trực tiếp"
                );
            }
            Err(err) => {
                tracing::warn!(
                    profile_id = %ctx.surface.profile_id,
                    prompt_chars,
                    file_name = %pkg.document.name,
                    error = %err,
                    "Không đính kèm được tệp prompt dài trên ChatGPT; tiếp tục thử chèn trực tiếp"
                );
            }
        }
    }

    (prompt_to_send, attached_long_prompt_file)
}

pub(crate) async fn read_dom_baselines(ctx: &ChatGptTurnContext<'_>) -> ChatGptDomBaselines {
    let role_sel_json = serde_json::to_string(CHATGPT_ASSISTANT_ROLE_MESSAGE)
        .unwrap_or_else(|_| "\"\"".to_string());
    let msg_sel_json =
        serde_json::to_string(CHATGPT_ASSISTANT_MESSAGE).unwrap_or_else(|_| "\"\"".to_string());
    let user_msg_sel_json =
        serde_json::to_string(CHATGPT_USER_MESSAGE).unwrap_or_else(|_| "\"\"".to_string());
    let dom_helpers = js_chatgpt_assistant_dom_helpers(&role_sel_json, &msg_sel_json);
    let js = format!(
        r#"(() => {{
            {dom_helpers}
            const msgs = __codexChatGptAssistantMessages();
            const userCount = document.querySelectorAll({user_msg_sel_json}).length;
            const analyzed = __codexChatGptAnalyzeAssistantDom(msgs);
            return {{
                assistantCount: analyzed.count,
                nonEmptyCount: analyzed.nonEmptyCount,
                turnCount: analyzed.turnCount,
                userCount,
                lastMsgId: analyzed.lastMsgId,
                lastTurnId: analyzed.lastTurnId,
                lastTextSig: analyzed.lastTextSig
            }};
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
    ctx: &ChatGptTurnContext<'_>,
    prompt_to_send: &str,
    baselines: &ChatGptDomBaselines,
    attached_long_prompt_file: bool,
) -> Result<u64, HubError> {
    let driver = HumanInteractionDriver::new(ctx.adapter.config.interaction_profile);
    let prompt_chars = prompt_to_send.chars().count();
    let insert_timeout = if prompt_chars > 12_000 {
        Duration::from_secs(25)
    } else {
        Duration::from_secs(10)
    };
    if let Err(insert_err) = driver
        .insert_text(
            ctx.session,
            CHATGPT_COMPOSER,
            prompt_to_send,
            InsertTextOptions::default(),
            insert_timeout,
        )
        .await
    {
        let should_reactive_attach = !attached_long_prompt_file
            && prompt_chars >= CHATGPT_REACTIVE_ATTACH_MIN_CHARS
            && (matches!(insert_err, HubError::BrowserIdleTimeout { .. })
                || insert_err.to_string().contains("không khớp"));
        if !should_reactive_attach {
            return Err(insert_err);
        }

        let pkg = build_long_prompt_attachment(prompt_to_send);
        tracing::warn!(
            profile_id = %ctx.surface.profile_id,
            prompt_chars,
            file_name = %pkg.document.name,
            kind = ?pkg.kind,
            error = %insert_err,
            "Chèn prompt dài vào composer ChatGPT lỗi/timeout; chuyển sang đính kèm tệp"
        );
        let _ = driver
            .focus_selector(ctx.session, CHATGPT_COMPOSER, Duration::from_secs(5))
            .await;
        let _ = ctx
            .session
            .select_all_and_delete(Duration::from_secs(5))
            .await;
        let files = [InMemoryFile::from(&pkg.document)];
        match attach_chatgpt_files(ctx.session, &files, Duration::from_secs(10)).await {
            Ok(n) if n > 0 => {
                tokio::time::sleep(Duration::from_millis(400)).await;
                driver
                    .insert_text(
                        ctx.session,
                        CHATGPT_COMPOSER,
                        &pkg.short_prompt,
                        InsertTextOptions::default(),
                        Duration::from_secs(10),
                    )
                    .await?;
            }
            _ => {
                return Err(insert_err);
            }
        }
    }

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
    let dom_helpers = js_chatgpt_assistant_dom_helpers(&role_sel_json, &msg_sel_json);
    let poll_config = {
        let mut cfg = DomPollConfig::new(
            "ChatGPT",
            ctx.surface.profile_id.clone(),
            ctx.turn_start,
            Duration::from_millis(ctx.adapter.config.hard_timeout_ms),
            Duration::from_millis(ctx.adapter.config.idle_timeout_ms),
        );
        cfg.stale_generating_with_copy_timeout = Some(Duration::from_secs(6));
        cfg
    };
    let raw_html = poll_dom_response(ctx.session, poll_config, |hints| {
        let dom_helpers = dom_helpers.as_str();
        let user_sel_json = user_sel_json.as_str();
        let stop_sel_json = stop_sel_json.as_str();
        let send_sel_json = send_sel_json.as_str();
        let copy_sel_json = copy_sel_json.as_str();
        let err_sel_json = err_sel_json.as_str();
        async move {
            let should_scroll =
                hints.last_len == 0 || hints.last_was_generating || hints.last_len_changed;
            let poll_js = format!(
                r#"(() => {{
                {dom_helpers}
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
                const analyzed = __codexChatGptAnalyzeAssistantDom(msgs);
                if (!analyzed.last) {{
                    return {{
                        count: analyzed.count,
                        nonEmptyCount: analyzed.nonEmptyCount,
                        turnCount: analyzed.turnCount,
                        userCount,
                        lastMsgId: '',
                        lastTurnId: '',
                        lastTextSig: '',
                        stopVisible,
                        sendVisibleEnabled,
                        lastTurnHasCopyAction: false,
                        html: '',
                        len: 0,
                        errText
                    }};
                }}
                const last = analyzed.last;
                const turnContainer = analyzed.turnContainer;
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
                const extractCodeTextWithNewlines = (codeEl) => {{
                    const codeClone = codeEl.cloneNode(true);
                    Array.from(codeClone.querySelectorAll('br')).forEach((br) => br.replaceWith(document.createTextNode('\n')));
                    return String(codeClone.textContent || '');
                }};
                const serializeHtmlPreservingCodeBlocks = (root) => {{
                    const clone = root.cloneNode(true);
                    Array.from(clone.querySelectorAll('.cm-content')).forEach((cm) => {{
                        const lines = Array.from(cm.querySelectorAll('.cm-line')).map((l) => l.textContent || '');
                        const codeText = lines.length ? lines.join('\n') : extractCodeTextWithNewlines(cm);
                        const pre = document.createElement('pre');
                        const code = document.createElement('code');
                        code.className = 'language-markdown';
                        code.textContent = codeText;
                        pre.appendChild(code);
                        const host = cm.closest('pre') || cm.closest('.cm-editor') || cm;
                        host.replaceWith(pre);
                    }});
                    const codeCandidates = Array.from(clone.querySelectorAll('pre code, .contain-inline-size code, code[class*="language-"], code[class*="whitespace-pre"]'));
                    for (const codeEl of codeCandidates) {{
                        if (!codeEl.isConnected) continue;
                        const parent = codeEl.parentElement;
                        if (parent && parent.tagName === 'PRE' && parent.children.length === 1 && !(parent.textContent && parent.textContent.trim() !== (codeEl.textContent || '').trim())) {{
                            continue;
                        }}
                        const codeText = extractCodeTextWithNewlines(codeEl);
                        const cls = String(codeEl.className || '');
                        const langMatch = cls.match(/language-([a-z0-9_+-]+)/i);
                        const lang = langMatch
                            ? langMatch[1].toLowerCase()
                            : (codeText.includes('[[RESP]]') || codeText.includes('[[/RESP]]') ? 'markdown' : '');
                        const inWrappedBlock = Boolean(codeEl.closest('pre, .contain-inline-size'));
                        if (!codeText.includes('\n') && !codeText.includes('[[RESP]]') && !inWrappedBlock) {{
                            continue;
                        }}
                        const pre = document.createElement('pre');
                        const nextCode = document.createElement('code');
                        if (lang) nextCode.className = `language-${{lang}}`;
                        nextCode.textContent = codeText;
                        pre.appendChild(nextCode);
                        const host = codeEl.closest('pre') || codeEl.closest('.contain-inline-size') || codeEl;
                        host.replaceWith(pre);
                    }}
                    return clone.innerHTML || '';
                }};
                const mdSelector = '[data-markdown-text-style="assistant-message"], .markdown';
                const htmlParts = [];
                for (const node of analyzed.turnAssistantNodes) {{
                    const mdNodes = Array.from(node.querySelectorAll(mdSelector))
                        .filter((el) => {{
                            if (el.closest('[data-testid*="thought" i], [data-testid*="reasoning" i]')) return false;
                            const parentMd = el.parentElement && el.parentElement.closest(mdSelector);
                            return !parentMd || !node.contains(parentMd);
                        }});
                    if (mdNodes.length > 0) {{
                        for (const n of mdNodes) htmlParts.push(serializeHtmlPreservingCodeBlocks(n));
                    }} else {{
                        htmlParts.push(serializeHtmlPreservingCodeBlocks(node));
                    }}
                }}
                return {{
                    count: analyzed.count,
                    nonEmptyCount: analyzed.nonEmptyCount,
                    turnCount: analyzed.turnCount,
                    userCount,
                    lastMsgId: analyzed.lastMsgId,
                    lastTurnId: analyzed.lastTurnId,
                    lastTextSig: analyzed.lastTextSig,
                    stopVisible,
                    sendVisibleEnabled,
                    lastTurnHasCopyAction,
                    html: htmlParts.join('\n\n'),
                    len: analyzed.len,
                    errText
                }};
            }})()"#
            );
            let val = match eval_poll_json_object(
                ctx.session,
                &poll_js,
                Duration::from_secs(5),
                "ChatGPT",
            )
            .await
            {
                Ok(v) => v,
                Err(EvalPollError::Closed(err)) => return DomPollProbeOutcome::FatalError(err),
                Err(EvalPollError::Transient(err)) => {
                    return DomPollProbeOutcome::TransientError(err);
                }
            };
            let err_text = val.get("errText").and_then(|v| v.as_str()).unwrap_or("");
            if let Some(limit_msg) = detect_chatgpt_limit_message(err_text) {
                return DomPollProbeOutcome::FatalError(HubError::QuotaExhausted {
                    provider: ProviderId::ChatGpt,
                    profile_id: ctx.surface.profile_id.clone(),
                    reset_at: None,
                    message: limit_msg,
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
            let progress = ChatGptDomProgress {
                count,
                non_empty_count,
                turn_count,
                user_count,
                last_msg_id,
                last_turn_id,
                last_text_sig,
            };
            let is_new = is_chatgpt_new_assistant_message(&progress, baselines);
            let msg_id_chg =
                !last_msg_id.is_empty() && last_msg_id != baselines.last_assistant_message_id;
            let turn_id_chg = !last_turn_id.is_empty() && last_turn_id != baselines.last_turn_id;
            let sig_chg =
                !last_text_sig.is_empty() && last_text_sig != baselines.last_assistant_text_sig;
            let len = val.get("len").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let html = val
                .get("html")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let diag = format!(
                "count={count}/{}, nonEmpty={non_empty_count}/{}, turns={turn_count}/{}, user={user_count}/{}, msgIdChg={msg_id_chg}, turnIdChg={turn_id_chg}, sigChg={sig_chg}, isNew={is_new}, len={len}, lastLen={}, stopVis={stop_visible}, sendEn={send_visible_enabled}, hasCopy={last_turn_has_copy_action}, gen={generating}",
                baselines.assistant_count,
                baselines.non_empty_assistant_count,
                baselines.assistant_turn_count,
                baselines.user_count,
                hints.last_len,
            );
            DomPollProbeOutcome::Sample(DomPollStep {
                is_new,
                generating,
                text_len: len,
                extra_activity_metric: 0,
                has_copy_action: last_turn_has_copy_action,
                can_finalize: true,
                required_stable_cycles: if last_turn_has_copy_action { 2 } else { 3 },
                payload: html,
                diag,
            })
        }
    })
    .await?;

    ctx.notify_phase(TurnExecutionPhase::Extracting);
    install_salvage_step(ctx).await;
    let _ = clear_salvaged_clipboard(ctx.session, Duration::from_millis(500)).await;
    let copy_click_js = format!(
        r#"(() => {{
            {dom_helpers}
            const isVis = (el) => {{
                if (!el || !el.isConnected) return false;
                const r = el.getBoundingClientRect();
                return r.width > 0 && r.height > 0;
            }};
            const msgs = __codexChatGptAssistantMessages();
            const analyzed = __codexChatGptAnalyzeAssistantDom(msgs);
            const turnContainer = analyzed.turnContainer || document;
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
    );
    let dom_markdown = html_to_clean_markdown(&raw_html);
    let clicked_copy: bool = ctx
        .session
        .eval_json(&copy_click_js, Duration::from_secs(2))
        .await
        .unwrap_or(false);
    let mut copied = if clicked_copy {
        poll_salvaged_clipboard(ctx.session, Duration::from_millis(1_200)).await
    } else {
        None
    };
    if copied.is_none() {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let retry_clicked: bool = ctx
            .session
            .eval_json(&copy_click_js, Duration::from_secs(2))
            .await
            .unwrap_or(false);
        if retry_clicked {
            copied = poll_salvaged_clipboard(ctx.session, Duration::from_millis(800)).await;
        }
    }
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
    fn detects_new_chatgpt_assistant_message_via_multi_signals() {
        let base = ChatGptDomBaselines {
            assistant_count: 1,
            non_empty_assistant_count: 1,
            assistant_turn_count: 1,
            user_count: 1,
            last_assistant_message_id: "id-1".to_string(),
            last_turn_id: "conversation-turn-1".to_string(),
            last_assistant_text_sig: "10:old:text".to_string(),
        };

        // Tăng số lượng assistant message
        assert!(is_chatgpt_new_assistant_message(
            &ChatGptDomProgress {
                count: 2,
                non_empty_count: 1,
                turn_count: 1,
                user_count: 1,
                last_msg_id: "id-1",
                last_turn_id: "conversation-turn-1",
                last_text_sig: "10:old:text",
            },
            &base
        ));
        // Node rỗng cũ được thay/bổ sung node có chữ (count bằng base nhưng non_empty tăng)
        assert!(is_chatgpt_new_assistant_message(
            &ChatGptDomProgress {
                count: 1,
                non_empty_count: 1,
                turn_count: 1,
                user_count: 1,
                last_msg_id: "",
                last_turn_id: "",
                last_text_sig: "12:new:reply",
            },
            &ChatGptDomBaselines {
                assistant_count: 1,
                non_empty_assistant_count: 0,
                assistant_turn_count: 1,
                user_count: 1,
                last_assistant_message_id: String::new(),
                last_turn_id: String::new(),
                last_assistant_text_sig: String::new(),
            }
        ));
        // Tăng turn_count
        assert!(is_chatgpt_new_assistant_message(
            &ChatGptDomProgress {
                count: 1,
                non_empty_count: 1,
                turn_count: 2,
                user_count: 1,
                last_msg_id: "id-1",
                last_turn_id: "conversation-turn-1",
                last_text_sig: "10:old:text",
            },
            &base
        ));
        // Đổi data-message-id
        assert!(is_chatgpt_new_assistant_message(
            &ChatGptDomProgress {
                count: 1,
                non_empty_count: 1,
                turn_count: 1,
                user_count: 1,
                last_msg_id: "id-2",
                last_turn_id: "conversation-turn-1",
                last_text_sig: "10:old:text",
            },
            &base
        ));
        // Đổi data-testid / data-turn-id của turn container
        assert!(is_chatgpt_new_assistant_message(
            &ChatGptDomProgress {
                count: 1,
                non_empty_count: 1,
                turn_count: 1,
                user_count: 1,
                last_msg_id: "id-1",
                last_turn_id: "conversation-turn-2",
                last_text_sig: "10:old:text",
            },
            &base
        ));
        // DOM ảo hóa / gộp node: count == base, user_count == base, id/turn_id trống,
        // nhưng chữ ký sạch đổi rõ rệt so với baseline không rỗng
        assert!(is_chatgpt_new_assistant_message(
            &ChatGptDomProgress {
                count: 1,
                non_empty_count: 1,
                turn_count: 1,
                user_count: 1,
                last_msg_id: "",
                last_turn_id: "",
                last_text_sig: "20:hello:world",
            },
            &ChatGptDomBaselines {
                assistant_count: 1,
                non_empty_assistant_count: 1,
                assistant_turn_count: 1,
                user_count: 1,
                last_assistant_message_id: String::new(),
                last_turn_id: String::new(),
                last_assistant_text_sig: "10:old:text".to_string(),
            }
        ));
        // Tin nhắn cũ không đổi (chống đọc lặp lượt trước)
        assert!(!is_chatgpt_new_assistant_message(
            &ChatGptDomProgress {
                count: 1,
                non_empty_count: 1,
                turn_count: 1,
                user_count: 1,
                last_msg_id: "id-1",
                last_turn_id: "conversation-turn-1",
                last_text_sig: "10:old:text",
            },
            &base
        ));
        assert!(!is_chatgpt_new_assistant_message(
            &ChatGptDomProgress {
                count: 0,
                non_empty_count: 0,
                turn_count: 0,
                user_count: 1,
                last_msg_id: "",
                last_turn_id: "",
                last_text_sig: "",
            },
            &ChatGptDomBaselines::default()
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
