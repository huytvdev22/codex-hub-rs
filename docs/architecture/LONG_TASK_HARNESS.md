# Khung Xử Lý Tác Vụ Dài (Long-Task Resilience Harness)

> Tài liệu chuẩn hóa bộ khung kiến trúc giúp `codex-hub-rs` xử lý các tác vụ dài, nhiều bước (lên tới 40 lượt tool) mà không bị mất mục tiêu, không kẹt stream vô hạn, không đính kèm `.zip` ngoài ý muốn và luôn có thể tiếp tục từ checkpoint sau sự cố.

## 1. Mục tiêu thiết kế

Khung xử lý dựa trên **10 bất biến (`INV-01` → `INV-10`)** kết nối chặt chẽ từ lớp Web Adapter → Turn Engine → Protocol Prompt → Assistant Loop → Desktop UI.

Nguyên tắc cốt lõi:
- **Ưu tiên giữ nguyên cuộc trò chuyện web hiện tại** (tránh làm đứt mạch ngữ cảnh tự nhiên của AI).
- **`INV-07` (Context Rollover sang đoạn chat web mới) CHỈ là cơ chế dự phòng khẩn cấp (backup)** — chỉ kích hoạt sau khi cả 2 lần retry trên cùng URL đều thất bại, **không bao giờ** tự ý cắt chat lành mạnh theo số bước hay độ dài ký tự.
- **Không retry mù**: tuyệt đối không retry khi người dùng chủ động hủy (`cancelled`), hoặc gặp `SafeguardBlocked` / CAPTCHA / `google.com/sorry` / Cloudflare.

## 2. Sơ đồ luồng tổng thể (End-to-End Flow)

```mermaid
flowchart TD
    U[User Request / Resume] --> R{"Là lệnh Resume checkpoint?"}
    R -- Có --> GT["INV-08: Khôi phục active_steps + originalGoal<br/>+ git status/diff ground-truth + lastToolOutput"]
    R -- Không --> TA["INV-03: Khởi tạo trạng thái tác vụ & focus_trail"]
    GT --> LOOP
    TA --> LOOP

    LOOP["Vòng lặp Assistant (tối đa 40 bước - INV-01)"] --> P["INV-02/03/04: Biên dịch Prompt<br/>- Checklist [[STEP]] bắt buộc cho task đa phần<br/>- Ghim Task Anchor (khi step>=2 / có checklist / task lớn)<br/>- Water-fill budget tool_results <= 23.5 KB"]
    P --> ENG["Turn Engine"]
    ENG --> ADP["Web Adapter (Gemini)"]

    ADP --> IDLE{"Composer đang kẹt nút Stop?"}
    IDLE -- Có --> UNSTICK["INV-05: Bấm Stop (>=6s) -> Reload (>=10s) -> Chờ composer"]
    IDLE -- Không --> SEND["Gửi Prompt (plain text < 28 KB)"]
    UNSTICK --> SEND

    SEND --> OBS["INV-09: Dead-Stream Observer<br/>- Chỉ reset last_activity khi DOM có tiến triển<br/>- Text stall 45s / Thinking stall 150s -> bấm Stop + IdleTimeout"]
    OBS --> RES{"Kết quả lượt?"}
    RES -- OK --> PARSE["Phân tích [[RESP]] / [[STEP]] / [[CALL]] / [[PATCH]]"]
    RES -- "Lỗi tạm thời" --> RETRY["Chuyển nhánh Recovery (Mục 3)"]
    RES -- "Cancel / CAPTCHA / Safeguard" --> SAVE_CP["INV-06: Lưu checkpoint interrupted<br/>+ originalGoal + lastToolOutput + fallback checklist"]

    PARSE --> TYPE{"Loại phản hồi?"}
    TYPE -- "Tool Calls" --> EXEC["Thực thi tool cục bộ<br/>(INV-10: theo dõi consecutive_failed_batches)"]
    EXEC --> LOOP
    TYPE -- "FinalAnswer" --> GATE{"INV-08: Verification-Before-Done?<br/>Sửa code chưa build/test hoặc còn >=2 bước?"}
    GATE -- "Cần nhắc (tối đa 1 lần)" --> NUDGE["Gửi 1 lượt nhắc kiểm chứng & hoàn tất"]
    NUDGE --> LOOP
    GATE -- "Đạt" --> DONE["Lưu FinalAnswer & hoàn tất"]

    SAVE_CP --> UI["INV-06/08 UI: Reload SQLite, hiện đủ tool đã chạy<br/>+ thanh Tiếp tục làm tiếp"]
```

## 3. Sơ đồ tự phục hồi & dự phòng khẩn cấp (`INV-05` & `INV-07`)

```mermaid
flowchart TD
    ERR["Turn lỗi trong Engine"] --> CHK{"Lỗi tạm thời & không phải<br/>Cancel / CAPTCHA / Safeguard?"}
    CHK -- Không --> FAIL["Trả lỗi về Assistant để lưu checkpoint"]
    CHK -- Có --> A1{"transient_retry_attempt == 0?"}
    A1 -- Có --> R1["Retry 1 (cùng URL):<br/>Chờ 1.5s -> force_reload_next = true"]
    R1 --> RUN1["Chạy lại round_prompt"]

    A1 -- Không --> A2{"transient_retry_attempt == 1?"}
    A2 -- Có --> R2["Retry 2 (cùng URL):<br/>Nhả surface -> Chờ 3.0s -> Acquire lại cùng conv_id"]
    R2 --> RUN2["Chạy lại round_prompt"]

    A2 -- Không --> FO{"Còn profile dự phòng khớp<br/>preferred_profiles & autoSwitchProviders?"}
    FO -- Có --> SW["Ưu tiên Profile Failover:<br/>Soft-cooldown 90s trong RAM -> Reset conv + assistant_sessions<br/>Phát focus live ProfileFailover -> Hop mới (FirstHandshake + Tầng A/B)"]
    SW --> RUN_FO["Chạy lại trên profile dự phòng"]

    FO -- Không --> BKP{"BACKUP INV-07:<br/>!used_emergency_rollover && is_assistant<br/>&& active_conv_id.is_some()?"}
    BKP -- Có --> RO["Rollover khẩn cấp (chỉ 1 lần):<br/>Xoá remote conv_id + reset session snapshot<br/>Nhả & mở chat mới (existing_conversation_id: None)<br/>Chờ 1.5s -> Biên dịch lại FirstHandshake kèm ngữ cảnh cũ"]
    RO --> RUN3["Chạy lại trên chat mới"]
    BKP -- Không --> FAIL
```

## 4. Bảng 10 Bất biến (`INV-01` → `INV-10`)

| Mã | Tên bất biến | Lớp chịu trách nhiệm | Hợp đồng bắt buộc |
| --- | --- | --- | --- |
| `INV-01` | Vòng lặp động theo tiến triển | `hub-assistant` | Tách `MAX_CRON_ASSISTANT_TOOL_STEPS = 35` cho cron nền và `MAX_INTERACTIVE_SAFETY_STEPS = 250` cho chat tương tác; cuốn chiếu DOM mỗi `45` bước (`clear_remote_conversation_id`) để tab web luôn nhẹ RAM. |
| `INV-02` | Checklist bắt buộc cho tác vụ đa phần | `hub-protocol` | `assistant_templates.rs` yêu cầu AI tạo checklist GFM 3–8 mục trong `[[STEP]]` cho yêu cầu nhiều phần hoặc sửa `>= 2` file; nhắc nhẹ cập nhật tiến độ ở `ASSISTANT_TOOL_RESULT_HEADER`. |
| `INV-03` | Ghim mục tiêu gốc (`task_anchor`) | `hub-core`, `hub-protocol`, `hub-assistant` | `NormalizedCodexRequest.task_anchor` được bơm vào các phase prompt chính (`FirstHandshake`, `Conversation`, `ToolResultContinuation`, `ToolErrorFeedback`, `UserInputAnswer`) khi `step >= 2`, có `active_steps`, tác vụ phức tạp chưa lập checklist, hoặc `consecutive_failed_batches >= 3`. |
| `INV-04` | Cấp ngân sách tool result chống `.zip` | `hub-protocol` | `format_budgeted_assistant_tool_results` dùng thuật toán water-filling giới hạn tổng `tool_results <= 23_500` ký tự; giữ nguyên 100% kết quả ngắn, cắt giữa (65% đầu / 35% cuối) kết quả quá dài kèm gợi ý `start_line`/`end_line`. |
| `INV-05` | Gỡ kẹt nút Stop & retry cùng URL | `adapter-gemini`, `hub-turn-engine` | `wait_for_composer_idle` chủ động bấm Stop (`>= 6s`) rồi reload (`>= 10s`); `engine.rs` tự retry tối đa 2 lần trên cùng URL (`transient_retry_1`, `transient_retry_2`) trước khi bỏ cuộc. |
| `INV-06` | Checkpoint không mất tiến độ | `hub-assistant`, `hub-desktop` | Khi bị gián đoạn hoặc chạm trần bước, lưu `toolSummary` kèm `interrupted: true`, `originalGoal`, `lastToolOutput` và chuyển `focus_trail` thành checklist dự phòng nếu `active_steps` rỗng; UI đồng bộ lại SQLite khi `onError` thay vì xoá tiến độ. |
| `INV-07` | Profile Failover ưu tiên & Rollover dự phòng | `hub-turn-engine`, `hub-browser-host` | Sau khi hết retry cùng URL (hoặc `CannedRefusal` reload 1 lần / `ProtocolError` / `BrowserHardTimeout` / `acquire_surface` lỗi), ưu tiên failover sang profile dự phòng khớp `preferred_profiles` (soft-cooldown 90s RAM, không phạt `limits-state.json`, giữ nguyên fail-fast với `SafeguardBlocked`/Cancel/`InvalidRequest`). CHỈ fallback rollover trên cùng profile khi không còn profile dự phòng nào khác. |
| `INV-08` | Kiểm chứng trước khi xong & Resume Ground-Truth | `hub-assistant`, `hub-desktop` | Chặn `FinalAnswer` non (nhắc tối đa 1 lần) nếu có sửa code chưa chạy lệnh kiểm chứng pass hoặc còn `>= 2` bước pending; khi Resume tự nạp lại `active_steps`, `originalGoal`, `git status --short` + `git diff --stat` và `lastToolOutput`. Nút `Tiếp tục làm tiếp` hiển thị trên thanh `.chat-checkpoint-bar`. |
| `INV-09` | Phát hiện dead-stream theo tiến triển DOM | `adapter-gemini` | Không reset `last_activity` vô điều kiện khi `effective_generating || is_thinking`; chỉ cập nhật khi có tiến triển DOM thật (`thought_signature` hoặc `candidate_text`). Ngưỡng stall: text `45s`, thinking `150s` → bấm Stop & trả `BrowserIdleTimeout`. |
| `INV-10` | Cầu dao chống lặp (Stagnation Breaker) | `hub-assistant` | Theo dõi `consecutive_failed_batches` & `stagnant_edit_fail_cycles`; cảnh báo trong `task_anchor` từ 3 lô lỗi / 4 chu kỳ dậm chân tại chỗ, tự ngắt an toàn và lưu checkpoint (`interrupted: true`) khi chạm 6 lô lỗi liên tiếp hoặc 6 chu kỳ dậm chân tại chỗ. |

## 5. An toàn & Tương thích

- Mọi dữ liệu checkpoint (`originalGoal`, `lastToolOutput`, `git_ground_truth`) đều được cắt giới hạn ký tự an toàn (`<= 1200`, `<= 3200`, `<= 1600`).
- `build_tool_summary_json` giữ nguyên cấu trúc tương thích ngược khi `interrupted == false`.
- Không làm đổi hành vi state machine `apply_parsed_step_note` cho `Focus` notes giữa lượt; chỉ chuyển `focus_trail` thành checklist khi lưu checkpoint bị gián đoạn.
- Lưu trace attempt chuẩn xác trong `turn-traces`: `transient_retry_1`, `transient_retry_2`, `emergency_rollover_backup`.
