# Design System & UX Specification v2 — `Codex Hub` (`codex-hub-rs`)

> Tài liệu khóa chuẩn giao diện cho **Desktop Control Center (`apps/hub-desktop`, Tauri v2 + React 19)**, **CLI (`codex-hub`)** và **API DX**.  
> **Định hướng UI v2:** Lấy cảm hứng từ **Cherry Studio V2** — Neutral-First, Surface-Based Hierarchy, hỗ trợ đầy đủ **Light / Dark / System** cùng bộ preset màu nhấn/nền/font đồng bộ realtime, mở thẳng màn **`Chat`** khi khởi chạy.

---

## 1. Triết lý thiết kế
- **Neutral-First & Surface Hierarchy:** Dùng các lớp bề mặt trung tính (`--bg-rail` → `--bg-sidebar` → `--bg-surface` → `--bg-elevated`) và viền mảnh `1px` để tạo chiều sâu thay cho đổ bóng nặng hay gradient màu mè.
- **Tùy biến giao diện 2 chiều realtime (`localStorage` ↔ `HubConfig` ↔ SSE `ui_state_updated`):** Người dùng đổi trực tiếp trên UI hoặc nhờ Assistant gọi `hub_control(set_appearance)` đều cập nhật tức thì `0ms` lên cửa sổ Desktop.
- **Trải nghiệm Desktop bản địa:**
  - Chặn menu chuột phải kiểu web (`Reload` / `Inspect Element`) toàn app qua `DesktopContextMenu.tsx`; giữ menu OS native cho ô nhập liệu thật; mở menu Desktop gọn cho link ngoài, văn bản đang bôi đen, Terminal PTY (`Copy`/`Paste`/`Clear`), dòng tài khoản, thread, project và file tree.
  - Chặn mở trùng tiến trình (`tauri-plugin-single-instance`), khôi phục cửa sổ khi bấm icon Dock macOS (`RunEvent::Reopen`) và click trái Tray icon trên Windows/Linux.
- **Nhẹ & Phản hồi tức thì:** Giữ stack **Tauri v2 + React 19 + CSS Variables thuần**. Micro-interaction `140ms`; panel transition `240ms`.
- **Song ngữ tự nhiên (VI / EN):** Toàn bộ nhãn UI, tooltip, thông báo lỗi và CLI đều rõ nghĩa ở cả Tiếng Việt và Tiếng Anh.

---

## 2. Design Tokens v2 & Appearance Presets

Nguồn chân lý: `apps/hub-desktop/src/styles/tokens.css` và `apps/hub-desktop/src/lib/theme.ts`.

### 2.1. Theme nền mặc định (`Emerald` / `Light` & `Dark`)
| Token | Light Mode (`:root`) | Dark Mode (`:root[data-theme="dark"]`) | Mục đích |
| --- | --- | --- | --- |
| `--bg-app` | `#ffffff` | `#141414` | Nền gốc cửa sổ |
| `--bg-rail` | `#f4f4f5` | `#181818` | Icon Rail trái (`52px`) |
| `--bg-sidebar` | `#fafafa` | `#1c1c1c` | Secondary panel |
| `--bg-surface` | `#ffffff` | `#141414` | Khung nội dung chính |
| `--bg-elevated` | `#f8f8f9` | `#1e1e1e` | Card, Inputbar, Popover |
| `--bg-muted` | `#f2f2f3` | `#262626` | Control hover / segmented track |
| `--bg-code` | `#f6f6f7` | `#111111` | Nền fenced code block & inline code |
| `--text-primary` | `#171717` | `#ededed` | Văn bản chính |
| `--text-secondary` | `#525252` | `#a3a3a3` | Văn bản phụ |
| `--text-tertiary` | `#737373` | `#737373` | Metadata, placeholder |
| `--primary` | `#1a8f5a` | `#28b561` | Màu nhấn mặc định (Emerald) |
| `--border` | `#e5e5e7` | `rgb(255 255 255 / 9%)` | Viền chính `1px` |
| `--border-light` | `#efefef` | `rgb(255 255 255 / 5%)` | Viền phân cách dòng |
| `--border-heavy` | `#d4d4d8` | `rgb(255 255 255 / 16%)` | Viền nhấn (Inputbar, Popover) |

### 2.2. Appearance Presets (`data-accent`, `data-surface`, `data-font`, `data-font-scale`)
- **6 Màu nhấn (`accent`):** `emerald` (`#1a8f5a`/`#28b561`), `blue` (`#0284c7`/`#38bdf8`), `indigo` (`#4f46e5`/`#818cf8`), `rose` (`#e11d48`/`#fb7185`), `amber` (`#d97706`/`#fbbf24`), `graphite` (`#27272a`/`#e5e5e5`).
- **3 Tông nền (`surface`):** `default`, `slate` (`#f7f9fc`/`#0f141b`), `warm` (`#faf7f2`/`#181512`).
- **3 Bộ font (`font`):** `system`, `sans`, `mono`.
- **3 Cỡ chữ (`fontScale`):** `compact`, `default`, `comfortable`.

### 2.3. Quy tắc Token & Component bắt buộc
- Chỉ dùng token thật trong `tokens.css` (`--bg-elevated`, `--bg-code`, `--primary`, `--danger`) và class badge thật (`ready`, `warning`, `error`, `neutral`).
- Không dùng `<input type="checkbox">` thô — luôn dùng `.ui-switch`.
- Mọi overflow menu (`⋯`), context menu và modal render qua `createPortal(..., document.body)` (`.thread-ctx-menu`, `.ws-modal-backdrop`) kèm clamp mép viewport.
- Chip/toggle đang chọn tương thích tốt với theme đơn sắc (`graphite`): dùng dấu tích + nền `--primary-soft` + viền mảnh `1px solid color-mix(in srgb, var(--primary) 35%, var(--border))`.

---

## 3. Kiến trúc CSS 12 module (`apps/hub-desktop/src/styles/`)

```text
styles/
├── tokens.css        # Light/Dark semantic tokens & Appearance presets
├── base.css          # Reset, user-select rules, scrollbar mảnh, helper layout
├── shell.css         # Icon Rail 52px, Topbar 38px, Workspace Canvas, Toast, Modal
├── notifications.css # Chuông thông báo góc trên-phải & Popover Compact
├── components.css    # Button, Input/Select, Segmented Tabs, Badge, Switch, Table, Popover
├── chat.css        # Thread Sidebar, Message Stream, Unified Stepper, Composer, Context Menus
├── workspace.css   # Right Side Pane (Files tree, Changes diff, PTY Terminal)
├── syntax.css      # Highlight cú pháp code block (Prism)
├── pages.css       # Trang chung & layout hành chính
├── monitor.css     # Monitor (Dashboard, Usage, Performance, Diagnostics)
├── assistant.css   # Chuyên gia (AgentsPage Master-Detail), Bộ nhớ 2 tầng, Lịch chạy (CronPage) & Telegram
└── settings.css    # Settings (Master–Detail, Providers, Ecosystem, Appearance)
```

---

## 4. Kiến trúc App Shell (`38px` Topbar + `52px` Icon Rail)

```text
┌─────────────────────────────────────────────────────────────────────────────┐
│ ● ● ●   [CH] Codex Hub / Chat                              ● v1.8.28       │  <- window-topbar (38px, Overlay drag region)
├───────┬──────────────────┬───────────────────────────┬──────────────────────┤
│ Rail  │ Secondary Panel  │                           │  Right Side Pane     │
│ 52px  │ (ẩn/hiện ⌘B)     │     Chat Canvas           │  (Files / Changes /  │
│       │                  │     (max-width: 820px)    │   PTY Terminal)      │
│ Chat* │                  │                           │                      │
│ Agent │                  │                           │                      │
│ Cron  │                  │                           │                      │
│ Monit │                  │                           │                      │
│       │                  │                           │                      │
│  ◐ Th │                  │                           │                      │
│  VI   │                  │                           │                      │
│  ⚙    │                  │                           │                      │
└───────┴──────────────────┴───────────────────────────┴──────────────────────┘
```

- **Thanh đỉnh duy nhất (`.window-topbar`, `38px`):** macOS dùng `titleBarStyle: "Overlay"` + `hiddenTitle: true`; Windows/Linux dùng `decorations: false` + `WindowControls` tùy chỉnh đồng bộ Light/Dark. Bên phải (`.topbar-right`) đặt **Chuông thông báo Compact (`NotificationBell`, Calm UI — ẩn hẳn khi `0` thông báo)** ngay cạnh chỉ báo Gateway (`• v1.8.28`): icon `24×22px` kèm chấm số góc màu đỏ đồng nhất trên mọi theme (`--danger`), mở popover `312px` qua `createPortal(..., document.body)` gộp header + lọc 1 dòng (`34px`), mỗi dòng `~44px` đúng 2 dòng hỗ trợ điều hướng 1 chạm sang `Chat`, `Cron`, `Giám sát → Profiles/Tổng quan` hoặc `Cài đặt → Cập nhật/Thông báo`.
- **Icon Rail (`52px`):** 5 khu vực chính (`Chat`, `Chuyên gia`, `Lịch chạy`, `Giám sát`, `Settings`). Chấm đang chạy trên icon `Chat` / `Giám sát` (`.rail-live-dot`) và badge chưa đọc `.rail-unread-pill` luôn dùng màu đỏ (`--danger`) đồng nhất trên mọi theme. Đáy Rail có nút xoay Theme (`Dark → Light → System`) và nút đổi ngôn ngữ (`VI` / `EN`).

---

## 5. Đặc tả 5 khu vực màn hình chính

### 5.1. **Chat** *(màn mặc định, luôn giữ mounted để không mất live/SSE)*
- **Cột trái (ẩn/hiện bằng `⌘B / Ctrl+B`):** tìm kiếm FTS5, nút phễu lọc kênh nguồn (`Desktop` / `Telegram` / `Cron`) gọn cạnh ô tìm kiếm, tạo Draft Chat (`+`), **dải Pill lọc theo Chuyên gia** (`Tất cả` + từng chuyên gia kèm Vector Icon Lucide đơn sắc / monogram tự ăn theo Light/Dark theme), gom nhóm theo Project (hỗ trợ gắn Chuyên gia mặc định qua `ProjectContextMenu`) và danh sách thread hiển thị biểu tượng chuyên gia phụ trách kèm **chấm chưa đọc (`7px`, `--primary`)** khi có phản hồi mới ở nền (cùng badge đếm nhỏ trên icon `Chat` ở Icon Rail và Dock/Taskbar).
- **Luồng tin nhắn (`max-width: 820px`, lazy load `before_id`):** Assistant phẳng không khung hộp, Unified Stepper Timeline, Markdown đầy đủ (bảng cuộn ngang, copy code, mention chip `@file:L1-L2`, kéo thả tệp/tab từ Right Tab vào ô Chat để mention `@path`, **Image Lightbox** native `<dialog>` tối giản icon-button Zoom/Pan/Copy/Download kèm menu chuột phải ảnh thu nhỏ, và biểu đồ **Mermaid** lazy-load SVG tự ăn theo theme/accent/surface kèm toggle `Biểu đồ | Mã nguồn`, fallback lỗi cú pháp sạch và Lightbox native `<dialog>` Zoom/Pan + tải SVG/PNG), và **nút Loa đọc câu trả lời AI (`Volume2`)** phát streaming PCM 48 kHz từ sidecar `VieNeu-TTS-Rust` (chuyển thành pill `[■ | sóng âm | 1.0×]`, popover OS fallback + mở nhanh tab TTS khi chưa cài).
- **Composer 1 hàng:** đính kèm ảnh/tệp, **chip chọn Chuyên gia trực tiếp** (hoặc gọi chéo bằng `@handle` ở đầu câu / công cụ `ask_agent`), chọn Model & Thinking theo năng lực backend (`supported_reasoning_levels`), chế độ Temporary/Saved chat, **nút Micro Realtime (`tinyasr` offline qua `WS /admin/stt/stream`)** kèm thanh sóng âm Live Recording Strip (`mm:ss`, chuyển nhanh `VI`/`EN`, `Hủy`/`Chốt`, popover mở nhanh `Cài đặt → Giọng nói (STT)` khi chưa tải model), palette `/`, `@`, `$`, hàng đợi `Queue`/`Steer`.
- **Trích dẫn (`Quote ⌘L`) & Hỏi bên lề (`Side Question ⌘E`):**
  - Bôi đen văn bản `>= 2` ký tự trong tin nhắn Chat hiện thanh pill nổi **`Trích dẫn ⌘L | Hỏi bên lề ⌘E`** (render qua portal, tích hợp đồng bộ vào `DesktopContextMenu`).
  - **Multi-Quote (`⌘L`):** xếp tối đa 5 **Quote Pill 1 dòng** (`.chat-quote-pill` gọn kiểu `❝ Đoạn trích ngắn...`, hover hiện `.chat-quote-preview-popover` xem đầy đủ, bấm nhảy tới tin nhắn gốc, nút `×` gỡ) cùng hàng với các chip `@file`/`@thread`/`$skill` trong `.chat-chips-row`; lưu `kind = "quote_ref"` và hiển thị pill 1 dòng gọn trong bong bóng User (bấm để cuộn & highlight tin gốc).
  - **Floating Side Question Drawer (`⌘E`):** khung nổi góc trên-phải `min(400px, calc(100% - 28px))`, có badge `Tạm thời`, bộ chọn nhanh Model riêng (nhớ `localStorage`), khối quote gốc thu gọn/mở rộng, hỏi bồi multi-turn, nút Dừng riêng, và 3 hành động dưới câu trả lời (`Sao chép`, `Đưa vào chat chính`, `Mở thành hội thoại`).
- **Right Side Pane:** mặc định ẩn; gồm 3 tab **`Files`** (lazy-load cây thư mục + `FileContextMenu`; tệp `.md`/`.mdx` mặc định mở ở chế độ **`Xem trước`** qua `MarkdownView` kèm Mermaid, YAML frontmatter gọn, resolve link tương đối sang tab mới, ảnh cục bộ + Lightbox native `<dialog>`, bôi đen hỏi AI `⌘L`, và tự chuyển sang **`Mã nguồn`** khi mở từ link có `#L...`), **`Changes`** (tách biệt thay đổi bởi phiên chat vs Git repo) và **`Terminal`** (PTY thật qua `xterm.js` + WebSocket, hỗ trợ bộ gõ Tiếng Việt & menu chuột phải `Copy`/`Paste`/`Clear`).

### 5.2. **Chuyên gia (`AgentsPage`, Master–Detail 2 cột)**
- **Cột trái (`264px`):** ô tìm kiếm nhanh (lọc chuyên gia + tìm kiếm bộ nhớ FTS5), mục ghim **`Hồ sơ cá nhân (Chung)`** (`profile.md · Tầng 1`), nhóm **`ĐỘI NGŨ (N)`** kèm nút `+ Tạo mới` và thẻ chuyên gia hiển thị Vector Icon Lucide đơn sắc, `@handle`, badge `Mặc định`/`TG` và tóm tắt đồ nghề (`N skill · M MCP`).
- **Cột phải:** header sticky (`AgentIconPicker`, tên, `@handle`, đường dẫn bộ nhớ, nút **`Mở Chat`**, **`Xóa`** khi còn `> 1`, **`Lưu thay đổi`**) và 3 sub-tab ngang:
  1. **`Skills & MCP`** (mặc định 2 cột song song `Kỹ năng (Skills)` + `Máy chủ MCP`, khóa cuộn 1 tầng trên màn rộng `> 1080px`): mở thẳng danh sách chọn `.ui-switch` (tương thích `null` = toàn bộ đang bật ở Settings), badge ngân sách prompt Turn 1 (`0 skill` / `≤ 8` Gọn / `> 8` Rút gọn), thanh **Equipped Chips thu gọn tối đa 6 chip** (ưu tiên cảnh báo lên đầu, `+N nữa` / `Thu gọn`, `Bỏ chọn hết`, `Dọn N mục thiếu`), tìm kiếm + pill lọc `Đã chọn (N)` + nguồn + chọn/bỏ chọn hàng loạt, và hiển thị cả mục đang tắt ở Settings kèm cảnh báo **`Đang tắt ở Settings`** + nút `Bật`.
  2. **`Hồ sơ & Hành vi`**: bản sắc, model/effort mặc định, instructions và 4 công tắc `.ui-switch` (`allowExec`, `allowDelegate`, `isDefault`, `telegramDefault`).
  3. **`Bộ nhớ riêng`**: trình xem/sửa `preferences.md` (hoặc `playbook.md`), `notes.md`, `archive.md` + `+ Ghi nhớ nhanh` + phím tắt `⌘S`.

### 5.3. **Lịch chạy (`CronPage`, Master–Detail 2 cột)**
- **Cột trái (`296px`):** ô tìm kiếm, pill lọc `Tất cả` / `Đang bật` / `Tạm dừng`, nút `+ Tạo mới`, thẻ lịch hiển thị chấm trạng thái, **giải nghĩa thời gian Tiếng Việt tự nhiên**, icon chuyên gia và kênh giao (`Telegram` / `Desktop`).
- **Cột phải:** 1 header sticky duy nhất (switch bật/tắt trực tiếp, `Chạy ngay`, `Mở Chat`, `Xóa`, `Lưu thay đổi`), dải sức khỏe lần chạy gần nhất / lỗi, và 4 nhóm cấu hình phẳng (`Lịch biểu & Thời gian` kèm preset + giải nghĩa realtime, `Chuyên gia & Kênh giao`, `Nội dung Prompt`, và `Tiền xử lý & Quyền hạn` thu gọn được).

### 5.4. **Giám sát (`Monitor`)**
- Hợp nhất các tab **`Dashboard`** (Action Required, KPI, Live Turns, Profiles Health, sự kiện gần nhất), **`Usage`** (tách Chat/Image/TTS), **`Performance`** (`performance.jsonl`) và **`Diagnostics`** (`rp_...` raw vs extracted).

### 5.5. **Settings** *(Master–Detail)*
- **Ứng dụng:** `Chung`, `Giao diện` (6 màu nhấn, 3 nền, font, cỡ chữ), `Thông báo` *(tối giản theo chuẩn ChatGPT Desktop: 1 section `Thông báo trên máy tính`, dòng quyền OS phẳng, dropdown `Chỉ khi không tập trung` / `Luôn gửi` / `Tắt`, 3 switch lỗi / lịch Cron / chấm chưa đọc & badge, dropdown âm thanh)*, **`Giọng nói`** *(2 segmented sub-tabs: **Nhận dạng (STT)** tối giản 3 dòng `tinyasr` + gói model `Core` / `Tiếng Việt` / `Tiếng Anh` + `Thử Mic`; **Đọc phản hồi (TTS)** tối giản 3 dòng `Bật đọc phản hồi AI`, `Giọng đọc + Nghe thử`, `Tốc độ đọc` + 1 khối cài đặt on-demand `VieNeu v3-Turbo Q8 (~198 MB)` có thanh tiến độ & tự tắt khi rảnh)*, `Cá nhân hóa`.
- **AI & Tài khoản:** `Nhà cung cấp AI` (icon `FileOutput`/`FileInput` cỡ `14px` cho Xuất/Nhập `.codexprofiles`, guard chống click nhầm `Show Browser` sau login, chuột phải dòng tài khoản mở `ProfileOverflowMenu`, mục **Điều phối & Failover**), `Trợ lý & Telegram`.
- **Mở rộng:** `MCP Servers` (3 System MCP: `hub_media`, `hub_web`, **`hub_self`** + External MCP & OAuth2 PKCE + `onContextMenu` blocked), `Skills` (4 tầng ưu tiên + preview Turn 1).
- **Hệ thống:** `Gateway & Hiệu năng`, `Trình duyệt & Nâng cao`, `Tích hợp & Codex`, `Cập nhật`.

---

## 6. Chuẩn CLI UX (`codex-hub`)
- Mọi lệnh chẩn đoán/quản trị hỗ trợ cờ **`--json`** cho script và CI.
- Thông báo lỗi luôn nêu **nguyên nhân cụ thể + bước khắc phục** (không ném stack trace thô).
- Exit code `0` khi thành công/khỏe mạnh, khác `0` khi lỗi hoặc thiếu phụ thuộc.
- Hỗ trợ biến môi trường `CODEX_HUB_HOME`.

---

## 7. Chuẩn API DX (`hub-api`)
- Swagger UI trực quan tại `GET /docs` (`/swagger`).
- OpenAPI 3.0.3 schema chuẩn tại `GET /openapi.json` (`/swagger.json`).
- Định dạng lỗi đồng nhất tương thích OpenAI:
  ```json
  {
    "error": {
      "message": "Mô tả rõ nguyên nhân",
      "type": "insufficient_quota",
      "code": "quota_exhausted",
      "retryable": false
    }
  }
  ```
