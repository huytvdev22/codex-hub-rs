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
        "- Khi cần chạy lệnh shell cục bộ, gửi `[[CALL]]{\"name\":\"exec_command\",\"arguments\":{\"cmd\":\"...\"}}[[/CALL]]` (dùng đúng tên `exec_command` và tham số `cmd`, KHÔNG dùng `shell_command`)."
    };

    format!(
        "Lưu ý:\n\
Mình dùng một script cầu nối cục bộ để thực thi các khối lệnh bạn gửi. Khi cần đọc, kiểm tra mã nguồn, chạy lệnh hoặc sửa file, hãy gửi ngay khối `[[CALL]]` hoặc `[[PATCH]]` đúng định dạng bên dưới để script chạy và gửi lại kết quả cho bạn (không giới hạn số lượt). Đừng yêu cầu mình tải file lên hoặc tự chạy lệnh, và đừng nói rằng bạn không truy cập được máy: hãy dùng cầu nối theo giao thức này.\n\
\n\
Mọi câu trả lời (cả lúc gọi công cụ lẫn lúc trả lời cuối) **BẮT BUỘC** bọc trọn trong ĐÚNG 1 codeblock 4-backtick ````markdown ... ```` (để giao diện web giữ nguyên raw Markdown, link tương đối và không tự render thành HTML/widget), bên trong có đúng 1 cặp `[[RESP]]` và `[[/RESP]]` trên dòng riêng. Không viết bất kỳ ký tự nào bên ngoài codeblock 4-backtick này. Khi đủ thông tin thì viết câu trả lời Markdown trong `[[RESP]]` (nhắc tới file/dòng code thì gắn link tương đối như [app.ts — dòng 25](src/app.ts#L25)).\n\
- Chỉ đặt các khối `[[CALL]]` (có thể gửi song song khi chỉ đọc/kiểm tra) hoặc `[[PATCH]]` bên trong `[[RESP]]...[[/RESP]]`. Không viết báo cáo từng phần hay thẻ `<thought>`/`<thinking>` ở lượt gửi lệnh; chỉ viết báo cáo đầy đủ ở lượt trả lời cuối cùng.\n\
- Với tác vụ nhiều bước, bạn có thể đặt 1 khối `[[STEP]]...[[/STEP]]` siêu ngắn (bắt buộc đóng bằng `[[/STEP]]` ngay trước `[[CALL]]`/`[[PATCH]]`; tối đa 4 dòng gạch đầu dòng: `Mục tiêu`, `Tiến độ`, `Bước trước`, `Bước này`; mỗi ý <= 1 dòng ngắn) để giữ mạch khi chạy dài; script sẽ tự ẩn khối này khỏi khung chat.\n\
{tool_name_hint}\n\
- Mẫu gọi công cụ JSON:\n\
  ````markdown\n\
  [[RESP]]\n\
  [[CALL]]{{\"name\":\"exec_command\",\"arguments\":{{\"cmd\":\"...\"}}}}[[/CALL]]\n\
  [[/RESP]]\n\
  ````\n\
- Khi tạo/sửa file: luôn dùng `[[PATCH]]...[[/PATCH]]` (tương ứng công cụ `apply_patch`, mỗi lượt ĐÚNG 1 file, không dùng shell `cat`/`echo`/heredoc để ghi file; gộp chỗ sửa gần nhau vào 1 hunk `@@` khớp 100% thụt lề gốc; file mới dùng `*** Add File:` kèm dấu `+` ở từng dòng):\n\
  ````markdown\n\
  [[RESP]]\n\
  [[PATCH]]\n\
  *** Begin Patch\n\
  *** Update File: path/to/file.ext\n\
  @@ context_anchor @@\n\
   dòng giữ nguyên\n\
  -dòng xóa\n\
  +dòng thêm\n\
  *** End Patch\n\
  [[/PATCH]]\n\
  [[/RESP]]\n\
  ````\n\
- Khi khảo sát mã nguồn: bỏ qua thư mục nặng (`node_modules`, `.git`, `dist`, `build`, `target`).{windows_hint}"
    )
}

/// Chỉ dẫn ngắn gọn nhắc lại cầu nối khi hội thoại dài (Adaptive Re-Anchor #223).
pub fn build_bridge_refresh_card() -> &'static str {
    "Nhắc nhẹ: Cầu nối cục bộ vẫn đang bật sẵn (không giới hạn số lượt). Bạn cứ bọc toàn bộ phản hồi trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa đúng 1 cặp `[[RESP]]`...`[[/RESP]]` trên dòng riêng và gửi `[[CALL]]` / `[[PATCH]]` nếu cần thao tác thêm."
}

/// Bootstrap giao thức chỉ dành cho MCP/function tool (không có `apply_patch` hay shell cục bộ).
pub fn build_mcp_only_tool_protocol() -> String {
    "Lưu ý:\n\
Mình dùng một cầu nối cục bộ để chạy giúp các công cụ MCP đã liệt kê trong mục `[CÔNG CỤ KHẢ DỤNG]`. Khi cần dùng công cụ, bạn hãy gửi `[[CALL]]{\"name\":\"<tên-tool-đúng-trong-danh-sách>\",\"arguments\":{...}}[[/CALL]]` đúng tên và tham số đã khai báo để mình chạy rồi gửi lại kết quả cho bạn.\n\
\n\
Phiên này không có công cụ chạy shell hay sửa file cục bộ — chỉ gọi đúng các công cụ MCP trong danh sách (nếu người dùng yêu cầu thao tác ngoài phạm vi MCP thì trả lời thẳng bằng tiếng Việt tự nhiên và gợi ý ngắn gọn). Mọi câu trả lời **BẮT BUỘC** bọc trọn trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa đúng 1 cặp `[[RESP]]` và `[[/RESP]]` trên dòng riêng (chỉ dùng Markdown chuẩn GFM — KHÔNG dùng thẻ JSX/MDX tùy biến kiểu `<Steps>`, `<Step>`, `<Callout>`, `<Tabs>`):\n\
````markdown\n\
[[RESP]]\n\
Nội dung trả lời Markdown hoặc các khối [[CALL]]{\"name\":\"...\",\"arguments\":{...}}[[/CALL]].\n\
[[/RESP]]\n\
````\n\
Không viết thêm ký tự nào bên ngoài codeblock bọc này."
        .to_string()
}

/// Thẻ nhắc ngắn khi hội thoại chỉ có MCP tool kéo dài (Adaptive Re-Anchor).
pub fn build_mcp_bridge_refresh_card() -> &'static str {
    "Nhắc nhẹ: Cầu nối MCP vẫn đang bật sẵn. Bạn cứ bọc toàn bộ phản hồi trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa đúng 1 cặp `[[RESP]]`...`[[/RESP]]` trên dòng riêng và chỉ gọi đúng tên công cụ MCP trong danh sách nếu cần thêm dữ liệu."
}

/// Nhắc ngắn sau khi gửi `[[RESULT]]` cho luồng chỉ có MCP tool.
pub const MCP_TOOL_REMINDER_PROMPT: &str = "Kết quả chạy công cụ MCP lượt trước. Tiếp tục gọi công cụ MCP (chỉ dùng tên trong danh sách) hoặc tổng kết câu trả lời Markdown tự nhiên bằng tiếng Việt nếu đã đủ thông tin.";

/// Bootstrap giao thức trò chuyện văn bản thuần (KHÔNG có tool executor — dùng cho Assistant/Telegram).
/// Tuyệt đối không nhắc tới `[[CALL]]`, `exec_command` hay `apply_patch` để tránh model tự bịa lệnh.
pub fn build_text_only_chat_protocol() -> String {
    "Lưu ý:\n\
Phiên trò chuyện này chỉ hỗ trợ trả lời văn bản trực tiếp (hiện chưa gắn công cụ thực thi lệnh cục bộ trên máy). Bạn cứ trả lời tự nhiên bằng tiếng Việt theo đúng thông tin môi trường được cung cấp (nếu có), đừng xuất thẻ lệnh hay cố chạy shell. Nếu mình nhờ thao tác trực tiếp trên máy (ví dụ chụp ảnh màn hình, chạy lệnh, đọc file), bạn cứ nói thẳng là phiên chat này chưa thực thi được và gợi ý cách tự làm ngắn gọn phù hợp hệ điều hành của mình nếu hữu ích.\n\
\n\
Mọi câu trả lời **BẮT BUỘC** bọc trọn trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa đúng 1 cặp `[[RESP]]` và `[[/RESP]]` trên dòng riêng (chỉ dùng Markdown chuẩn GFM — KHÔNG dùng thẻ JSX/MDX tùy biến kiểu `<Steps>`, `<Step>`, `<Callout>`, `<Tabs>`):\n\
````markdown\n\
[[RESP]]\n\
Nội dung trả lời Markdown tự nhiên của bạn ở đây.\n\
[[/RESP]]\n\
````\n\
Không viết thêm ký tự nào bên ngoài codeblock bọc này."
        .to_string()
}

/// Thẻ nhắc định dạng nhẹ khi hội thoại văn bản thuần kéo dài.
pub fn build_text_only_bridge_refresh_card() -> &'static str {
    "Nhắc nhẹ: Phiên này chỉ trò chuyện văn bản trực tiếp (chưa có công cụ chạy lệnh cục bộ). Bạn cứ bọc toàn bộ câu trả lời trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa đúng 1 cặp `[[RESP]]`...`[[/RESP]]` trên dòng riêng nhé."
}

/// Nhắc ngắn sau khi gửi `[[RESULT]]`.
pub const TOOL_REMINDER_PROMPT: &str = "Kết quả chạy lệnh lượt trước (mã thoát `0` hoặc output trống = thành công). Tiếp tục gọi lệnh (sửa file mỗi lượt 1 file) hoặc tổng kết Markdown (kèm link [tên_file](đường_dẫn)) nếu đã xong.";

/// Neo ngắn giữ định dạng đầu ra.
pub const SHORT_OUTPUT_FORMAT_ANCHOR: &str =
    "Trả lời trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa đúng 1 cặp `[[RESP]]`...`[[/RESP]]` trên dòng riêng (không viết gì ngoài codeblock).";

/// Neo ngắn giữ định dạng đầu ra cho chế độ trò chuyện văn bản thuần.
pub const TEXT_ONLY_OUTPUT_FORMAT_ANCHOR: &str =
    "Trả lời tự nhiên trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa đúng 1 cặp `[[RESP]]`...`[[/RESP]]` trên dòng riêng (phiên chat văn bản, không dùng thẻ lệnh).";

/// Chỉ dẫn chế độ Plan Mode.
pub const PLAN_MODE_PROMPT: &str = "[MÌNH ĐANG BẬT CHẾ ĐỘ LẬP KẾ HOẠCH - PLAN MODE]\n\
Bạn ơi, với yêu cầu này mình muốn cùng bạn khảo sát kỹ và lên kế hoạch trước chứ chưa sửa code vội nhé:\n\
- Tuyệt đối chưa gọi `apply_patch` hoặc chạy lệnh thay đổi trạng thái file.\n\
- Thoải mái gửi `[[CALL]]` đọc/tìm kiếm file để nắm cấu trúc dự án.\n\
- Khi đã đủ thông tin, bọc kế hoạch trong `<proposed_plan>...</proposed_plan>` bằng tiếng Việt.";

/// Chỉ dẫn bắt đầu triển khai sau khi kế hoạch được duyệt.
pub const IMPLEMENT_PLAN_PROMPT: &str = "[KẾ HOẠCH ĐÃ ĐƯỢC DUYỆT - BẮT TAY VÀO LÀM THÔI!]\n\
Mình duyệt kế hoạch rồi nhé. Bạn xuất thẳng `[[PATCH]]...[[/PATCH]]` (mỗi lượt ĐÚNG 1 file) cho bước đầu tiên để script chạy hộ, sau đó kiểm tra build/test trước khi chốt xong.";

/// Lời nhắc khi đang tiếp tục các bước kế tiếp của kế hoạch đã được duyệt.
pub const IMPLEMENT_PLAN_CONTINUATION_PROMPT: &str = "Kết quả bước vừa rồi đã đính kèm bên dưới (mã thoát `0` hoặc output trống = thành công). Bạn cập nhật ngắn `[[STEP]]...[[/STEP]]` (Mục tiêu / Tiến độ / Bước trước / Bước này) rồi tiếp tục bước kế tiếp của kế hoạch (mỗi lượt tối đa 1 file qua `[[PATCH]]`, hoặc chạy check bằng `exec_command`), xong hết thì tổng kết kèm link [tên_file](đường_dẫn).";

/// Lời nhắc khi đang khảo sát mã nguồn trong Plan Mode (nhận kết quả tool).
pub const PLAN_SURVEY_CONTINUATION_PROMPT: &str = "[KẾT QUẢ KHẢO SÁT MÃ NGUỒN - PLAN MODE]\n\
Mình gửi bạn kết quả đọc file / khảo sát lệnh trên máy bên dưới nhé.\n\
Lưu ý là tụi mình vẫn đang ở CHẾ ĐỘ LẬP KẾ HOẠCH (PLAN MODE) nên chưa sửa code (chưa dùng `apply_patch`).\n\
- Nếu cần khảo sát tiếp: chủ động dùng các công cụ đọc/tìm kiếm đang có.\n\
- Nếu đã đủ thông tin: xuất kế hoạch hoàn chỉnh bọc trong `<proposed_plan>...</proposed_plan>` và đặt trọn trong `[[RESP]]...[[/RESP]]` bằng tiếng Việt để mình duyệt nhé.";

/// Lời nhắc khi người dùng vừa trả lời wizard khảo sát trong Plan Mode.
pub const PLAN_USER_INPUT_ANSWER_PROMPT: &str =
    "MÌNH ĐÃ CHỌN XONG CÁC PHƯƠNG ÁN - BẮT ĐẦU XUẤT BẢN KẾ HOẠCH\n\
Cảm ơn bạn đã hỏi ý kiến! Dưới đây là các lựa chọn cụ thể của mình:";

/// Lời nhắc khi người dùng trả lời câu hỏi trong Default Mode.
pub const USER_INPUT_ANSWER_PROMPT: &str = "CÂU TRẢ LỜI CỦA MÌNH CHO CÂU HỎI CỦA BẠN\n\
Mình gửi bạn các câu trả lời / phương án mình đã chọn:";

/// Lời nhắc định dạng chốt cho Plan Mode.
pub const SHORT_OUTPUT_FORMAT_PLAN_ANCHOR: &str = "Format Plan Mode: bọc toàn bộ trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa đúng 1 cặp `[[RESP]]`...`[[/RESP]]` trên dòng riêng (khảo sát thì đặt `[[CALL]]`, chốt kế hoạch thì đặt `<proposed_plan>...</proposed_plan>`, chưa sửa file).";

/// Lời nhắc khi có hình ảnh đính kèm trong lượt hội thoại.
pub const WEB_IMAGE_ATTACHMENT_HINT: &str = "[HÌNH ẢNH ĐÍNH KÈM]\n\
Tin nhắn này có đính kèm hình ảnh thực tế trong khung chat.\n\
Bạn quan sát trực tiếp hình ảnh đính kèm để phân tích giao diện, mã nguồn, biểu đồ hoặc lỗi giúp mình nhé.";

/// Lời nhắc định dạng chốt cho Structured JSON Output.
pub const STRUCTURED_JSON_OUTPUT_ANCHOR: &str =
    "Chỉ trả về DUY NHẤT 1 codeblock ```json ... ``` hợp lệ theo schema, không kèm lời giải thích hay thẻ XML.";

/// Giao thức gọn nhẹ cho lượt `json_schema` / `json_object` (không bơm bridge tool protocol).
pub fn build_structured_json_output_protocol(
    schema_name: Option<&str>,
    properties: &[String],
) -> String {
    let label = schema_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("JSON");
    let props_hint = if properties.is_empty() {
        String::new()
    } else {
        format!(" Các khóa chính: {}.", properties.join(", "))
    };
    format!(
        "Bạn giúp mình trả lời yêu cầu bên dưới bằng ĐÚNG 1 đối tượng JSON hợp lệ theo schema \"{label}\".{props_hint} Đặt JSON trong codeblock ```json ... ``` và không viết thêm nội dung ngoài codeblock."
    )
}

/// Dòng chỉ dẫn ngắn khi lịch sử trao đổi cũ được đính kèm thành file `.txt`.
pub fn build_history_attachment_pointer(
    file_name: &str,
    char_count: usize,
    turns_count: usize,
) -> String {
    format!("[LỊCH SỬ ĐÍNH KÈM]: Toàn bộ {turns_count} lượt trao đổi trước đó ({char_count} ký tự) đã được đính kèm trong file `{file_name}` để tránh bị cắt. Bạn chỉ tham khảo file khi cần chi tiết cũ, không chạy lại các lệnh/bước đã xong trước đó nhé.")
}

/// Lời báo khi công cụ hoặc câu lệnh trên máy trả lỗi / exit code khác 0.
pub const TOOL_ERROR_FEEDBACK_PROMPT: &str = "Kết quả chạy trên máy mình ở bên dưới có lệnh báo lỗi hoặc trả mã thoát khác 0 nhé. Bạn kiểm tra chi tiết (phân biệt lỗi thật với trường hợp lệnh tìm kiếm không có kết quả khớp), rồi chủ động gọi `[[CALL]]` xử lý hoặc đi tiếp bước kế tiếp luôn nha!";

/// Gợi ý phục hồi chuyên biệt khi `apply_patch` lệch dòng ngữ cảnh trên đĩa.
pub fn build_apply_patch_error_recovery_hint(
    is_windows_shell: bool,
    has_read_file_tool: bool,
) -> String {
    let read_cmd = if is_windows_shell {
        "`exec_command` với `Get-Content -Encoding UTF8 -LiteralPath ...` kèm đánh số dòng"
    } else {
        "`exec_command` với `nl -ba <file>` hoặc `sed -n 'a,bp' <file>`"
    };
    let tool_hint = if has_read_file_tool {
        format!("`read_file` hoặc {read_cmd}")
    } else {
        read_cmd.to_string()
    };
    format!(
        "[LỖI ĐỐI CHIẾU apply_patch]: Patch vừa bị từ chối vì dòng ngữ cảnh (expected lines, số dòng trống, thụt lề hoặc ký tự đặc biệt) không khớp nội dung file thật trên đĩa.\n\
- Bạn giúp mình đừng gửi lại nguyên patch cũ hay đoán lại dòng ngữ cảnh nhé.\n\
- Nhờ bạn đọc lại chính xác vùng cần sửa trong file thật (dùng {tool_hint}) để đối chiếu đúng từng ký tự/dòng trống, hoặc thu nhỏ phạm vi hunk trước khi gọi lại `apply_patch`."
    )
}

/// Gợi ý động khi lệnh bị sandbox chặn ở chế độ hỏi người dùng duyệt.
pub const SANDBOX_ESCALATION_HINT: &str = "Mình thấy lệnh vừa rồi có vẻ bị sandbox trên máy chặn quyền hoặc mạng rồi. Nếu lệnh đó cần thiết để làm tiếp, bạn gọi lại `exec_command` kèm `\"sandbox_permissions\": \"require_escalated\"` và `\"justification\": \"<câu hỏi ngắn xin phép mình>\"` để app trên máy mình bật nút cho mình duyệt nha.";

/// Gợi ý động khi lệnh bị sandbox chặn ở chế độ `auto_review`.
pub const SANDBOX_AUTO_REVIEW_ESCALATION_HINT: &str = "Mình thấy lệnh vừa rồi có vẻ bị sandbox trên máy chặn quyền hoặc mạng rồi. Nếu lệnh đó cần thiết để làm tiếp, bạn gọi lại `exec_command` kèm `\"sandbox_permissions\": \"require_escalated\"` và `\"justification\": \"<câu hỏi ngắn xin phép mình>\"` để hệ thống tự duyệt hoặc bật hỏi mình nha.";

/// Gợi ý động khi lệnh bị sandbox chặn ở chế độ granular có tool `request_permissions`.
pub const SANDBOX_REQUEST_PERMISSIONS_HINT: &str = "Mình thấy lệnh vừa rồi bị sandbox chặn quyền/mạng, mà phiên này tắt xin quyền trực tiếp trên `exec_command`. Bạn gọi tool `request_permissions` để xin đúng quyền mạng hoặc thư mục cần thiết trước rồi hãy chạy lại lệnh nhé.";

/// Gợi ý động khi lệnh bị sandbox chặn nhưng phiên khóa xin quyền (`never` / `granular_blocked`).
pub const SANDBOX_BLOCKED_NO_ESCALATION_HINT: &str = "Lệnh vừa rồi bị sandbox chặn và phiên này đang khóa hộp thoại xin quyền, nên bạn đừng truyền `sandbox_permissions` (sẽ bị từ chối lệnh). Hãy thử cách làm trong phạm vi thư mục dự án hoặc báo lại giới hạn này để mình tự xử lý nhé.";

/// Gợi ý động khi lệnh bị từ chối duyệt bởi user hoặc `auto_review`.
pub const APPROVAL_REJECTED_HINT: &str = "Lệnh vừa rồi không được duyệt rồi, bạn đừng tự chạy lại y hệt nhé — hãy thử phương án an toàn hơn hoặc nhắn giải thích ngắn để mình xem và tự quyết nha.";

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
                    "Bạn tiếp tục trả lời yêu cầu mình vừa gửi ở trên bằng tiếng Việt tự nhiên trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa cặp thẻ `[[RESP]]`...`[[/RESP]]` nhé (phiên này chỉ trò chuyện văn bản, không dùng thẻ lệnh).".to_string()
                }
            }
            C::MissingTransportFence => format!(
                "Phản hồi vừa rồi bị lỗi định dạng `{code:?}` ({message}). Bạn vui lòng gửi lại trọn vẹn câu trả lời văn bản vừa rồi bọc trong ĐÚNG 1 codeblock 4-backtick:\n\
````markdown\n\
[[RESP]]\n\
... nội dung trả lời Markdown tự nhiên (không dùng thẻ lệnh) ...\n\
[[/RESP]]\n\
````\n\
Không viết bất kỳ ký tự nào bên ngoài codeblock bọc này."
            ),
            C::MissingResponseEnvelope => format!(
                "Phản hồi vừa rồi bị lỗi `{code:?}` ({message}). Bạn vui lòng phát lại toàn bộ câu trả lời văn bản trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa đúng 1 cặp `[[RESP]]`...`[[/RESP]]` (không đặt lời dẫn bên ngoài và không dùng thẻ lệnh)."
            ),
            _ => format!(
                "Phản hồi vừa rồi bị lỗi định dạng `{code:?}` ({message}). Bạn vui lòng gửi lại câu trả lời văn bản trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa đúng 1 cặp `[[RESP]]`...`[[/RESP]]` (không kèm lời dẫn ngoài codeblock, không dùng thẻ lệnh)."
            ),
        };
    }

    match code {
        C::CannedRefusal => {
            if structured_json_output {
                "Dựa trên dữ liệu mình vừa gửi ở lượt trước, bạn giúp mình xuất đúng 1 đối tượng JSON hợp lệ trong khối ```json ... ``` nhé.".to_string()
            } else {
                "Bạn tiếp tục xem phần dữ liệu mã nguồn mình vừa gửi ở trên rồi gửi bước tiếp theo trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa cặp thẻ `[[RESP]]`...`[[/RESP]]` nhé.".to_string()
            }
        }
        C::MissingTransportFence => format!(
            "Phản hồi vừa rồi bị lỗi định dạng `{code:?}` ({message}). Bạn vui lòng gửi lại trọn vẹn nội dung vừa rồi bọc trong ĐÚNG 1 codeblock 4-backtick:\n\
````markdown\n\
[[RESP]]\n\
... đặt [[CALL]] / [[PATCH]] hoặc toàn bộ final answer Markdown ...\n\
[[/RESP]]\n\
````\n\
Không viết bất kỳ ký tự nào bên ngoài codeblock bọc này."
        ),
        C::InvalidJsonSchemaOutput => format!(
            "Phản hồi vừa rồi chưa đúng định dạng JSON hợp lệ ({message}). Bạn vui lòng gửi lại DUY NHẤT 1 codeblock ```json ... ``` chứa JSON hợp lệ, không kèm lời giải thích hay thẻ XML."
        ),
        C::InvalidPatchGrammar if message.contains("gộp nhiều dòng diff") => format!(
            "Phần patch vừa gửi bị giao diện web gộp mất xuống dòng ở đoạn chứa `$` ({message}). Bạn giúp mình chia nhỏ `apply_patch` thành các hunk ngắn hơn rồi gửi lại trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa `[[RESP]]` và `[[PATCH]]...[[/PATCH]]` nhé."
        ),
        C::MissingResponseEnvelope => format!(
            "Phản hồi vừa rồi bị lỗi `{code:?}` ({message}). Bạn vui lòng phát lại toàn bộ nội dung trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa đúng 1 cặp `[[RESP]]`...`[[/RESP]]` (không đặt lời dẫn hay `[[CALL]]` / `[[PATCH]]` trần bên ngoài envelope)."
        ),
        _ => format!(
            "Phản hồi vừa rồi bị lỗi định dạng `{code:?}` ({message}). Bạn vui lòng gửi lại trong ĐÚNG 1 codeblock 4-backtick ````markdown chứa đúng 1 cặp `[[RESP]]`...`[[/RESP]]` (không kèm lời dẫn ngoài envelope, không trộn `[[CALL]]` và câu trả lời cuối)."
        ),
    }
}
