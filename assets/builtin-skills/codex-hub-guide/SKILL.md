---
name: codex-hub-guide
description: Bản đồ tự nhận thức & điều khiển chính Codex Hub (hub_help, hub_control, giao diện, MCP, skills, cấu hình).
---

# Codex Hub Guide — Tự nhận thức & Điều khiển

Dùng skill này khi người dùng hỏi về trạng thái, cách hoạt động, cấu hình của chính **Codex Hub** — hoặc yêu cầu bạn **tự thực hiện thao tác trên app** (đổi Dark/Light mode, đổi màu nhấn, kiểm tra/bật/tắt MCP, kiểm tra/bật/tắt skill, đổi model mặc định, xem profile).

## Hai công cụ tự thân (`hub_self`, chạy in-process)
1. **`hub_help(topic)`** — tra cứu hướng dẫn + snapshot runtime thật + mẫu `[[CALL]]` theo chủ đề:
   - `overview` (mặc định) · `protocol` · `appearance` · `notifications` · `agents` · `mcp` · `skills` · `settings` · `automation` · `troubleshooting`.
2. **`hub_control(action, ...)`** — xem và điều khiển trực tiếp Codex Hub:
   - Đọc trạng thái: `get_status`, `get_stt_status`, `get_tts_status`, `list_agents`, `list_mcp`, `list_skills`, `list_profiles`.
   - Điều khiển (cần phiên ghi): `set_appearance`, `set_notifications`, `set_stt_config`, `set_tts_config`, `update_settings`, `toggle_mcp`, `set_mcp_policy`, `test_mcp`, `toggle_skill`, `upsert_agent`, `delete_agent`.

## Giá trị giao diện hợp lệ (`set_appearance`)
- `themeMode`: `light` | `dark` | `system` (hỗ trợ tiếng Việt: `sáng`, `tối`, `hệ thống`).
- `accent`: `emerald` | `blue` | `indigo` | `rose` | `amber` | `graphite`.
- `surface`: `default` | `slate` | `warm`.
- `font`: `system` | `sans` | `mono`.
- `fontScale`: `compact` | `default` | `comfortable`.
- `language`: `vi` | `en` · `sidebarOpen`: `true`/`false` · `sidebarWidth`: `240..420` · `reset`: `true`.
*(Thay đổi giao diện được lưu vào `~/.codex-hub/config.json` và đồng bộ realtime qua SSE lên cửa sổ Desktop.)*

## Thông báo Desktop (`set_notifications`)
- Cấu hình lưu trong `config.json` mục `notifications` (chỉnh trực tiếp tại **`Settings → Thông báo`** theo bố cục tối giản):
  - `completionMode`: `unfocused` *(mặc định — chỉ khi mất focus hoặc ẩn xuống Tray)* | `always` | `never`.
  - `onErrorOrAlert`: `true`/`false` (báo lỗi, gián đoạn hoặc cảnh báo tài khoản; tự cooldown 15 phút).
  - `onCronComplete`: `true`/`false` (báo lịch chạy tự động hoàn tất/lỗi).
  - `unreadBadge`: `true`/`false` (chấm chưa đọc trên sidebar Chat & số chưa đọc trên Dock/Taskbar).
  - `sound`: `default` | `none`.
- Thông báo hệ điều hành bắn trực tiếp từ tầng Rust (`src-tauri`) nên vẫn hoạt động khi đóng cửa sổ xuống Tray; tự bỏ qua lượt bấm Stop và nguồn Telegram.

## Đội ngũ Chuyên gia (`Specialist Agents`) & Bộ nhớ 2 tầng
- Cấu hình đội ngũ lưu tại `~/.codex-hub/agents.json` (mặc định khởi tạo duy nhất 1 chuyên gia `default` / `@default` dùng chung `~/.codex-hub/memory/`), quản lý tại menu riêng **`Chuyên gia`** trên thanh Icon Rail trái (`Chat`, `Chuyên gia`, `Lịch chạy`, `Giám sát`, `Settings`) — gồm 3 tab **`Skills & MCP`** (danh sách chọn lọc 2 cột trực tiếp), **`Hồ sơ & Hành vi`** và **`Bộ nhớ riêng`** (còn `Lịch chạy` là màn hình độc lập).
- **Tạo/sửa/xóa chuyên gia qua `hub_control` (`upsert_agent`, `delete_agent`):** luôn tra `list_skills` và `list_mcp` trước để dùng đúng tên thật (không đoán tên). Chỉ tạo/sửa/xóa khi người dùng yêu cầu hoặc cho vai trò lặp lại rõ ràng — **không** tự ý đẻ chuyên gia mới cho tác vụ làm 1 lần. Không tự đổi `isDefault`/`telegramDefault` hay xóa chuyên gia khi người dùng không yêu cầu đích danh. Thao tác này bị chặn trong Cron, tác vụ nền hoặc phiên con ủy quyền, giới hạn 20 chuyên gia và không vượt quyền `allowExec` của phiên hiện tại.
- **Bộ nhớ 2 tầng chống ô nhiễm ngữ cảnh:** mọi chuyên gia đều đọc `~/.codex-hub/memory/profile.md` chung, nhưng chỉ đọc & ghi `playbook.md` + `notes.md` riêng trong `~/.codex-hub/agents/<agent_id>/memory/` (chuyên gia có `useRootMemory: true` giữ thư mục `memory/` gốc để bảo toàn dữ liệu cũ).
- **Cô lập đồ nghề & Giao việc chéo:** mỗi chuyên gia có thể giới hạn Skills/MCP riêng, gắn mặc định cho từng Project hoặc từng lịch Cron, gọi nhanh bằng `@handle` ở đầu câu chat, lệnh `/use <handle>` trên Telegram, hoặc nhờ đồng nghiệp qua `ask_agent(agent, task, background?)` (mặc định đồng bộ; đặt `background: true` để chạy nền không chặn luồng chính và tự gom **Fan-in** về đúng thread cha khi xong; vẫn giữ mạch tab Temporary theo phiên).

## Kiến trúc MCP & Skills cần nhớ
- **3 System MCP (in-process bằng Rust):** `hub_media` (tạo ảnh Gemini Image, TTS AI Studio & **gỡ băng STT offline `media_transcribe_audio`** bằng `tinyasr` hỗ trợ xuất `.srt`/`.vtt` và gióng kịch bản gốc `reference_script`/`script_path`; ngoài ra hệ thống hỗ trợ **TTS cục bộ on-demand `VieNeu-TTS-Rust`** qua `/v1/audio/speech`, `/admin/tts/*` và `hub_control` `get_tts_status`/`set_tts_config` với tự động lọc Markdown và tự tắt sidecar khi rảnh; trong `Settings → Nhà cung cấp AI` mỗi tài khoản có công tắc bật/tắt `.ui-switch` để loại khỏi Chat/Load Balance/Failover/Tạo ảnh mà vẫn giữ phiên đăng nhập, và menu `⋯` của Gemini có **`Tắt tạo ảnh`** để bỏ qua tài khoản Free khi sinh ảnh), `hub_web` (đọc URL sang Markdown an toàn), `hub_self` (`hub_help`, `hub_control`). Không tự tắt `hub_self`.
- **Browser Engine & AI Studio:** Khi `browserEngine = "webview"`, 5 provider (Gemini, ChatGPT, Claude, Duck.ai, M365 Copilot) chạy Native WebView (`WKWebView`/`WebView2`), riêng **AI Studio** luôn thống nhất chạy **Chrome CDP** cho cả Chat, TTS, Model Discovery, Sign in và Show Browser (dùng chung 1 phiên `user-data/` duy nhất, tôn trọng `showBrowserDuringTurns`). Tiến trình Chrome `HeadlessNew` tự thu hồi nhàn rỗi theo 2 tầng TTL (`3 phút`/`1 phút lowResource` cho TTS & tiến trình rỗng; `8 phút`/`4 phút lowResource` cho Chat; bảo vệ tuyệt đối cửa sổ `Headed` và tab đang bận).
- **External MCP:** lưu tại `~/.codex/config.toml` (nằm trong Hard Denylist — **không** sửa tay bằng `exec_command`/`apply_patch`; quản lý MCP hiện có qua `hub_control` action `list_mcp` / `toggle_mcp` / `set_mcp_policy` / `test_mcp`, còn thêm MCP mới thì hướng dẫn người dùng vào `Settings → MCP Servers`). Khi kiểm tra/tích hợp một MCP server mới ở phiên đang bật `Full access`, hãy chủ động smoke-test giao thức MCP stdio (gửi thử gói JSON-RPC `initialize` + `tools/list` qua `exec_command` vào binary/script MCP đó) để xác nhận server hoạt động thật trước khi hướng dẫn người dùng thêm vào Settings.
- **Quan sát ảnh cục bộ:** dùng `view_image` (PNG/JPEG/WebP/GIF, tối đa 8 MiB) hoặc `assistant_send_photo` kèm `sendToModel: true` để nạp ảnh vào lượt `[[RESULT]]` kế tiếp (ảnh chỉ gửi đúng 1 bước, không lặp lại các bước sau).
- **Tác vụ chạy nền (`async_exec`):** hỗ trợ `purpose` (mô tả ngắn) và `notify_each` (mặc định `false`). Khi khởi chạy nhiều job trong cùng lượt, app mặc định gom lô **Fan-in** và chỉ đánh thức lại 1 lần sau khi tất cả hoàn tất (trừ khi có job lỗi/timeout), đồng thời lưu bền vững trong SQLite và khôi phục nguyên mục tiêu gốc + checklist để tổng kết trọn vẹn. Sau khi `start`, **không** poll lặp `status` để chờ trong cùng lượt mà giữ bước hiện tại ở `[>]` và kết thúc phản hồi tạm thời để hệ thống tự đánh thức khi xong.
- **Thứ tự ưu tiên 4 tầng Skills:** `~/CodexAssistant/skills/` > `~/.codex-hub/skills/` > `extra_dirs` > `~/.codex/skills/` (và `builtin-skills/` thấp nhất). **Không** sửa `~/.codex-hub/builtin-skills/` vì sẽ bị ghi đè khi cập nhật app; muốn ghi đè hãy tạo skill cùng tên trong `~/.codex-hub/skills/` bằng `skill_manage`.
- **Skill theo dự án:** tự nhận diện `.agents/skills`, `.agent/skills`, `.claude/skills` khi mở dự án trong Chat.
- **Trích dẫn & Hỏi bên lề trong Desktop Chat:** Bôi đen đoạn văn bản trong bất kỳ tin nhắn nào sẽ hiện thanh nổi **`Trích dẫn ⌘L` (`Ctrl+L`)** (multi-quote tối đa 5 đoạn, lưu `quote_ref` bền vững & bấm nhảy tới tin gốc) và **`Hỏi bên lề / Side Question ⌘E` (`Ctrl+E`)** (khung nổi bên phải chạy text-only, luôn ép chế độ tạm thời ephemeral, ưu tiên profile rảnh, hỗ trợ chọn model riêng, multi-turn, đưa vào chat chính hoặc mở thành hội thoại mới).

## Mẫu `[[CALL]]` nhanh
- Xem tổng quan runtime: `[[CALL]]{"name":"hub_help","arguments":{"topic":"overview"}}[[/CALL]]`
- Bật Dark mode + màu Xanh dương: `[[CALL]]{"name":"hub_control","arguments":{"action":"set_appearance","themeMode":"dark","accent":"blue"}}[[/CALL]]`
- Kiểm tra danh sách MCP (đã ẩn secret): `[[CALL]]{"name":"hub_control","arguments":{"action":"list_mcp"}}[[/CALL]]`
- Bật/tắt 1 MCP server: `[[CALL]]{"name":"hub_control","arguments":{"action":"toggle_mcp","name":"hub_web","enabled":true}}[[/CALL]]`
- Liệt kê skills đang có: `[[CALL]]{"name":"hub_control","arguments":{"action":"list_skills"}}[[/CALL]]`
- Bật/tắt 1 skill: `[[CALL]]{"name":"hub_control","arguments":{"action":"toggle_skill","name":"codebase-reviewer","enabled":true}}[[/CALL]]`
- Tạo chuyên gia mới: `[[CALL]]{"name":"hub_control","arguments":{"action":"upsert_agent","id":"reviewer","name":"Code Reviewer","handle":"@reviewer","icon":"shield","description":"Review code Rust","instructions":"Chỉ review kỹ và dẫn file/dòng.","allowExec":false,"enabledSkills":["codebase-reviewer"],"enabledMcps":["hub_self"]}}[[/CALL]]`

## Lệnh CLI chẩn đoán
- `codex-hub doctor` — kiểm tra sức khỏe gateway, trình duyệt và cấu hình.
- `codex-hub route status` — kiểm tra kết nối `~/.codex/config.toml` cho Codex CLI.
