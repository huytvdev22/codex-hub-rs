//! Kho mẫu prompt & header riêng cho luồng Assistant (đồng bộ `codex-chatgpt-web`,
//! giữ cách ly khỏi `WebPromptCompiler` của Codex IDE).

use crate::templates::build_text_only_chat_protocol;
use hub_core::WebProtocolErrorCode;
use serde_json::Value;

/// Gợi ý định dạng nhẹ cho Turn 2+ hội thoại bình thường (có tool executor kèm `apply_patch`).
pub const ASSISTANT_CONVERSATION_HINT: &str = "(Nhắc nhẹ: BẮT BUỘC bọc toàn bộ phản hồi trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa đúng 1 cặp `[[RESP]]`...`[[/RESP]]` trên dòng riêng; cần chạy lệnh/lấy URL/sửa file/gọi MCP thì đừng bảo tự chạy tay hay từ chối — xuất thẳng `[[CALL]]` hoặc `[[PATCH]]` để app mình chạy hộ, xong hết thì viết Markdown trong `[[RESP]]`.)";

/// Gợi ý định dạng nhẹ cho Turn 2+ hội thoại có tool nhưng KHÔNG có `apply_patch` (Safe mode / MCP-only).
pub const ASSISTANT_CONVERSATION_NO_PATCH_HINT: &str = "(Nhắc nhẹ: BẮT BUỘC bọc toàn bộ phản hồi trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa đúng 1 cặp `[[RESP]]`...`[[/RESP]]` trên dòng riêng; cần gọi công cụ trong danh sách thì đừng bảo tự chạy tay hay từ chối — xuất thẳng `[[CALL]]` để app mình chạy hộ, xong hết thì viết Markdown trong `[[RESP]]`.)";

/// Gợi ý định dạng nhẹ cho Turn 2+ hội thoại văn bản thuần (không có tool executor).
pub const ASSISTANT_CONVERSATION_TEXT_ONLY_HINT: &str = "(Nhắc nhẹ: BẮT BUỘC bọc toàn bộ phản hồi trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa đúng 1 cặp `[[RESP]]`...`[[/RESP]]` trên dòng riêng; phiên này chỉ trò chuyện văn bản trực tiếp nên không xuất thẻ lệnh.)";

/// Khung nhắc 4-backtick ngắn cho hội thoại `Conversation` kéo dài (giảm lỗi `MISSING_TRANSPORT_FENCE`).
pub const ASSISTANT_LONG_CONVERSATION_FENCE_REMINDER: &str =
    "````markdown\n[[RESP]]\n<nội dung trả lời hoặc [[CALL]] / [[PATCH]]>\n[[/RESP]]\n````";

/// Chốt cuối cho các turn `USER_INPUT_ANSWER`, `TOOL_ERROR_FEEDBACK`, `TOOL_RESULT_CONTINUATION` và internal bridge follow-up.
pub const ASSISTANT_TOOL_TURN_ANCHOR: &str = "(Nhắc định dạng: BẮT BUỘC bọc toàn bộ trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa đúng 1 cặp `[[RESP]]`...`[[/RESP]]` trên dòng riêng — gọi lệnh tiếp thì đặt `[[CALL]]` / `[[PATCH]]`, xong hết thì viết Markdown trong `[[RESP]]`.)";

/// Chốt cuối cho các turn `TOOL_RESULT_CONTINUATION` ở chế độ MCP-only (không có shell/apply_patch).
pub const ASSISTANT_MCP_TOOL_TURN_ANCHOR: &str = "(Nhắc định dạng: BẮT BUỘC bọc toàn bộ trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa đúng 1 cặp `[[RESP]]`...`[[/RESP]]` trên dòng riêng — gọi tiếp công cụ trong danh sách thì đặt `[[CALL]]`, xong hết thì viết Markdown trong `[[RESP]]`.)";

/// Micro-anchor nhắc mẫu cú pháp gọn trong vòng lặp dài (depth >= 8 mỗi 6 bước) hoặc ngay sau lỗi tool.
pub fn build_assistant_protocol_sample_anchor(has_apply_patch: bool) -> &'static str {
    if has_apply_patch {
        "[Nhắc nhanh cú pháp trong lượt dài]\n\
- Gọi công cụ: `[[CALL]]{\"name\":\"read_file\",\"arguments\":{\"path\":\"README.md\"}}[[/CALL]]`\n\
- Sửa file (1 file/lượt, không gắn thuộc tính lên thẻ mở `[[PATCH]]`): `[[PATCH]]` → `*** Begin Patch` ... `*** End Patch` → `[[/PATCH]]`\n\
- Cần tra cứu cấu hình/công cụ Codex Hub: `[[CALL]]{\"name\":\"hub_help\",\"arguments\":{\"topic\":\"overview\"}}[[/CALL]]`"
    } else {
        "[Nhắc nhanh cú pháp trong lượt dài]\n\
- Gọi công cụ / tra cứu cấu hình Codex Hub: `[[CALL]]{\"name\":\"hub_help\",\"arguments\":{\"topic\":\"overview\"}}[[/CALL]]`"
    }
}

/// Mở đầu cho `TOOL_RESULT_CONTINUATION`.
pub const ASSISTANT_TOOL_RESULT_HEADER: &str = "Mình gửi lại kết quả ứng dụng trên máy vừa chạy ở `[[RESULT]]` bên dưới (exit code `0` hoặc trống = xong). Nếu đang làm tác vụ nhiều bước, nhớ cập nhật `[[STEP]]` khi xong/chuyển mục (gửi lại checklist bên trong `[[STEP]]...[[/STEP]]` hoặc `[[STEP]]step: N[[/STEP]]` — chỉ dùng `step: N` khi đã gửi checklist trong `[[STEP]]` ở lượt trước). Nếu vẫn còn bước tiếp theo (ví dụ đã chụp/tạo xong thì gọi tiếp `telegram_send_photo` để gửi cho mình luôn nhé — app không giới hạn số bước đâu), bạn gửi tiếp `[[CALL]]` / `[[PATCH]]` bọc trong 1 codeblock 4-backtick ````markdown chứa `[[RESP]]...[[/RESP]]`; còn xong hết rồi thì viết câu trả lời Markdown gọn trong codeblock 4-backtick ````markdown đó cho mình.";

/// Mở đầu cho `TOOL_RESULT_CONTINUATION` ở chế độ MCP-only (không nhắc `apply_patch`).
pub const ASSISTANT_MCP_TOOL_RESULT_HEADER: &str = "Mình gửi lại kết quả công cụ vừa chạy ở `[[RESULT]]` bên dưới. Nếu vẫn còn bước tiếp theo (ví dụ đã chụp/tạo xong thì gọi tiếp `telegram_send_photo` để gửi cho mình luôn nhé — app không giới hạn số bước đâu), bạn gửi tiếp `[[CALL]]` (chỉ dùng tên công cụ trong danh sách) bọc trong 1 codeblock 4-backtick ````markdown chứa `[[RESP]]...[[/RESP]]`; còn xong hết rồi thì viết câu trả lời Markdown gọn trong codeblock 4-backtick ````markdown đó cho mình.";

/// Mở đầu cho `TOOL_ERROR_FEEDBACK`.
pub const ASSISTANT_TOOL_ERROR_HEADER: &str = "Ứng dụng trên máy mình vừa chạy công cụ nhưng báo lỗi ở `[[RESULT]]` bên dưới. Bạn xem lỗi rồi gửi giúp mình một lệnh/tham số khác bọc trong 1 codeblock 4-backtick ````markdown chứa `[[RESP]]...[[/RESP]]` (đừng lặp lại y hệt lệnh vừa lỗi), hoặc giải thích ngắn gọn bên trong cho mình biết nhé.";

/// Mở đầu cho `USER_INPUT_ANSWER`.
pub const ASSISTANT_USER_INPUT_HEADER: &str = "Phản hồi mình vừa chọn/nhập qua Telegram:";

/// Chốt cuối cùng khi `normalized.images` không rỗng.
pub const ASSISTANT_IMAGE_ATTACHMENT_HINT: &str =
    "Ảnh đính kèm: bạn quan sát trực tiếp hình ảnh đính kèm để trả lời nhé.";

/// Bootstrap giao thức `FIRST_HANDSHAKE` cho luồng Assistant.
/// - `has_coding_tools = true`: đầy đủ `exec_command` / `apply_patch` / `tool_search` / MCP.
/// - `has_coding_tools = false, has_any_tools = true`: biến thể MCP-only gọn cho điện thoại (tránh bịa shell).
/// - `has_any_tools = false`: trò chuyện văn bản thuần.
pub fn build_assistant_protocol(has_coding_tools: bool, has_any_tools: bool) -> String {
    build_assistant_protocol_with_capabilities(
        has_coding_tools,
        has_any_tools,
        has_coding_tools,
        has_coding_tools,
    )
}

/// Bootstrap giao thức `FIRST_HANDSHAKE` theo đúng năng lực thực tế của phiên Assistant
/// (giữ nguyên chữ ký 4 tham số tương thích ngược).
pub fn build_assistant_protocol_with_capabilities(
    has_coding_tools: bool,
    has_any_tools: bool,
    has_apply_patch: bool,
    has_deferred: bool,
) -> String {
    build_assistant_protocol_for_tools(
        has_coding_tools,
        has_any_tools,
        has_apply_patch,
        has_deferred,
        has_coding_tools,
    )
}

/// Bootstrap giao thức `FIRST_HANDSHAKE` phân biệt rõ `has_read_file` khi chạy Safe mode / Cron
/// (không có shell/apply_patch nhưng VẪN có `read_file` cục bộ).
pub fn build_assistant_protocol_for_tools(
    has_coding_tools: bool,
    has_any_tools: bool,
    has_apply_patch: bool,
    has_deferred: bool,
    has_read_file: bool,
) -> String {
    if !has_any_tools {
        return build_text_only_chat_protocol();
    }
    let deferred_hint = if has_deferred {
        "\n     (Mở khóa `Deferred`: `[[CALL]]{\"name\":\"tool_search\",\"arguments\":{\"query\":\"agent-desktop\"}}[[/CALL]]`, mỗi lần 1 server.)"
    } else {
        ""
    };
    if !has_coding_tools {
        let deferred_mcp_note = if has_deferred {
            "\n   - Khi cần nhóm công cụ `Deferred` (chưa hiện chi tiết), gọi `[[CALL]]{\"name\":\"tool_search\",\"arguments\":{\"query\":\"<tên-server-hoặc-từ-khóa>\"}}[[/CALL]]` (mỗi lần 1 server) để mở khóa rồi gọi trực tiếp bằng tên chính xác."
        } else {
            ""
        };
        let (bridge_intro, cap_note) = if has_read_file {
            (
                "Mình dùng ứng dụng Trợ lý cục bộ (Codex Hub) làm cầu nối gọi các công cụ cục bộ (bao gồm `read_file` đọc tệp trên máy) và các công cụ MCP đã liệt kê bên dưới:",
                "phiên này có sẵn `read_file` để đọc tệp văn bản trên máy nhưng chưa bật chạy shell hay sửa file cục bộ",
            )
        } else {
            (
                "Mình dùng ứng dụng Trợ lý cục bộ (Codex Hub) làm cầu nối gọi các công cụ MCP đã liệt kê bên dưới:",
                "phiên này không hỗ trợ chạy shell hay sửa file cục bộ",
            )
        };
        return format!(
            "Lưu ý:\n\
{bridge_intro}\n\
1. **Mọi câu trả lời** (cả lúc gọi công cụ lẫn lúc trả lời cuối) **BẮT BUỘC** bọc trọn trong ĐÚNG 1 codeblock 4-backtick ````markdown ... ```` (để giao diện web giữ nguyên raw Markdown, link tương đối và không tự render thành HTML/widget), bên trong có đúng 1 cặp `[[RESP]]` và `[[/RESP]]` trên dòng riêng. Không viết bất kỳ ký tự nào bên ngoài codeblock 4-backtick này.\n\
2. Cơ chế Text-Relay: Các công cụ ở mục `[CÔNG CỤ KHẢ DỤNG]` bên dưới (kể cả `read_file` nếu có) **KHÔNG đăng ký trong native tools/MCP/Connectors trên server web của bạn** — đừng tìm trong danh sách native tools của nền tảng, **ĐỪNG dùng MCP/Connectors của web** (`Automations`, `Plugin_Management`), và **đừng bảo mình tự chạy tay hay báo \"chưa kết nối cầu nối\"**. Ở phía bạn, `[[CALL]]` chỉ là **văn bản thuần** bên trong codeblock 4-backtick; ứng dụng **Codex Hub** đang đọc khung chat web này trên máy mình sẽ tự bắt thẻ văn bản đó, thực thi hộ ({cap_note}) rồi gửi tin nhắn kế tiếp chứa `[[RESULT]]` cho bạn.{deferred_mcp_note}\n\
   ````markdown\n\
   [[RESP]]\n\
   [[CALL]]{{\"name\":\"<TÊN_TOOL>\",\"arguments\":{{\"<THAM_SỐ>\":\"<GIÁ_TRỊ>\"}}}}[[/CALL]]\n\
   [[/RESP]]\n\
   ````\n\
3. Khi đã đủ thông tin hoặc trả lời hỏi đáp thường: viết câu trả lời Markdown gọn ngay bên trong `[[RESP]]...[[/RESP]]` của codeblock 4-backtick ````markdown. Chỉ dùng Markdown chuẩn (GFM: heading, danh sách, bảng, code block) — KHÔNG dùng thẻ JSX/MDX tùy biến kiểu `<Steps>`, `<Step>`, `<Callout>`, `<Tabs>`. Không nhắc tên các thẻ giao thức nội bộ (`[[RESP]]`, `[[CALL]]`, `[[PATCH]]`, `[[STEP]]`) trong câu trả lời thường trừ khi người dùng hỏi trực tiếp về cơ chế cầu nối."
        );
    }
    let apply_patch_block = if has_apply_patch {
        "\n   - Tạo/sửa file bằng đúng thẻ mở `[[PATCH]]` (KHÔNG gắn thuộc tính như `path=\"...\"` vào thẻ mở `[[PATCH]]`; công cụ `apply_patch`, **mỗi lượt CHỈ gửi ĐÚNG 1 khối `[[PATCH]]` cho 1 file** — đặc biệt khi tạo file mới hoặc sửa file có ký tự `$` / `${...}` bắt buộc tách từng lượt 1 file để giao diện web không hiểu nhầm công thức `$...$` làm gộp mất xuống dòng; dùng `*** Begin Patch` ... `*** End Patch`, giữ đúng 100% thụt lề, file mới dùng `*** Add File:` kèm `+` mỗi dòng). Luôn ưu tiên `[[PATCH]]` khi tạo/sửa file code dài — KHÔNG nhồi cả file vào `exec_command` (`cat <<'EOF'`) để tránh lỗi escape JSON:\n\
     ````markdown\n\
     [[RESP]]\n\
     [[PATCH]]\n\
     *** Begin Patch\n\
     *** Update File: path/to/file.ext\n\
     @@ context @@\n\
      giữ nguyên\n\
     -xóa\n\
     +thêm\n\
     *** End Patch\n\
     [[/PATCH]]\n\
     [[/RESP]]\n\
     ````"
    } else {
        ""
    };
    let edit_scope = if has_apply_patch {
        "đọc/sửa file"
    } else {
        "đọc file"
    };
    format!(
        "Lưu ý:\n\
Mình dùng ứng dụng Trợ lý cục bộ (Codex Hub) làm cầu nối thực thi lệnh trên máy của mình:\n\
1. **Mọi câu trả lời** (cả lúc gọi công cụ lẫn lúc trả lời cuối) **BẮT BUỘC** bọc trọn trong ĐÚNG 1 codeblock 4-backtick ````markdown ... ```` (để giao diện web giữ nguyên raw Markdown, link tương đối và không tự render thành HTML/widget), bên trong có đúng 1 cặp `[[RESP]]` và `[[/RESP]]` trên dòng riêng. Không viết bất kỳ ký tự nào bên ngoài codeblock 4-backtick này.\n\
2. Cơ chế Text-Relay: Các công cụ ở mục `[CÔNG CỤ KHẢ DỤNG]` bên dưới ({edit_scope}, chạy lệnh, MCP cục bộ, kể cả `Deferred`) **KHÔNG đăng ký trong native tools/MCP/Connectors trên server web của bạn** — đừng tìm trong danh sách native tools của nền tảng, **ĐỪNG dùng MCP/Connectors của web** (`Automations`, `Plugin_Management`), và **đừng bảo mình tự chạy tay hay báo \"chưa kết nối cầu nối\"**. Ở phía bạn, `[[CALL]]` / `[[PATCH]]` chỉ là **văn bản thuần** bên trong codeblock 4-backtick; ứng dụng **Codex Hub** đang đọc khung chat web này trên máy mình sẽ tự bắt thẻ văn bản đó, thực thi trên máy rồi gửi tin nhắn kế tiếp chứa `[[RESULT]]` cho bạn (không giới hạn lượt):\n\
   - Về `[[STEP]]` đặt ngay trên `[[CALL]]`: với **tác vụ nhiều phần hoặc cần sửa từ 2 file trở lên**, **BẮT BUỘC** tạo checklist GFM (3–8 mục) ngay từ lượt đầu hoặc ngay sau khi khảo sát xong, đặt **trọn bên trong cặp thẻ `[[STEP]]...[[/STEP]]`** (KHÔNG viết checklist trần bên ngoài `[[STEP]]`; ví dụ: `[[STEP]]\\n- [x] Bước 1\\n- [ ] Bước 2\\n[[/STEP]]`). `- [x]` đã xong, `- [ ]` đang làm/chờ; ở các lượt sau cập nhật bằng cách gửi lại danh sách trong `[[STEP]]...[[/STEP]]` hoặc `[[STEP]]step: N[[/STEP]]` (chỉ dùng `step: N` sau khi đã gửi checklist trong `[[STEP]]`). Chỉ các tác vụ ngắn 1–2 lệnh mới dùng 1 dòng trần `[[STEP]]Mô tả ngắn đang làm gì[[/STEP]]`.\n\
   - Gọi tool (nên đặt nhiều `[[CALL]]` song song khi chỉ đọc):\n\
     ````markdown\n\
     [[RESP]]\n\
     [[CALL]]{{\"name\":\"<TÊN_TOOL>\",\"arguments\":{{\"<THAM_SỐ>\":\"<GIÁ_TRỊ>\"}}}}[[/CALL]]\n\
     [[/RESP]]\n\
     ````{deferred_hint}{apply_patch_block}\n\
3. Khi đã đủ thông tin hoặc trả lời hỏi đáp thường: viết câu trả lời Markdown gọn ngay bên trong `[[RESP]]...[[/RESP]]` của codeblock 4-backtick ````markdown. Chỉ dùng Markdown chuẩn (GFM: heading, danh sách, bảng, code block) — KHÔNG dùng thẻ JSX/MDX tùy biến kiểu `<Steps>`, `<Step>`, `<Callout>`, `<Tabs>`. Không nhắc tên các thẻ giao thức nội bộ (`[[RESP]]`, `[[CALL]]`, `[[PATCH]]`, `[[STEP]]`) trong câu trả lời thường trừ khi người dùng hỏi trực tiếp về cơ chế cầu nối."
    )
}

/// Giao thức Structured JSON Output cho luồng Assistant (nhúng nguyên JSON Schema).
pub fn build_assistant_structured_json_protocol(
    schema_name: &str,
    strict: bool,
    schema: &Value,
) -> String {
    let schema_json = serde_json::to_string(schema).unwrap_or_else(|_| "{}".to_string());
    format!(
        "Xuất DUY NHẤT 1 đối tượng JSON hợp lệ khớp JSON Schema \"{schema_name}\" (strict={strict}), BẮT BUỘC đặt bên trong DUY NHẤT 1 code block ```json ... ``` (KHÔNG xuất JSON trần bên ngoài code block, không kèm lời giải thích hay thẻ XML):\n```json\n{schema_json}\n```"
    )
}

/// Tạo prompt retry định dạng / từ chối mẫu / JSON schema cho luồng Assistant.
pub fn build_assistant_format_retry_prompt(
    code: WebProtocolErrorCode,
    message: &str,
    attempt: u8,
    schema_hint: Option<&str>,
    structured_format: Option<(&str, &Value)>,
    has_tool_executor: bool,
) -> String {
    if code == WebProtocolErrorCode::CannedRefusal {
        if let Some((name, schema)) = structured_format {
            let schema_json = serde_json::to_string(schema).unwrap_or_else(|_| "{}".to_string());
            return format!(
                "Dựa trên dữ liệu mình vừa gửi ở lượt trước, bạn giúp mình xuất đúng 1 đối tượng JSON hợp lệ trong khối ```json ... ``` theo schema \"{name}\" nhé:\n```json\n{schema_json}\n```"
            );
        }
        if !has_tool_executor {
            return if attempt >= 1 {
                "Mình chỉ cần bạn phân tích phần nội dung và thông tin mình vừa gửi ở trên rồi gửi câu trả lời Markdown tự nhiên trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa cặp thẻ `[[RESP]]`...`[[/RESP]]` giúp mình nhé (phiên này chỉ trò chuyện văn bản, không dùng thẻ lệnh).".to_string()
            } else {
                "Bạn tiếp tục xem yêu cầu và dữ liệu mình vừa gửi ở trên rồi gửi câu trả lời Markdown trực tiếp trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa cặp thẻ `[[RESP]]`...`[[/RESP]]` giúp mình nhé (phiên này chỉ trò chuyện văn bản, không dùng thẻ lệnh).".to_string()
            };
        }
        return if attempt >= 1 {
            "Mình chỉ cần bạn phân tích phần nội dung và thông tin mình vừa gửi ở trên rồi gửi bước tiếp theo (hoặc câu trả lời Markdown) trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa cặp thẻ `[[RESP]]`...`[[/RESP]]` giúp mình nhé.".to_string()
        } else {
            "Bạn tiếp tục xem yêu cầu và dữ liệu mình vừa gửi ở trên rồi gửi bước tiếp theo trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa cặp thẻ `[[RESP]]`...`[[/RESP]]` (gọi `[[CALL]]` qua cầu nối hoặc trả lời Markdown trực tiếp bên trong) giúp mình nhé.".to_string()
        };
    }

    if code == WebProtocolErrorCode::InvalidJsonSchemaOutput {
        if let Some((name, schema)) = structured_format {
            let schema_json = serde_json::to_string(schema).unwrap_or_else(|_| "{}".to_string());
            return format!(
                "JSON vừa rồi chưa khớp schema \"{name}\" ({message}). Hãy gửi lại DUY NHẤT 1 code block ```json ... ``` chứa đối tượng JSON hợp lệ theo schema (KHÔNG xuất JSON trần bên ngoài code block, không kèm giải thích hay thẻ XML):\n```json\n{schema_json}\n```"
            );
        }
    }

    if !has_tool_executor {
        return format!(
            "Phản hồi vừa rồi chưa đọc được do lỗi định dạng [{code:?}]: {message}\n\nHãy bọc toàn bộ câu trả lời văn bản trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa đúng 1 cặp `[[RESP]]`...`[[/RESP]]` (không dùng thẻ lệnh):\n````markdown\n[[RESP]]\n... câu trả lời Markdown ...\n[[/RESP]]\n````"
        );
    }

    if matches!(
        code,
        WebProtocolErrorCode::InvalidPatchEnvelope | WebProtocolErrorCode::InvalidPatchGrammar
    ) {
        return format!(
            "Bản vá vừa rồi bị thiếu khung `*** Begin Patch`...`*** End Patch` hoặc bị giao diện web gộp mất xuống dòng (thường do gửi gộp nhiều file hoặc có nhiều cặp ký tự `$` / `${{...}}`). ({message})\n\nBạn hãy tách nhỏ và gửi lại **từng file một** (mỗi lượt ĐÚNG 1 khối `[[PATCH]]` cho 1 file, chia hunk ngắn hơn nếu có `${{...}}`) bên trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa `[[RESP]]`...`[[/RESP]]` nhé:\n````markdown\n[[RESP]]\n[[PATCH]]\n*** Begin Patch\n*** Update File: path/to/file.ext\n...\n*** End Patch\n[[/PATCH]]\n[[/RESP]]\n````"
        );
    }

    let hint_part = schema_hint
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|h| format!("\n\n{h}"))
        .unwrap_or_default();
    format!(
        "Phản hồi vừa rồi chưa đọc được do lỗi định dạng [{code:?}]: {message}{hint_part}\n\nHãy bọc toàn bộ phản hồi trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa đúng 1 cặp `[[RESP]]`...`[[/RESP]]`:\n````markdown\n[[RESP]]\n... gọi [[CALL]] / [[PATCH]], HOẶC câu trả lời Markdown ...\n[[/RESP]]\n````"
    )
}

/// Prompt nắn model khi phủ nhận nhầm công cụ cầu nối cục bộ đang bật (ví dụ báo "không có `skills.describe` / `read_file`").
pub fn build_assistant_bridge_refusal_retry_prompt(available_bridge_tools: &[&str]) -> String {
    build_assistant_bridge_refusal_retry_prompt_with_context(available_bridge_tools, None)
}

/// Prompt nắn model theo đúng công cụ đang bị từ chối nhầm trong `refusal_text`,
/// tránh ép cứng ví dụ `read_file` khi model đang định gọi `skills.describe` / `tool_search` / `session_search`.
pub fn build_assistant_bridge_refusal_retry_prompt_with_context(
    available_bridge_tools: &[&str],
    refusal_text: Option<&str>,
) -> String {
    let preferred = [
        "memory_manage",
        "skill_manage",
        "cronjob_manage",
        "hub_control",
        "hub_help",
        "view_image",
        "ask_agent",
        "skills.describe",
        "read_file",
        "session_search",
        "exec_command",
        "apply_patch",
        "tool_search",
    ];
    let mut picked: Vec<&str> = Vec::new();
    for p in preferred {
        if available_bridge_tools.iter().any(|t| {
            let bare = t.trim().strip_prefix("functions.").unwrap_or(t.trim());
            bare.eq_ignore_ascii_case(p)
        }) {
            picked.push(p);
        }
    }
    if picked.is_empty() {
        for t in available_bridge_tools.iter().take(5) {
            picked.push(t.trim());
        }
    }
    let has_picked = |name: &str| picked.iter().any(|t| t.eq_ignore_ascii_case(name));
    let refusal_lower = refusal_text.unwrap_or("").to_ascii_lowercase();
    let sample_block = if refusal_lower.contains("memory_manage") && has_picked("memory_manage") {
        "[[CALL]]{\"name\":\"memory_manage\",\"arguments\":{\"action\":\"add\",\"target\":\"preferences\",\"content\":\"<nội_dung_cần_ghi_nhớ>\"}}[[/CALL]]"
    } else if refusal_lower.contains("skill_manage") && has_picked("skill_manage") {
        "[[CALL]]{\"name\":\"skill_manage\",\"arguments\":{\"action\":\"list\"}}[[/CALL]]"
    } else if refusal_lower.contains("cronjob_manage") && has_picked("cronjob_manage") {
        "[[CALL]]{\"name\":\"cronjob_manage\",\"arguments\":{\"action\":\"list\"}}[[/CALL]]"
    } else if refusal_lower.contains("hub_control") && has_picked("hub_control") {
        "[[CALL]]{\"name\":\"hub_control\",\"arguments\":{\"action\":\"get_status\"}}[[/CALL]]"
    } else if refusal_lower.contains("view_image") && has_picked("view_image") {
        "[[CALL]]{\"name\":\"view_image\",\"arguments\":{\"path\":\"<đường_dẫn_ảnh>\"}}[[/CALL]]"
    } else if refusal_lower.contains("skills.describe") && has_picked("skills.describe") {
        "[[CALL]]{\"name\":\"skills.describe\",\"arguments\":{\"names\":[\"<tên-skill>\"]}}[[/CALL]]"
    } else if refusal_lower.contains("tool_search") && has_picked("tool_search") {
        "[[CALL]]{\"name\":\"tool_search\",\"arguments\":{\"query\":\"<từ_khóa>\"}}[[/CALL]]"
    } else if refusal_lower.contains("session_search") && has_picked("session_search") {
        "[[CALL]]{\"name\":\"session_search\",\"arguments\":{\"query\":\"<từ_khóa>\"}}[[/CALL]]"
    } else if refusal_lower.contains("apply_patch")
        && !refusal_lower.contains("exec_command")
        && has_picked("apply_patch")
    {
        "[[PATCH]]\n*** Begin Patch\n*** Update File: path/to/file.ext\n@@ context @@\n-cũ\n+mới\n*** End Patch\n[[/PATCH]]"
    } else if refusal_lower.contains("exec_command") && has_picked("exec_command") {
        "[[CALL]]{\"name\":\"exec_command\",\"arguments\":{\"cmd\":\"<lệnh>\"}}[[/CALL]]"
    } else if has_picked("read_file") {
        "[[CALL]]{\"name\":\"read_file\",\"arguments\":{\"path\":\"<đường_dẫn_tệp>\"}}[[/CALL]]"
    } else if has_picked("skills.describe") {
        "[[CALL]]{\"name\":\"skills.describe\",\"arguments\":{\"names\":[\"<tên-skill>\"]}}[[/CALL]]"
    } else {
        "[[CALL]]{\"name\":\"<TÊN_CÔNG_CỤ>\",\"arguments\":{}}[[/CALL]]"
    };
    let tools_csv = picked.join(", ");
    let continuation_hint = if has_picked("apply_patch") && has_picked("exec_command") {
        " Bạn có thể xuất thẳng `[[CALL]]` hoặc `[[PATCH]]` ngay lượt này để làm nốt các bước còn dang dở, đừng tự dừng và báo thiếu công cụ cục bộ."
    } else {
        ""
    };
    format!(
        "Đúng là trên runtime server web của bạn KHÔNG có native tool cục bộ và codeblock 4-backtick ở phía bạn chỉ là văn bản thuần — đó chính là cơ chế Text-Relay của Codex Hub!\n\
Ứng dụng Codex Hub trên máy mình đang đọc trực tiếp văn bản bạn xuất ra trên khung chat này (các công cụ đang sẵn sàng: {tools_csv}). Bạn chỉ cần xuất đúng khối văn bản thuần dưới đây cho công cụ cần gọi, máy mình sẽ tự bắt thẻ, thực thi thật và gửi tin nhắn kế tiếp chứa `[[RESULT]]` cho bạn ngay:{continuation_hint}\n\
````markdown\n\
[[RESP]]\n\
{sample_block}\n\
[[/RESP]]\n\
````"
    )
}

/// Prompt nhắc model khi lặp lại y hệt công cụ + tham số vừa thất bại.
pub fn build_assistant_repeated_failed_tool_prompt(
    tool_name: &str,
    error_snippet: Option<&str>,
) -> String {
    let err_line = error_snippet
        .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|s| !s.is_empty())
        .map(|s| {
            let clipped: String = s.chars().take(260).collect();
            format!("\nLỗi trước: `{clipped}`")
        })
        .unwrap_or_default();
    format!(
        "Bạn vừa lặp lại công cụ `{tool_name}` với đúng tham số vừa thất bại.{err_line}\nHãy đổi cách kiểm tra/tham số khác (nếu là `apply_patch` hãy đọc lại file trước) hoặc báo ngắn gọn nguyên nhân bằng Markdown — và nhớ bọc toàn bộ trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa `[[RESP]]`...`[[/RESP]]`."
    )
}

/// Định dạng prompt follow-up sau khi thực thi internal bridge (`tools.describe` / `skills.describe`).
pub fn format_internal_bridge_followup_prompt(
    entries: &[(String, Value)],
    pending_external_calls_count: usize,
    anchor: &str,
) -> String {
    let multi = entries.len() > 1;
    let mut blocks = Vec::with_capacity(entries.len() + 2);
    for (idx, (tool_name, payload)) in entries.iter().enumerate() {
        let json_str = serde_json::to_string(payload).unwrap_or_else(|_| "{}".to_string());
        let heading = if multi {
            format!("Kết quả tra cứu #{} ({tool_name}):", idx + 1)
        } else {
            format!("Kết quả tra cứu ({tool_name}):")
        };
        blocks.push(format!("{heading}\n```json\n{json_str}\n```"));
    }
    if pending_external_calls_count > 0 {
        blocks.push(
            "[Các `[[CALL]]` thực thi khác trong cùng tin nhắn vừa rồi chưa chạy — hãy gọi lại chúng sau khi xem thông tin dưới đây.]"
                .to_string(),
        );
    }
    if !anchor.trim().is_empty() {
        blocks.push(anchor.trim().to_string());
    }
    blocks.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_refusal_retry_keeps_skills_describe_instead_of_forcing_read_file() {
        let tools = ["read_file", "skills.describe", "session_search"];
        let skills_retry = build_assistant_bridge_refusal_retry_prompt_with_context(
            &tools,
            Some("Không thể thực thi skills.describe trực tiếp (không có cầu nối [[CALL]])."),
        );
        assert!(skills_retry.contains("\"name\":\"skills.describe\""));
        assert!(!skills_retry.contains("\"name\":\"read_file\""));

        let default_retry = build_assistant_bridge_refusal_retry_prompt(&tools);
        assert!(default_retry.contains("\"name\":\"read_file\""));
    }

    #[test]
    fn bridge_refusal_retry_handles_exec_command_and_apply_patch() {
        let tools = ["read_file", "exec_command", "apply_patch"];
        let patch_retry = build_assistant_bridge_refusal_retry_prompt_with_context(
            &tools,
            Some("Phiên web này không có sẵn công cụ apply_patch để ghi file."),
        );
        assert!(patch_retry.contains("[[PATCH]]"));
        assert!(patch_retry.contains("*** Begin Patch"));
        assert!(patch_retry.contains("đừng tự dừng và báo thiếu công cụ cục bộ"));

        let exec_retry = build_assistant_bridge_refusal_retry_prompt_with_context(
            &tools,
            Some("Phiên web hiện tại không có sẵn công cụ thực thi cục bộ (exec_command / apply_patch)."),
        );
        assert!(exec_retry.contains("\"name\":\"exec_command\""));
        assert!(exec_retry.contains("đừng tự dừng và báo thiếu công cụ cục bộ"));
    }

    #[test]
    fn bridge_refusal_retry_handles_memory_manage_and_protocol_bans_mdx_steps() {
        let tools = ["read_file", "memory_manage", "hub_control"];
        let mem_retry = build_assistant_bridge_refusal_retry_prompt_with_context(
            &tools,
            Some(
                "ở phiên này mình không có công cụ `memory_manage` để ghi trực tiếp vào `notes.md`",
            ),
        );
        assert!(mem_retry.contains("\"name\":\"memory_manage\""));
        assert!(mem_retry.contains("\"target\":\"preferences\""));

        let proto_coding = build_assistant_protocol_for_tools(true, true, true, true, true);
        assert!(proto_coding.contains("KHÔNG dùng thẻ JSX/MDX tùy biến kiểu `<Steps>`"));
        let proto_mcp = build_assistant_protocol_for_tools(false, true, false, false, true);
        assert!(proto_mcp.contains("KHÔNG dùng thẻ JSX/MDX tùy biến kiểu `<Steps>`"));
    }
}
