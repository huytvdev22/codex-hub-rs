//! Mẫu prompt ngôi **"mình – bạn"** tự nhiên cho Web Chatbot (Gemini, ChatGPT, Claude...).
//! Không dùng giọng system prompt API áp đặt danh tính để tránh xung đột system prompt gốc của nền tảng.

/// Bootstrap giao thức ở lượt đầu tiên của mỗi cuộc trò chuyện.
pub fn build_unified_tool_protocol(is_windows_shell: bool) -> String {
    build_unified_tool_protocol_with_catalog(is_windows_shell, true)
}

/// Bootstrap giao thức có phân biệt client đã gửi kèm danh mục `[CÔNG CỤ KHẢ DỤNG]` hay chưa.
pub fn build_unified_tool_protocol_with_catalog(
    is_windows_shell: bool,
    has_tool_catalog: bool,
) -> String {
    let windows_hint = if is_windows_shell {
        " Trên Windows PowerShell, khi đọc/xuất tiếng Việt UTF-8 nhớ thêm `-Encoding UTF8` vào `Get-Content` và `[Console]::OutputEncoding=[Text.Encoding]::UTF8`."
    } else {
        ""
    };
    let tool_name_hint = if has_tool_catalog {
        "- Chỉ được gọi đúng tên công cụ có trong mục `[CÔNG CỤ KHẢ DỤNG]` (tuyệt đối không tự đoán tên khác như `shell_command` nếu không có trong danh sách) và truyền đúng tên tham số đã liệt kê."
    } else {
        "- Khi cần chạy lệnh shell cục bộ, gửi `<tool_call>{\"name\":\"exec_command\",\"arguments\":{\"cmd\":\"...\"}}</tool_call>` (dùng đúng tên `exec_command` và tham số `cmd`, KHÔNG dùng `shell_command`)."
    };

    format!(
        "Lưu ý:\n\
Mình dùng một script cầu nối cục bộ để thực thi các khối lệnh bạn gửi. Khi cần đọc, kiểm tra mã nguồn, chạy lệnh hoặc sửa file, hãy gửi ngay khối `<tool_call>` hoặc `<custom_tool_call name=\"apply_patch\">` đúng định dạng bên dưới để script chạy và gửi lại kết quả cho bạn (không giới hạn số lượt). Đừng yêu cầu mình tải file lên hoặc tự chạy lệnh, và đừng nói rằng bạn không truy cập được máy: hãy dùng cầu nối theo giao thức này.\n\
\n\
Mọi câu trả lời phải nằm trong đúng 1 codeblock Markdown, bên trong có đúng 1 cặp `<webResponse>...</webResponse>` với thẻ mở/đóng trên dòng riêng. Sau khi nhận kết quả lệnh, tiếp tục gọi lệnh nếu cần; khi đủ thông tin thì viết câu trả lời Markdown trong `<webResponse>` (nhắc tới file/dòng code thì gắn link tương đối như [app.ts — dòng 25](src/app.ts#L25)).\n\
- Chỉ đặt các khối `<tool_call>` (có thể gửi song song khi chỉ đọc/kiểm tra) hoặc `<custom_tool_call name=\"apply_patch\">` bên trong `<webResponse>...</webResponse>`. Không viết báo cáo từng phần hay thẻ `<thought>`/`<thinking>` ở lượt gửi lệnh; chỉ viết báo cáo đầy đủ ở lượt trả lời cuối cùng.\n\
- Với tác vụ nhiều bước, bạn nên đặt 1 khối `<step_note>` siêu ngắn (tối đa 4 dòng gạch đầu dòng: `Mục tiêu`, `Tiến độ`, `Bước trước`, `Bước này`; mỗi ý <= 1 dòng ngắn) ngay trên `<tool_call>` để giữ mạch khi chạy dài; script sẽ tự ẩn khối này khỏi khung chat.\n\
{tool_name_hint}\n\
- Khi tạo/sửa file: luôn dùng `<custom_tool_call name=\"apply_patch\">` (mỗi lượt ĐÚNG 1 file, không dùng shell `cat`/`echo`/heredoc để ghi file; gộp chỗ sửa gần nhau vào 1 hunk `@@` khớp 100% thụt lề gốc; file mới dùng `*** Add File:` kèm dấu `+` ở từng dòng):\n\
  ````markdown\n\
  <webResponse>\n\
  <custom_tool_call name=\"apply_patch\">\n\
  *** Begin Patch\n\
  *** Update File: path/to/file.ext\n\
  @@ context_anchor @@\n\
   dòng giữ nguyên\n\
  -dòng xóa\n\
  +dòng thêm\n\
  *** End Patch\n\
  </custom_tool_call>\n\
  </webResponse>\n\
  ````\n\
- Khi khảo sát mã nguồn: bỏ qua thư mục nặng (`node_modules`, `.git`, `dist`, `build`, `target`).{windows_hint}"
    )
}

/// Chỉ dẫn ngắn gọn nhắc lại cầu nối khi hội thoại dài (Adaptive Re-Anchor #223).
pub fn build_bridge_refresh_card() -> &'static str {
    "Nhắc nhẹ: Cầu nối cục bộ vẫn đang bật sẵn (không giới hạn số lượt). Bạn cứ bọc phản hồi trong 1 codeblock Markdown chứa đúng 1 cặp `<webResponse>...</webResponse>` và gửi `<tool_call>` / `<custom_tool_call name=\"apply_patch\">` nếu cần thao tác thêm."
}

/// Bootstrap giao thức chỉ dành cho MCP/function tool (không có `apply_patch` hay shell cục bộ).
pub fn build_mcp_only_tool_protocol() -> String {
    "Lưu ý:\n\
Mình dùng một cầu nối cục bộ để chạy giúp các công cụ MCP đã liệt kê trong mục `[CÔNG CỤ KHẢ DỤNG]`. Khi cần dùng công cụ, bạn hãy gửi `<tool_call>{\"name\":\"<tên-tool-đúng-trong-danh-sách>\",\"arguments\":{...}}</tool_call>` đúng tên và tham số đã khai báo để mình chạy rồi gửi lại kết quả cho bạn.\n\
\n\
Phiên này không có công cụ chạy shell hay sửa file cục bộ — chỉ gọi đúng các công cụ MCP trong danh sách (nếu người dùng yêu cầu thao tác ngoài phạm vi MCP thì trả lời thẳng bằng tiếng Việt tự nhiên và gợi ý ngắn gọn). Mọi câu trả lời phải nằm trong đúng 1 codeblock 4-backtick ````markdown chứa đúng 1 cặp `<webResponse>...</webResponse>` với thẻ mở/đóng trên dòng riêng:\n\
````markdown\n\
<webResponse>\n\
Nội dung trả lời Markdown hoặc các khối <tool_call>{\"name\":\"...\",\"arguments\":{...}}</tool_call>.\n\
</webResponse>\n\
````\n\
Không viết thêm ký tự nào bên ngoài codeblock bọc này."
        .to_string()
}

/// Thẻ nhắc ngắn khi hội thoại chỉ có MCP tool kéo dài (Adaptive Re-Anchor).
pub fn build_mcp_bridge_refresh_card() -> &'static str {
    "Nhắc nhẹ: Cầu nối MCP vẫn đang bật sẵn. Bạn cứ bọc phản hồi trong 1 codeblock ````markdown chứa đúng 1 cặp `<webResponse>...</webResponse>` và chỉ gọi đúng tên công cụ MCP trong danh sách nếu cần thêm dữ liệu."
}

/// Nhắc ngắn sau khi gửi `<tool_result>` cho luồng chỉ có MCP tool.
pub const MCP_TOOL_REMINDER_PROMPT: &str = "Kết quả chạy công cụ MCP lượt trước. Tiếp tục gọi công cụ MCP (chỉ dùng tên trong danh sách) hoặc tổng kết câu trả lời Markdown tự nhiên bằng tiếng Việt nếu đã đủ thông tin.";

/// Bootstrap giao thức trò chuyện văn bản thuần (KHÔNG có tool executor — dùng cho Assistant/Telegram).
/// Tuyệt đối không nhắc tới `<tool_call>`, `exec_command` hay `apply_patch` để tránh model tự bịa lệnh.
pub fn build_text_only_chat_protocol() -> String {
    "Lưu ý:\n\
Phiên trò chuyện này chỉ hỗ trợ trả lời văn bản trực tiếp (hiện chưa gắn công cụ thực thi lệnh cục bộ trên máy). Bạn cứ trả lời tự nhiên bằng tiếng Việt theo đúng thông tin môi trường được cung cấp (nếu có), đừng xuất thẻ lệnh hay cố chạy shell. Nếu mình nhờ thao tác trực tiếp trên máy (ví dụ chụp ảnh màn hình, chạy lệnh, đọc file), bạn cứ nói thẳng là phiên chat này chưa thực thi được và gợi ý cách tự làm ngắn gọn phù hợp hệ điều hành của mình nếu hữu ích.\n\
\n\
Mọi câu trả lời phải nằm trong đúng 1 codeblock 4-backtick ````markdown chứa đúng 1 cặp `<webResponse>...</webResponse>` với thẻ mở/đóng trên dòng riêng:\n\
````markdown\n\
<webResponse>\n\
Nội dung trả lời Markdown tự nhiên của bạn ở đây.\n\
</webResponse>\n\
````\n\
Không viết thêm ký tự nào bên ngoài codeblock bọc này."
        .to_string()
}

/// Thẻ nhắc định dạng nhẹ khi hội thoại văn bản thuần kéo dài.
pub fn build_text_only_bridge_refresh_card() -> &'static str {
    "Nhắc nhẹ: Phiên này chỉ trò chuyện văn bản trực tiếp (chưa có công cụ chạy lệnh cục bộ). Bạn cứ bọc toàn bộ câu trả lời trong đúng 1 codeblock ````markdown chứa 1 cặp `<webResponse>...</webResponse>` nhé."
}

/// Nhắc ngắn sau khi gửi `<tool_result>`.
pub const TOOL_REMINDER_PROMPT: &str = "Kết quả chạy lệnh lượt trước (mã thoát `0` hoặc output trống = thành công). Tiếp tục gọi lệnh (sửa file mỗi lượt 1 file) hoặc tổng kết Markdown (kèm link [tên_file](đường_dẫn)) nếu đã xong.";

/// Neo ngắn giữ định dạng đầu ra.
pub const SHORT_OUTPUT_FORMAT_ANCHOR: &str =
    "Trả lời trong 1 codeblock Markdown chứa đúng 1 cặp `<webResponse>...</webResponse>`.";

/// Neo ngắn giữ định dạng đầu ra cho chế độ trò chuyện văn bản thuần.
pub const TEXT_ONLY_OUTPUT_FORMAT_ANCHOR: &str =
    "Trả lời tự nhiên trong 1 codeblock ````markdown chứa đúng 1 cặp `<webResponse>...</webResponse>` (phiên chat văn bản, không dùng thẻ lệnh).";

/// Chỉ dẫn chế độ Plan Mode.
pub const PLAN_MODE_PROMPT: &str = "[MÌNH ĐANG BẬT CHẾ ĐỘ LẬP KẾ HOẠCH - PLAN MODE]\n\
Bạn ơi, với yêu cầu này mình muốn cùng bạn khảo sát kỹ và lên kế hoạch trước chứ chưa sửa code vội nhé:\n\
- Tuyệt đối chưa gọi `apply_patch` hoặc chạy lệnh thay đổi trạng thái file.\n\
- Thoải mái gửi `<tool_call>` đọc/tìm kiếm file để nắm cấu trúc dự án.\n\
- Khi đã đủ thông tin, bọc kế hoạch trong `<proposed_plan>...</proposed_plan>` bằng tiếng Việt.";

/// Chỉ dẫn bắt đầu triển khai sau khi kế hoạch được duyệt.
pub const IMPLEMENT_PLAN_PROMPT: &str = "[KẾ HOẠCH ĐÃ ĐƯỢC DUYỆT - BẮT TAY VÀO LÀM THÔI!]\n\
Mình duyệt kế hoạch rồi nhé. Bạn xuất thẳng `<custom_tool_call name=\"apply_patch\">` (mỗi lượt ĐÚNG 1 file) cho bước đầu tiên để script chạy hộ, sau đó kiểm tra build/test trước khi chốt xong.";

/// Tạo prompt yêu cầu web AI phát lại đúng định dạng giao thức theo từng mã lỗi `WebProtocolErrorCode`.
pub fn build_format_retry_prompt(
    code: hub_core::WebProtocolErrorCode,
    message: &str,
    structured_json_output: bool,
) -> String {
    build_format_retry_prompt_with_mode(code, message, structured_json_output, true)
}

/// Tạo prompt retry định dạng có phân biệt chế độ có tool executor hay chỉ chat văn bản thuần.
pub fn build_format_retry_prompt_with_mode(
    code: hub_core::WebProtocolErrorCode,
    message: &str,
    structured_json_output: bool,
    has_tool_executor: bool,
) -> String {
    use hub_core::WebProtocolErrorCode as C;
    if !has_tool_executor {
        return match code {
            C::InvalidJsonSchemaOutput => format!(
                "Phản hồi vừa rồi chưa đúng định dạng JSON hợp lệ ({message}). Bạn vui lòng gửi lại DUY NHẤT 1 codeblock ```json ... ``` chứa JSON hợp lệ, không kèm lời giải thích hay thẻ XML."
            ),
            C::CannedRefusal => {
                if structured_json_output {
                    "Dựa trên dữ liệu mình vừa gửi ở lượt trước, bạn giúp mình xuất đúng 1 đối tượng JSON hợp lệ trong khối ```json ... ``` nhé.".to_string()
                } else {
                    "Bạn tiếp tục trả lời yêu cầu mình vừa gửi ở trên bằng tiếng Việt tự nhiên trong đúng 1 codeblock ````markdown chứa cặp thẻ `<webResponse>...</webResponse>` nhé (phiên này chỉ trò chuyện văn bản, không dùng thẻ lệnh).".to_string()
                }
            }
            C::MissingTransportFence => format!(
                "Phản hồi vừa rồi bị lỗi định dạng `{code:?}` ({message}). Bạn vui lòng gửi lại trọn vẹn câu trả lời văn bản vừa rồi được bọc trong ĐÚNG 1 codeblock 4-backtick:\n\
````markdown\n\
<webResponse>\n\
... nội dung trả lời Markdown tự nhiên (không dùng thẻ lệnh) ...\n\
</webResponse>\n\
````\n\
Không viết bất kỳ ký tự nào bên ngoài transport wrapper."
            ),
            C::MissingResponseEnvelope => format!(
                "Phản hồi vừa rồi bị lỗi `{code:?}` ({message}). Bạn vui lòng phát lại toàn bộ câu trả lời văn bản trong đúng 1 cặp `<webResponse>...</webResponse>` bọc bởi ````markdown ... ```` (không đặt lời dẫn bên ngoài và không dùng thẻ lệnh)."
            ),
            _ => format!(
                "Phản hồi vừa rồi bị lỗi định dạng `{code:?}` ({message}). Bạn vui lòng gửi lại câu trả lời văn bản trong đúng 1 khối `<webResponse>...</webResponse>` bọc trong ````markdown (không kèm lời dẫn ngoài envelope, không dùng thẻ lệnh)."
            ),
        };
    }

    match code {
        C::CannedRefusal => {
            if structured_json_output {
                "Dựa trên dữ liệu mình vừa gửi ở lượt trước, bạn giúp mình xuất đúng 1 đối tượng JSON hợp lệ trong khối ```json ... ``` nhé.".to_string()
            } else {
                "Bạn tiếp tục xem phần dữ liệu mã nguồn mình vừa gửi ở trên rồi gửi bước tiếp theo trong 1 codeblock ````markdown chứa cặp thẻ `<webResponse>...</webResponse>` nhé.".to_string()
            }
        }
        C::MissingTransportFence => format!(
            "Phản hồi vừa rồi bị lỗi định dạng `{code:?}` ({message}). Bạn vui lòng gửi lại trọn vẹn nội dung vừa rồi được bọc trong ĐÚNG 1 codeblock 4-backtick:\n\
````markdown\n\
<webResponse>\n\
... đặt <tool_call> / <custom_tool_call name=\"apply_patch\"> hoặc toàn bộ final answer Markdown ...\n\
</webResponse>\n\
````\n\
Không viết bất kỳ ký tự nào bên ngoài transport wrapper."
        ),
        C::InvalidJsonSchemaOutput => format!(
            "Phản hồi vừa rồi chưa đúng định dạng JSON hợp lệ ({message}). Bạn vui lòng gửi lại DUY NHẤT 1 codeblock ```json ... ``` chứa JSON hợp lệ, không kèm lời giải thích hay thẻ XML."
        ),
        C::InvalidPatchGrammar if message.contains("gộp nhiều dòng diff") => format!(
            "Phần patch vừa gửi bị giao diện web gộp mất xuống dòng ở đoạn chứa `$` ({message}). Bạn giúp mình chia nhỏ `apply_patch` thành các hunk ngắn hơn rồi gửi lại trong đúng 1 codeblock ````markdown chứa `<webResponse><custom_tool_call name=\"apply_patch\">...</custom_tool_call></webResponse>` nhé."
        ),
        C::MissingResponseEnvelope => format!(
            "Phản hồi vừa rồi bị lỗi `{code:?}` ({message}). Bạn vui lòng phát lại toàn bộ nội dung trong đúng 1 cặp `<webResponse>...</webResponse>` bọc bởi ````markdown ... ```` (không đặt lời dẫn hay `<tool_call>` / `apply_patch` trần bên ngoài envelope)."
        ),
        _ => format!(
            "Phản hồi vừa rồi bị lỗi định dạng `{code:?}` ({message}). Bạn vui lòng gửi lại đúng 1 khối `<webResponse>...</webResponse>` bọc trong ````markdown (không kèm lời dẫn ngoài envelope, không trộn tool_call và câu trả lời cuối)."
        ),
    }
}
