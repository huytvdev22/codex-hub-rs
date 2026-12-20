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

/// Nhắc ngắn sau khi gửi `<tool_result>`.
pub const TOOL_REMINDER_PROMPT: &str = "Kết quả chạy lệnh lượt trước (mã thoát `0` hoặc output trống = thành công). Tiếp tục gọi lệnh (sửa file mỗi lượt 1 file) hoặc tổng kết Markdown (kèm link [tên_file](đường_dẫn)) nếu đã xong.";

/// Neo ngắn giữ định dạng đầu ra.
pub const SHORT_OUTPUT_FORMAT_ANCHOR: &str =
    "Trả lời trong 1 codeblock Markdown chứa đúng 1 cặp `<webResponse>...</webResponse>`.";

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
    use hub_core::WebProtocolErrorCode as C;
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
