//! Client gọi Telegram Bot API bất đồng bộ kèm fallback tự động khi lỗi parse entities.

use reqwest::multipart::{Form, Part};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TelegramParseMode {
    Html,
    MarkdownV2,
}

impl TelegramParseMode {
    pub fn as_api_str(self) -> &'static str {
        match self {
            Self::Html => "HTML",
            Self::MarkdownV2 => "MarkdownV2",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelegramBotCommand {
    pub command: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InlineButton {
    pub text: String,
    pub callback_data: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InlineKeyboardMarkup {
    pub inline_keyboard: Vec<Vec<InlineButton>>,
}

impl InlineKeyboardMarkup {
    pub fn empty() -> Self {
        Self {
            inline_keyboard: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct TelegramApiResult<T> {
    pub ok: bool,
    pub status_code: Option<u16>,
    pub error_code: Option<i64>,
    pub error: Option<String>,
    pub result: Option<T>,
}

impl<T> TelegramApiResult<T> {
    fn err(msg: impl Into<String>) -> Self {
        Self {
            ok: false,
            status_code: None,
            error_code: None,
            error: Some(msg.into()),
            result: None,
        }
    }
}

pub fn escape_telegram_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

pub fn sanitize_token(msg: &str, token: &str) -> String {
    let clean = token.trim();
    if clean.is_empty() {
        msg.to_string()
    } else {
        msg.replace(clean, "[REDACTED]")
    }
}

pub fn is_retryable_setup_error<T>(res: &TelegramApiResult<T>) -> bool {
    let code = res.error_code.or_else(|| res.status_code.map(i64::from));
    match code {
        None => true,
        Some(429) => true,
        Some(c) => c >= 500,
    }
}

fn validate_bot_token(token: &str) -> Result<String, String> {
    let clean = token.trim();
    if clean.is_empty() {
        return Err("Thiếu Telegram Bot Token.".to_string());
    }
    if clean
        .chars()
        .any(|c| c.is_whitespace() || c == '/' || c == '?' || c == '#')
    {
        return Err("Telegram Bot Token chứa ký tự không hợp lệ.".to_string());
    }
    Ok(clean.to_string())
}

fn slice_utf8_chars(text: &str, max_chars: usize) -> &str {
    match text.char_indices().nth(max_chars) {
        Some((idx, _)) => &text[..idx],
        None => text,
    }
}

#[derive(Debug, Clone)]
pub struct TelegramApiClient {
    api_base_url: String,
    http: reqwest::Client,
}

impl TelegramApiClient {
    pub fn new(api_base_url: impl Into<String>, request_timeout_secs: u64) -> Self {
        let base = api_base_url.into().trim_end_matches('/').to_string();
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(request_timeout_secs.max(10)))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            api_base_url: base,
            http,
        }
    }

    pub fn api_base_url(&self) -> &str {
        &self.api_base_url
    }

    pub async fn call_json<T: for<'de> Deserialize<'de>>(
        &self,
        bot_token: &str,
        method: &str,
        payload: Value,
        timeout_override: Option<Duration>,
    ) -> TelegramApiResult<T> {
        let clean = match validate_bot_token(bot_token) {
            Ok(t) => t,
            Err(e) => return TelegramApiResult::err(e),
        };
        let url = format!("{}/bot{}/{}", self.api_base_url, clean, method);
        let mut req = self.http.post(&url).json(&payload);
        if let Some(d) = timeout_override {
            req = req.timeout(d);
        }
        let resp = match req.send().await {
            Ok(r) => r,
            Err(e) => {
                return TelegramApiResult::err(sanitize_token(
                    &format!("Không thể gọi Telegram API ({method}): {e}"),
                    &clean,
                ));
            }
        };
        let status_code = resp.status().as_u16();
        let raw_text = match resp.text().await {
            Ok(t) => t,
            Err(e) => {
                return TelegramApiResult {
                    ok: false,
                    status_code: Some(status_code),
                    error_code: Some(i64::from(status_code)),
                    error: Some(sanitize_token(
                        &format!("Không đọc được phản hồi Telegram ({method}): {e}"),
                        &clean,
                    )),
                    result: None,
                };
            }
        };
        let parsed: Option<Value> = serde_json::from_str(&raw_text).ok();
        let Some(obj) = parsed else {
            return TelegramApiResult {
                ok: false,
                status_code: Some(status_code),
                error_code: Some(i64::from(status_code)),
                error: Some(sanitize_token(
                    &format!("Phản hồi Telegram API không hợp lệ (HTTP {status_code})"),
                    &clean,
                )),
                result: None,
            };
        };

        let is_ok = (200..300).contains(&status_code)
            && obj.get("ok").and_then(Value::as_bool) == Some(true);
        if !is_ok {
            let err_code = obj
                .get("error_code")
                .and_then(Value::as_i64)
                .unwrap_or_else(|| i64::from(status_code));
            let desc = obj
                .get("description")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| format!("HTTP {status_code}"));
            return TelegramApiResult {
                ok: false,
                status_code: Some(status_code),
                error_code: Some(err_code),
                error: Some(sanitize_token(&format!("Telegram API lỗi: {desc}"), &clean)),
                result: None,
            };
        }

        let result_val = obj.get("result").cloned();
        let typed = result_val.and_then(|v| serde_json::from_value::<T>(v).ok());
        TelegramApiResult {
            ok: true,
            status_code: Some(status_code),
            error_code: None,
            error: None,
            result: typed,
        }
    }

    pub async fn get_me(&self, bot_token: &str) -> TelegramApiResult<Value> {
        self.call_json(bot_token, "getMe", json!({}), Some(Duration::from_secs(10)))
            .await
    }

    pub async fn set_my_commands(
        &self,
        bot_token: &str,
        commands: &[TelegramBotCommand],
        scope: Option<Value>,
    ) -> TelegramApiResult<bool> {
        let mut body = json!({ "commands": commands });
        if let Some(s) = scope {
            if let Some(obj) = body.as_object_mut() {
                obj.insert("scope".to_string(), s);
            }
        }
        self.call_json(
            bot_token,
            "setMyCommands",
            body,
            Some(Duration::from_secs(12)),
        )
        .await
    }

    pub async fn set_chat_menu_button(
        &self,
        bot_token: &str,
        chat_id: Option<i64>,
    ) -> TelegramApiResult<bool> {
        let mut body = json!({ "menu_button": { "type": "commands" } });
        if let Some(cid) = chat_id {
            if let Some(obj) = body.as_object_mut() {
                obj.insert("chat_id".to_string(), json!(cid));
            }
        }
        self.call_json(
            bot_token,
            "setChatMenuButton",
            body,
            Some(Duration::from_secs(12)),
        )
        .await
    }

    pub async fn pin_chat_message(
        &self,
        bot_token: &str,
        chat_id: i64,
        message_id: i64,
        disable_notification: bool,
    ) -> TelegramApiResult<bool> {
        self.call_json(
            bot_token,
            "pinChatMessage",
            json!({
                "chat_id": chat_id,
                "message_id": message_id,
                "disable_notification": disable_notification,
            }),
            Some(Duration::from_secs(10)),
        )
        .await
    }

    pub async fn get_updates(
        &self,
        bot_token: &str,
        offset: i64,
        timeout_secs: u64,
        allowed_updates: &[&str],
    ) -> TelegramApiResult<Vec<Value>> {
        let safe_timeout = timeout_secs.min(50);
        let mut body = json!({
            "timeout": safe_timeout,
            "allowed_updates": allowed_updates,
        });
        if offset > 0 {
            if let Some(obj) = body.as_object_mut() {
                obj.insert("offset".to_string(), json!(offset));
            }
        }
        self.call_json(
            bot_token,
            "getUpdates",
            body,
            Some(Duration::from_secs(safe_timeout.saturating_add(10))),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn send_message(
        &self,
        bot_token: &str,
        chat_id: i64,
        topic_id: Option<i64>,
        text: &str,
        parse_mode: Option<TelegramParseMode>,
        fallback_plain: Option<&str>,
        reply_markup: Option<&InlineKeyboardMarkup>,
        reply_to_message_id: Option<i64>,
    ) -> TelegramApiResult<Value> {
        let mut body = json!({
            "chat_id": chat_id,
            "text": slice_utf8_chars(text, 4_096),
            "disable_web_page_preview": true,
        });
        if let Some(obj) = body.as_object_mut() {
            if let Some(pm) = parse_mode {
                obj.insert("parse_mode".to_string(), json!(pm.as_api_str()));
            }
            if let Some(tid) = topic_id {
                obj.insert("message_thread_id".to_string(), json!(tid));
            }
            if let Some(rm) = reply_markup {
                obj.insert("reply_markup".to_string(), json!(rm));
            }
            if let Some(rid) = reply_to_message_id {
                obj.insert("reply_to_message_id".to_string(), json!(rid));
                obj.insert("allow_sending_without_reply".to_string(), json!(true));
            }
        }

        let res: TelegramApiResult<Value> = self
            .call_json(
                bot_token,
                "sendMessage",
                body.clone(),
                Some(Duration::from_secs(20)),
            )
            .await;
        if !res.ok
            && parse_mode.is_some()
            && res
                .error
                .as_deref()
                .is_some_and(|e| e.to_ascii_lowercase().contains("can't parse entities"))
        {
            if let Some(obj) = body.as_object_mut() {
                obj.remove("parse_mode");
                if let Some(plain) = fallback_plain {
                    obj.insert("text".to_string(), json!(slice_utf8_chars(plain, 4_096)));
                }
            }
            return self
                .call_json(
                    bot_token,
                    "sendMessage",
                    body,
                    Some(Duration::from_secs(20)),
                )
                .await;
        }
        res
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn edit_message_text(
        &self,
        bot_token: &str,
        chat_id: i64,
        message_id: i64,
        text: &str,
        parse_mode: Option<TelegramParseMode>,
        fallback_plain: Option<&str>,
        reply_markup: Option<&InlineKeyboardMarkup>,
    ) -> TelegramApiResult<Value> {
        let mut body = json!({
            "chat_id": chat_id,
            "message_id": message_id,
            "text": slice_utf8_chars(text, 4_096),
            "disable_web_page_preview": true,
        });
        if let Some(obj) = body.as_object_mut() {
            if let Some(pm) = parse_mode {
                obj.insert("parse_mode".to_string(), json!(pm.as_api_str()));
            }
            if let Some(rm) = reply_markup {
                obj.insert("reply_markup".to_string(), json!(rm));
            }
        }

        let res: TelegramApiResult<Value> = self
            .call_json(
                bot_token,
                "editMessageText",
                body.clone(),
                Some(Duration::from_secs(20)),
            )
            .await;
        if !res.ok
            && parse_mode.is_some()
            && res
                .error
                .as_deref()
                .is_some_and(|e| e.to_ascii_lowercase().contains("can't parse entities"))
        {
            if let Some(obj) = body.as_object_mut() {
                obj.remove("parse_mode");
                if let Some(plain) = fallback_plain {
                    obj.insert("text".to_string(), json!(slice_utf8_chars(plain, 4_096)));
                }
            }
            return self
                .call_json(
                    bot_token,
                    "editMessageText",
                    body,
                    Some(Duration::from_secs(20)),
                )
                .await;
        }
        res
    }

    pub async fn edit_message_reply_markup(
        &self,
        bot_token: &str,
        chat_id: i64,
        message_id: i64,
        reply_markup: &InlineKeyboardMarkup,
    ) -> TelegramApiResult<Value> {
        self.call_json(
            bot_token,
            "editMessageReplyMarkup",
            json!({
                "chat_id": chat_id,
                "message_id": message_id,
                "reply_markup": reply_markup,
            }),
            Some(Duration::from_secs(12)),
        )
        .await
    }

    pub async fn delete_message(
        &self,
        bot_token: &str,
        chat_id: i64,
        message_id: i64,
    ) -> TelegramApiResult<bool> {
        self.call_json(
            bot_token,
            "deleteMessage",
            json!({
                "chat_id": chat_id,
                "message_id": message_id,
            }),
            Some(Duration::from_secs(10)),
        )
        .await
    }

    pub async fn answer_callback_query(
        &self,
        bot_token: &str,
        callback_query_id: &str,
        text: Option<&str>,
        show_alert: bool,
    ) -> TelegramApiResult<bool> {
        let mut body = json!({ "callback_query_id": callback_query_id });
        if let Some(obj) = body.as_object_mut() {
            if let Some(t) = text.filter(|s| !s.is_empty()) {
                obj.insert("text".to_string(), json!(slice_utf8_chars(t, 200)));
            }
            if show_alert {
                obj.insert("show_alert".to_string(), json!(true));
            }
        }
        self.call_json(
            bot_token,
            "answerCallbackQuery",
            body,
            Some(Duration::from_secs(8)),
        )
        .await
    }

    pub async fn send_chat_action(
        &self,
        bot_token: &str,
        chat_id: i64,
        topic_id: Option<i64>,
        action: &str,
    ) -> TelegramApiResult<bool> {
        let mut body = json!({
            "chat_id": chat_id,
            "action": action,
        });
        if let Some(tid) = topic_id {
            if let Some(obj) = body.as_object_mut() {
                obj.insert("message_thread_id".to_string(), json!(tid));
            }
        }
        self.call_json(
            bot_token,
            "sendChatAction",
            body,
            Some(Duration::from_secs(6)),
        )
        .await
    }

    pub async fn send_plain_message(
        &self,
        bot_token: &str,
        chat_id: i64,
        topic_id: Option<i64>,
        text: &str,
        disable_web_page_preview: bool,
    ) -> TelegramApiResult<Value> {
        let mut body = json!({
            "chat_id": chat_id,
            "text": slice_utf8_chars(text, 4_096),
            "disable_web_page_preview": disable_web_page_preview,
        });
        if let Some(tid) = topic_id {
            if let Some(obj) = body.as_object_mut() {
                obj.insert("message_thread_id".to_string(), json!(tid));
            }
        }
        self.call_json(
            bot_token,
            "sendMessage",
            body,
            Some(Duration::from_secs(20)),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn send_multipart_media(
        &self,
        bot_token: &str,
        endpoint: &str,
        field_name: &str,
        chat_id: i64,
        topic_id: Option<i64>,
        file_name: &str,
        mime_type: &str,
        bytes: Vec<u8>,
        caption: Option<&str>,
        parse_mode: Option<&str>,
    ) -> TelegramApiResult<Value> {
        let clean = match validate_bot_token(bot_token) {
            Ok(t) => t,
            Err(e) => return TelegramApiResult::err(e),
        };
        let url = format!("{}/bot{}/{endpoint}", self.api_base_url, clean);
        let fallback_bytes = bytes.clone();
        let base_part = Part::bytes(bytes).file_name(file_name.to_string());
        let part = match base_part.mime_str(mime_type) {
            Ok(p) => p,
            Err(_) => Part::bytes(fallback_bytes).file_name(file_name.to_string()),
        };
        let mut form = Form::new()
            .text("chat_id", chat_id.to_string())
            .part(field_name.to_string(), part);
        if let Some(tid) = topic_id {
            form = form.text("message_thread_id", tid.to_string());
        }
        if let Some(cap) = caption.filter(|s| !s.is_empty()) {
            form = form.text("caption", slice_utf8_chars(cap, 1_024).to_string());
            if let Some(pm) = parse_mode.filter(|s| !s.is_empty()) {
                form = form.text("parse_mode", pm.to_string());
            }
        }
        let resp = match self
            .http
            .post(&url)
            .multipart(form)
            .timeout(Duration::from_secs(45))
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                return TelegramApiResult::err(sanitize_token(
                    &format!("Không thể gửi media Telegram ({endpoint}): {e}"),
                    &clean,
                ));
            }
        };
        let status_code = resp.status().as_u16();
        let val: Option<Value> = resp.json().await.ok();
        let ok = (200..300).contains(&status_code)
            && val
                .as_ref()
                .and_then(|v| v.get("ok"))
                .and_then(Value::as_bool)
                == Some(true);
        if !ok {
            let fallback_desc = format!("{endpoint} thất bại");
            let desc = val
                .as_ref()
                .and_then(|v| v.get("description"))
                .and_then(Value::as_str)
                .unwrap_or(&fallback_desc);
            return TelegramApiResult {
                ok: false,
                status_code: Some(status_code),
                error_code: Some(i64::from(status_code)),
                error: Some(sanitize_token(desc, &clean)),
                result: None,
            };
        }
        TelegramApiResult {
            ok: true,
            status_code: Some(status_code),
            error_code: None,
            error: None,
            result: val.and_then(|v| v.get("result").cloned()),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn send_document_bytes(
        &self,
        bot_token: &str,
        chat_id: i64,
        topic_id: Option<i64>,
        file_name: &str,
        mime_type: &str,
        bytes: Vec<u8>,
        caption_html: Option<&str>,
    ) -> TelegramApiResult<Value> {
        self.send_multipart_media(
            bot_token,
            "sendDocument",
            "document",
            chat_id,
            topic_id,
            file_name,
            mime_type,
            bytes,
            caption_html,
            Some("HTML"),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn send_document_bytes_plain(
        &self,
        bot_token: &str,
        chat_id: i64,
        topic_id: Option<i64>,
        file_name: &str,
        mime_type: &str,
        bytes: Vec<u8>,
        caption: Option<&str>,
    ) -> TelegramApiResult<Value> {
        self.send_multipart_media(
            bot_token,
            "sendDocument",
            "document",
            chat_id,
            topic_id,
            file_name,
            mime_type,
            bytes,
            caption,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn send_photo_bytes(
        &self,
        bot_token: &str,
        chat_id: i64,
        topic_id: Option<i64>,
        file_name: &str,
        mime_type: &str,
        bytes: Vec<u8>,
        caption: Option<&str>,
    ) -> TelegramApiResult<Value> {
        self.send_multipart_media(
            bot_token,
            "sendPhoto",
            "photo",
            chat_id,
            topic_id,
            file_name,
            mime_type,
            bytes,
            caption,
            None,
        )
        .await
    }

    pub async fn get_file(&self, bot_token: &str, file_id: &str) -> TelegramApiResult<Value> {
        self.call_json(
            bot_token,
            "getFile",
            json!({ "file_id": file_id }),
            Some(Duration::from_secs(15)),
        )
        .await
    }

    pub async fn download_file(
        &self,
        bot_token: &str,
        remote_file_path: &str,
    ) -> Result<Vec<u8>, String> {
        let clean = validate_bot_token(bot_token)?;
        let safe_path = remote_file_path.trim_start_matches('/');
        let url = format!("{}/file/bot{}/{}", self.api_base_url, clean, safe_path);
        let resp = self
            .http
            .get(&url)
            .timeout(Duration::from_secs(45))
            .send()
            .await
            .map_err(|e| sanitize_token(&format!("Lỗi tải tệp Telegram: {e}"), &clean))?;
        if !resp.status().is_success() {
            return Err(format!(
                "Không tải được tệp Telegram (HTTP {}).",
                resp.status().as_u16()
            ));
        }
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| sanitize_token(&format!("Lỗi đọc dữ liệu tệp: {e}"), &clean))?;
        Ok(bytes.to_vec())
    }
}
