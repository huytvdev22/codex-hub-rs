# Chặng 9 (`v1.3`) — OS Polish, Auto-Updater, i18n & Adapter Helpers

> **Ngày hoàn thành:** 2026-12-20  
> **Độ phủ toàn diện:** **85.8% → 94.6%** (`66 ✅ · 8 🟡 · 0 ❌ · 2 ⏭️` / `74` hạng mục)  
> **Lưu ý an toàn:** Toàn bộ test & smoke test chạy trên thư mục tạm, không chạm `~/.codex/config.toml`, `~/.codex-m365-copilot` hay `~/Library/LaunchAgents` thật của máy.

## 1. Vá 4 lỗi QA thực chiến từ `cua-driver`
1. **Limits parser (`blocked` / `unavailable`):** Thêm `LimitStatus::Blocked`, `LimitStatus::Unavailable` và `classify_limit_status()` (`crates/hub-browser-host/src/limits.rs`). Không còn báo giả `status: "ok"` khi Google trả *unusual traffic* / CAPTCHA (cả bản ghi mới lẫn cache cũ qua `/v1/limits`).
2. **Toast dính giữa các tab:** Quản lý timer 4s bằng `useRef` và tự động xóa toast ngay khi đổi `route` (`apps/hub-desktop/src/App.tsx`).
3. **Diagnostics `category` & Mở file trace:** Chuẩn hóa `category` mặc định (`"response"` / `"protocol"` / `"canned_refusal"`) khi ghi/đọc/lọc; thêm `POST /admin/diagnostics/{entry_id}/open-trace` kiểm tra canonical path nằm trong `logs/turn-traces/` và mở an toàn bằng lệnh OS (`open`/`xdg-open`/`cmd /C start`).
4. **Performance CPU %:** Tách rõ `processCpuPercent` (tiến trình hiện tại) và `systemCpuPercent` (toàn máy) dùng `OnceLock<Mutex<System>>` để đo delta chính xác mà không block lặp lại.

## 2. Tính năng Chặng 9 (`v1.3`)
- **Onboarding wizard** (`OnboardingModal.tsx`): chọn ngôn ngữ EN/VI, kiểm tra trình duyệt (+ tải Chrome for Testing nếu thiếu), toggle `autoStart` / `lowResource`, kết nối Codex CLI 1-click.
- **i18n EN/VI** (`src/lib/i18n.ts`): nút chuyển nhanh `VI / EN` trên titlebar và trong Settings, lưu bền vững qua `PUT /admin/ui-state`.
- **Sidebar đóng/mở & kéo giãn (`240px–420px`)**: nút toggle trên titlebar, thanh kéo `.sidebar-resizer`, nhớ trạng thái qua `config.json` + `localStorage`.
- **OS `autoStart` & CLI `service`** (`crates/hub-core/src/service.rs`, `crates/hub-cli/src/main.rs`): hỗ trợ macOS `launchd`, Linux `systemd --user`, Windows Task Scheduler (`status | install | start | restart | stop | cancel-turns`, kèm `--dry-run` / `--json`).
- **Auto-Updater GitHub Releases** (`crates/hub-core/src/updater.rs`, `polish_routes.rs`): chọn kênh `stable`/`beta`, `autoCheck`, `ignoredVersion`, repo GitHub, nút kiểm tra & bỏ qua bản mới.
  > **Ghi chú minh bạch:** Bản build hiện tại **chưa gắn Tauri updater signing key** (`signingKeyConfigured: false`), vì vậy ứng dụng chỉ kiểm tra phiên bản mới từ GitHub Releases và mở liên kết tải thủ công, chưa tự động tải/cài đặt có chữ ký.
- **Nhắc làm mới phiên 48h:** Thêm `sessionRefreshReminderAtMs` (`SESSION_REFRESH_INTERVAL_MS = 48h`), banner nhắc nhở + nút **Nhắc sau 48h** (`POST /admin/profiles/{provider}/{id}/refresh-reminder`).
- **Helper còn thiếu cho 6 Web Adapters (+ unit tests):**
  - `adapter-gemini` Image: ưu tiên bấm nút **Download full-size** (`allow_downloads_to` + bỏ qua `.crdownload` + dò MIME từ magic bytes) trước fallback `<canvas>`/`fetch`.
  - `adapter-claude`: `ClaudeEffortLevel` + `match_effort_label_word_boundary` + `select_claude_effort_level`.
  - `adapter-ai-studio`: `resolve_speaker_voice_bindings` (chuẩn hóa alias đa nhân vật) + `select_voice_in_picker_drawer`.
  - `adapter-duck-ai`: `DuckCustomizeResponsesConfig` + `detect_duck_compaction_banner` + `handle_duck_compaction_if_needed`.
  - `adapter-m365`: `M365_ATTACH_PLUS_BUTTON` + `attach_files_via_plus_menu` (EN/VI).
  - `adapter-chatgpt`: `ChatGptDocumentCache` (tránh gửi lặp tài liệu theo `conversation_id`, tối đa 128 phiên).

## 3. Checklist kiểm thử thủ công với tài khoản thật (5 adapters + Gemini Image)
Vì các bài test tự động không được phép spam tài khoản thật, hãy tự chạy các bước kiểm chứng sau khi đăng nhập từng provider:
- [ ] **Gemini Image (`gemini/main`):** Gọi `POST /v1/images/generations` hoặc `POST /v1/images/edits` — kiểm tra ảnh tải về từ nút *Download full-size* đúng kích thước gốc và MIME chuẩn (`png`/`jpeg`/`webp`).
- [ ] **ChatGPT Web (`chatgpt/main`):** Đăng nhập qua `Setup → Sign in`, chạy 2 turn liên tiếp cùng `conversation_id` kèm file đính kèm — kiểm tra file không bị upload lặp ở turn 2 và Cloudflare/auth guard hoạt động đúng.
- [ ] **Claude Web (`claude/main`):** Đăng nhập Headed, thử truyền `reasoning.effort = "high"` và `"low"` — xác nhận effort picker khớp đúng nhãn theo `word-boundary` và trích xuất Markdown/copy salvage chuẩn.
- [ ] **Google AI Studio (`ai-studio/main`):** Thử kịch bản TTS 2 nhân vật (`# Audio Profile` + `# Transcript`) qua `POST /v1beta/models/...:generateContent` và `:streamGenerateContent` — xác nhận voice picker drawer & SSE audio trả về đúng.
- [ ] **Duck.ai (`duck-ai/main`):** Gửi hội thoại dài để kiểm tra phát hiện compaction banner và nút làm mới/thu gọn chat cùng phản hồi từ `Customize`.
- [ ] **M365 Copilot (`m365-copilot/main`):** Đăng nhập Microsoft 365, gửi turn kèm tài liệu nhỏ — xác nhận plus-menu mở đúng nút tải tệp từ thiết bị và không false-positive thông báo hết quota.
