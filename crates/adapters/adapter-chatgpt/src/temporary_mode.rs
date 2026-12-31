//! Điều phối lượt chạy chế độ Cuộc trò chuyện tạm thời (`/?temporary-chat=true`) của ChatGPT Web.
//! Tách biệt hoàn toàn khỏi `saved_mode.rs`: dùng `window.__codexHubEphemeralNonce` và tiền tố
//! `ephemeral:chatgpt:<surface_id>:<nonce>` để giữ mạch multi-turn & vòng lặp Tool trên cùng tab.

use crate::selectors::{
    CHATGPT_ASSISTANT_MESSAGE, CHATGPT_ASSISTANT_ROLE_MESSAGE, CHATGPT_USER_MESSAGE,
};
use crate::turn_steps::{
    attach_documents_step, build_turn_output, compose_and_submit_step, install_salvage_step,
    js_query_chatgpt_assistant_messages, poll_and_extract_step,
    read_current_url_and_verify_not_auth, read_dom_baselines, select_capability_step,
    verify_cloudflare_and_wait_composer, ChatGptTurnContext,
};
use crate::{parse_chatgpt_conversation_id, ChatGptAdapter};
use hub_core::{
    format_ephemeral_conversation_id, generate_ephemeral_dom_nonce,
    parse_ephemeral_conversation_id, AcquiredSurfaceDescriptor, HubError, ProviderId,
    TurnExecutionPhase, TurnPhaseSink, WebTextTurnInput, WebTextTurnOutput,
};
use serde::Deserialize;
use std::time::{Duration, Instant};

const EPHEMERAL_NONCE_JS_VAR: &str = "window.__codexHubEphemeralNonce";

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChatGptTempDomProbe {
    #[serde(default)]
    pub(crate) nonce: String,
    #[serde(default)]
    pub(crate) assistant_count: usize,
    #[serde(default)]
    pub(crate) user_count: usize,
    #[serde(default)]
    pub(crate) temporary_active: bool,
}

impl ChatGptTempDomProbe {
    pub(crate) fn has_messages(&self) -> bool {
        self.assistant_count > 0 || self.user_count > 0
    }

    pub(crate) fn is_dirty(&self) -> bool {
        self.has_messages() || !self.nonce.is_empty()
    }
}

pub fn build_chatgpt_temporary_url(base_url: &str) -> String {
    format!("{}/?temporary-chat=true", base_url.trim_end_matches('/'))
}

pub(crate) fn can_reuse_chatgpt_ephemeral_dom(
    expected_cid: &str,
    current_surface_id: &str,
    dom_nonce: &str,
    assistant_count: usize,
    user_count: usize,
    force_reload: bool,
) -> bool {
    if force_reload {
        return false;
    }
    let Some((sid, expected_nonce)) =
        parse_ephemeral_conversation_id(expected_cid, ProviderId::ChatGpt)
    else {
        return false;
    };
    sid == current_surface_id
        && expected_nonce == dom_nonce
        && (assistant_count > 0 || user_count > 0)
}

async fn ensure_chatgpt_temporary_active(ctx: &ChatGptTurnContext<'_>) {
    let js = r#"(() => {
        if (location.href.includes('temporary-chat=true')) return 'already-url';
        const isVis = (el) => {
            if (!el || !el.isConnected) return false;
            const r = el.getBoundingClientRect();
            return r.width > 0 && r.height > 0;
        };
        const btns = Array.from(document.querySelectorAll('button[aria-label*="Temporary chat" i], button[aria-label*="trò chuyện tạm thời" i]')).filter(isVis);
        const alreadyActiveBtn = btns.find((el) => {
            const label = (el.getAttribute('aria-label') || '').toLowerCase();
            return el.getAttribute('aria-pressed') === 'true'
                || label.includes('turn off')
                || label.includes('exit')
                || label.includes('tắt');
        });
        if (alreadyActiveBtn) return 'already-active';
        const bodyText = ((document.body && document.body.innerText) || '').toLowerCase();
        if (bodyText.includes("won't appear in your history")
            || bodyText.includes('không xuất hiện trong lịch sử')
            || bodyText.includes('for safety, we may keep a copy of this chat')) {
            return 'already-banner';
        }
        const btn = btns.find((el) => {
            const label = (el.getAttribute('aria-label') || '').toLowerCase();
            return el.getAttribute('aria-pressed') !== 'true'
                && !label.includes('turn off')
                && !label.includes('exit')
                && !label.includes('tắt');
        });
        if (btn) {
            btn.click();
            return 'clicked';
        }
        return 'not-found';
    })()"#;
    let action: String = ctx
        .session
        .eval_json(js, Duration::from_secs(2))
        .await
        .unwrap_or_default();
    if action == "clicked" {
        tokio::time::sleep(Duration::from_millis(400)).await;
        let _ =
            crate::wait_for_composer(ctx.session, &ctx.surface.profile_id, Duration::from_secs(5))
                .await;
    }
}

pub(crate) async fn probe_temp_dom(ctx: &ChatGptTurnContext<'_>) -> ChatGptTempDomProbe {
    let role_sel_json = serde_json::to_string(CHATGPT_ASSISTANT_ROLE_MESSAGE)
        .unwrap_or_else(|_| "\"\"".to_string());
    let msg_sel_json =
        serde_json::to_string(CHATGPT_ASSISTANT_MESSAGE).unwrap_or_else(|_| "\"\"".to_string());
    let user_sel_json =
        serde_json::to_string(CHATGPT_USER_MESSAGE).unwrap_or_else(|_| "\"\"".to_string());
    let query_assistant = js_query_chatgpt_assistant_messages(&role_sel_json, &msg_sel_json);
    let js = format!(
        r#"(() => {{
            {query_assistant}
            const isVis = (el) => {{
                if (!el || !el.isConnected) return false;
                const r = el.getBoundingClientRect();
                return r.width > 0 && r.height > 0;
            }};
            const hrefLower = (location.href || '').toLowerCase();
            const btns = Array.from(document.querySelectorAll('button[aria-label*="Temporary chat" i], button[aria-label*="trò chuyện tạm thời" i]')).filter(isVis);
            const hasActiveBtn = btns.some((el) => {{
                const label = (el.getAttribute('aria-label') || '').toLowerCase();
                return el.getAttribute('aria-pressed') === 'true'
                    || label.includes('turn off')
                    || label.includes('exit')
                    || label.includes('tắt');
            }});
            const bodyText = ((document.body && document.body.innerText) || '').toLowerCase();
            const hasBanner = bodyText.includes("won't appear in your history")
                || bodyText.includes('không xuất hiện trong lịch sử')
                || bodyText.includes('for safety, we may keep a copy of this chat');
            return {{
                nonce: typeof {EPHEMERAL_NONCE_JS_VAR} === 'string' ? {EPHEMERAL_NONCE_JS_VAR} : '',
                assistantCount: __codexChatGptAssistantMessages().length,
                userCount: document.querySelectorAll({user_sel_json}).length,
                temporaryActive: hrefLower.includes('temporary-chat=true') || hasActiveBtn || hasBanner
            }};
        }})()"#
    );
    ctx.session
        .eval_json(&js, Duration::from_secs(3))
        .await
        .unwrap_or_default()
}

pub(crate) async fn prepare_temporary_navigation(
    ctx: &ChatGptTurnContext<'_>,
    input: &WebTextTurnInput,
) -> Result<String, HubError> {
    ctx.notify_phase(TurnExecutionPhase::Navigating);
    let cur_url = read_current_url_and_verify_not_auth(ctx).await?;
    let probe = probe_temp_dom(ctx).await;

    if let Some(expected_cid) = input
        .existing_conversation_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let parsed = parse_ephemeral_conversation_id(expected_cid, ProviderId::ChatGpt);
        let sid_match = parsed.is_some_and(|(sid, _)| sid == ctx.surface.surface_id);
        let nonce_present = !probe.nonce.is_empty();
        let nonce_match = parsed.is_some_and(|(_, expected_nonce)| expected_nonce == probe.nonce);
        if !can_reuse_chatgpt_ephemeral_dom(
            expected_cid,
            &ctx.surface.surface_id,
            &probe.nonce,
            probe.assistant_count,
            probe.user_count,
            input.force_reload_conversation,
        ) {
            let diag = format!(
                "url={cur_url}, sid_match={sid_match}, nonce_present={nonce_present}, nonce_match={nonce_match}, assistant_count={}, user_count={}, force_reload={}",
                probe.assistant_count, probe.user_count, input.force_reload_conversation
            );
            tracing::info!(
                profile_id = %ctx.surface.profile_id,
                expected_cid,
                %diag,
                "ChatGPT ephemeral DOM không tái sử dụng được; trả ConversationNotFound"
            );
            return Err(HubError::ConversationNotFound {
                provider: ProviderId::ChatGpt,
                conversation_id: expected_cid.to_string(),
                message: format!(
                    "Phiên Temporary Chat trên ChatGPT không còn trên tab hiện tại ({diag}); tự mở phiên tạm mới kèm ngữ cảnh."
                ),
            });
        }
        verify_cloudflare_and_wait_composer(ctx).await?;
        return Ok(expected_cid.to_string());
    }

    let base_url = ctx.adapter.base_url().trim_end_matches('/');
    let target_url = build_chatgpt_temporary_url(base_url);
    let is_clean_fresh_temp = !input.force_reload_conversation
        && cur_url.starts_with(base_url)
        && cur_url.contains("temporary-chat=true")
        && parse_chatgpt_conversation_id(&cur_url).is_none()
        && !probe.is_dirty();
    if !is_clean_fresh_temp {
        ctx.session
            .navigate(&target_url, Duration::from_secs(25))
            .await?;
    }

    verify_cloudflare_and_wait_composer(ctx).await?;
    ensure_chatgpt_temporary_active(ctx).await;

    let post_probe = probe_temp_dom(ctx).await;
    if post_probe.is_dirty() {
        tracing::warn!(
            profile_id = %ctx.surface.profile_id,
            assistant_count = post_probe.assistant_count,
            user_count = post_probe.user_count,
            nonce_present = !post_probe.nonce.is_empty(),
            "Phát hiện DOM ChatGPT Temporary Chat cũ còn sót sau navigate; thực hiện hard clean reset"
        );
        ctx.session
            .navigate(base_url, Duration::from_secs(20))
            .await?;
        ctx.session
            .navigate(&target_url, Duration::from_secs(25))
            .await?;
        verify_cloudflare_and_wait_composer(ctx).await?;
        ensure_chatgpt_temporary_active(ctx).await;
        let final_probe = probe_temp_dom(ctx).await;
        if final_probe.has_messages() {
            return Err(HubError::Upstream(
                "Không thể xóa sạch phiên ChatGPT Temporary Chat cũ để mở cuộc trò chuyện mới."
                    .to_string(),
            ));
        }
    }
    let _ = read_current_url_and_verify_not_auth(ctx).await?;

    let new_nonce = generate_ephemeral_dom_nonce();
    let nonce_json = serde_json::to_string(&new_nonce).unwrap_or_else(|_| "\"\"".to_string());
    if let Err(err) = ctx
        .session
        .eval_value(
            &format!("(() => {{ {EPHEMERAL_NONCE_JS_VAR} = {nonce_json}; return true; }})()"),
            Duration::from_secs(2),
        )
        .await
    {
        tracing::warn!(
            error = %err,
            profile_id = %ctx.surface.profile_id,
            "Không gắn được __codexHubEphemeralNonce trên ChatGPT Temporary Chat"
        );
    }

    Ok(format_ephemeral_conversation_id(
        ProviderId::ChatGpt,
        &ctx.surface.surface_id,
        &new_nonce,
    ))
}

pub(crate) async fn run_temporary_turn(
    adapter: &ChatGptAdapter,
    surface: &AcquiredSurfaceDescriptor,
    input: WebTextTurnInput,
    phase_sink: Option<&dyn TurnPhaseSink>,
) -> Result<WebTextTurnOutput, HubError> {
    let turn_start = Instant::now();
    let (session, cdp_connect_ms) = adapter.get_or_connect_session(surface).await?;
    let ctx = ChatGptTurnContext {
        adapter,
        surface,
        session: &session,
        phase_sink,
        turn_start,
        cdp_connect_ms,
    };

    let ephemeral_cid = prepare_temporary_navigation(&ctx, &input).await?;
    install_salvage_step(&ctx).await;
    let model_select_ms = select_capability_step(&ctx, &input).await;
    let (prompt_to_send, attached_long_prompt_file) =
        attach_documents_step(&ctx, &input, Some(&ephemeral_cid)).await;
    let baselines = read_dom_baselines(&ctx).await;
    let time_to_submit_ms =
        compose_and_submit_step(&ctx, &prompt_to_send, &baselines, attached_long_prompt_file)
            .await?;
    let extracted = poll_and_extract_step(&ctx, &baselines).await?;

    if let Some((_, nonce)) = parse_ephemeral_conversation_id(&ephemeral_cid, ProviderId::ChatGpt) {
        let nonce_json = serde_json::to_string(nonce).unwrap_or_else(|_| "\"\"".to_string());
        let post_url: String = ctx
            .session
            .eval_json(
                &format!(
                    "(() => {{ if (!{EPHEMERAL_NONCE_JS_VAR}) {EPHEMERAL_NONCE_JS_VAR} = {nonce_json}; return location.href; }})()"
                ),
                Duration::from_secs(2),
            )
            .await
            .unwrap_or_default();
        tracing::info!(
            profile_id = %ctx.surface.profile_id,
            ephemeral_cid = %ephemeral_cid,
            post_url = %post_url,
            "Hoàn tất lượt ChatGPT Temporary Chat"
        );
    }

    Ok(build_turn_output(
        &ctx,
        extracted,
        Some(ephemeral_cid),
        model_select_ms,
        time_to_submit_ms,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_chatgpt_temporary_url_cleanly() {
        assert_eq!(
            build_chatgpt_temporary_url("https://chatgpt.com/"),
            "https://chatgpt.com/?temporary-chat=true"
        );
        assert_eq!(
            build_chatgpt_temporary_url("https://chatgpt.com"),
            "https://chatgpt.com/?temporary-chat=true"
        );
    }

    #[test]
    fn validates_chatgpt_ephemeral_dom_reuse_strictly() {
        let cid = format_ephemeral_conversation_id(ProviderId::ChatGpt, "tab-1", "nonce-abc");
        assert!(can_reuse_chatgpt_ephemeral_dom(
            &cid,
            "tab-1",
            "nonce-abc",
            1,
            1,
            false
        ));
        assert!(!can_reuse_chatgpt_ephemeral_dom(
            &cid,
            "tab-1",
            "nonce-abc",
            1,
            1,
            true
        ));
        assert!(!can_reuse_chatgpt_ephemeral_dom(
            &cid,
            "tab-2",
            "nonce-abc",
            1,
            1,
            false
        ));
        assert!(!can_reuse_chatgpt_ephemeral_dom(
            &cid,
            "tab-1",
            "other-nonce",
            1,
            1,
            false
        ));
        assert!(!can_reuse_chatgpt_ephemeral_dom(
            &cid,
            "tab-1",
            "nonce-abc",
            0,
            0,
            false
        ));
    }
}
