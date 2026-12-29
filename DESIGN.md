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

## 3. Kiến trúc CSS 11 module (`apps/hub-desktop/src/styles/`)

```text
styles/
├── tokens.css      # Light/Dark semantic tokens & Appearance presets
├── base.css        # Reset, user-select rules, scrollbar mảnh, helper layout
├── shell.css       # Icon Rail 52px, Topbar 38px, Workspace Canvas, Toast, Modal
├── components.css  # Button, Input/Select, Segmented Tabs, Badge, Switch, Table, Popover
├── chat.css        # Thread Sidebar, Message Stream, Unified Stepper, Composer, Context Menus
├── workspace.css   # Right Side Pane (Files tree, Changes diff, PTY Terminal)
├── syntax.css      # Highlight cú pháp code block (Prism)
├── pages.css       # Trang chung & layout hành chính
├── monitor.css     # Monitor (Dashboard, Usage, Performance, Diagnostics)
├── assistant.css   # Assistant (Memory, Schedules/Cron, Telegram)
└── settings.css    # Settings (Master–Detail, Providers, Ecosystem, Appearance)
```

---

## 4. Kiến trúc App Shell (`38px` Topbar + `52px` Icon Rail)

```text
┌─────────────────────────────────────────────────────────────────────────────┐
│ ● ● ●   [CH] Codex Hub / Chat                              ● v1.8.20       │  <- window-topbar (38px, Overlay drag region)
├───────┬──────────────────┬───────────────────────────┬──────────────────────┤
│ Rail  │ Secondary Panel  │                           │  Right Side Pane     │
│ 52px  │ (ẩn/hiện ⌘B)     │     Chat Canvas           │  (Files / Changes /  │
│       │                  │     (max-width: 820px)    │   PTY Terminal)      │
│ Chat* │                  │                           │                      │
│ Monit │                  │                           │                      │
│ Asst  │                  │                           │                      │
│       │                  │                           │                      │
│  ◐ Th │                  │                           │                      │
│  VI   │                  │                           │                      │
│  ⚙    │                  │                           │                      │
└───────┴──────────────────┴───────────────────────────┴──────────────────────┘
```

- **Thanh đỉnh duy nhất (`.window-topbar`, `38px`):** macOS dùng `titleBarStyle: "Overlay"` + `hiddenTitle: true`; Windows/Linux dùng `decorations: false` + `WindowControls` tùy chỉnh đồng bộ Light/Dark.
- **Icon Rail (`52px`):** 4 khu vực chính (`Chat`, `Monitor`, `Assistant`, `Settings`). Đáy Rail có nút xoay Theme (`Dark → Light → System`) và nút đổi ngôn ngữ (`VI` / `EN`).

---

## 5. Đặc tả 4 khu vực màn hình chính

### 5.1. **Chat** *(màn mặc định, luôn giữ mounted để không mất live/SSE)*
- **Cột trái (ẩn/hiện bằng `⌘B / Ctrl+B`):** tìm kiếm FTS5, nút phễu lọc kênh nguồn (`Desktop` / `Telegram` / `Cron`) gọn cạnh ô tìm kiếm, tạo Draft Chat (`+`), **dải Pill lọc theo Chuyên gia** (`Tất cả` + từng chuyên gia kèm Vector Icon Lucide đơn sắc / monogram tự ăn theo Light/Dark theme), gom nhóm theo Project (hỗ trợ gắn Chuyên gia mặc định qua `ProjectContextMenu`) và danh sách thread hiển thị biểu tượng chuyên gia phụ trách.
- **Luồng tin nhắn (`max-width: 820px`, lazy load `before_id`):** Assistant phẳng không khung hộp, Unified Stepper Timeline, Markdown đầy đủ (bảng cuộn ngang, copy code, mention chip `@file:L1-L2`).
- **Composer 1 hàng:** đính kèm ảnh/tệp, **chip chọn Chuyên gia trực tiếp** (hoặc gọi chéo bằng `@handle` ở đầu câu / công cụ `ask_agent`), chọn Model & Thinking theo năng lực backend (`supported_reasoning_levels`), chế độ Temporary/Saved chat, palette `/`, `@`, `$`, hàng đợi `Queue`/`Steer`.
- **Trích dẫn (`Quote ⌘L`) & Hỏi bên lề (`Side Question ⌘E`):**
  - Bôi đen văn bản `>= 2` ký tự trong tin nhắn Chat hiện thanh pill nổi **`Trích dẫn ⌘L | Hỏi bên lề ⌘E`** (render qua portal, tích hợp đồng bộ vào `DesktopContextMenu`).
  - **Multi-Quote (`⌘L`):** xếp tối đa 5 **Quote Pill 1 dòng** (`.chat-quote-pill` gọn kiểu `❝ Đoạn trích ngắn...`, hover hiện `.chat-quote-preview-popover` xem đầy đủ, bấm nhảy tới tin nhắn gốc, nút `×` gỡ) cùng hàng với các chip `@file`/`@thread`/`$skill` trong `.chat-chips-row`; lưu `kind = "quote_ref"` và hiển thị pill 1 dòng gọn trong bong bóng User (bấm để cuộn & highlight tin gốc).
  - **Floating Side Question Drawer (`⌘E`):** khung nổi góc trên-phải `min(400px, calc(100% - 28px))`, có badge `Tạm thời`, bộ chọn nhanh Model riêng (nhớ `localStorage`), khối quote gốc thu gọn/mở rộng, hỏi bồi multi-turn, nút Dừng riêng, và 3 hành động dưới câu trả lời (`Sao chép`, `Đưa vào chat chính`, `Mở thành hội thoại`).
- **Right Side Pane:** mặc định ẩn; gồm 3 tab **`Files`** (lazy-load cây thư mục + `FileContextMenu`), **`Changes`** (tách biệt thay đổi bởi phiên chat vs Git repo) và **`Terminal`** (PTY thật qua `xterm.js` + WebSocket, hỗ trợ bộ gõ Tiếng Việt & menu chuột phải `Copy`/`Paste`/`Clear`).

### 5.2. **Monitor**
- Hợp nhất các tab **`Dashboard`** (Action Required, KPI, Live Turns, Profiles Health, sự kiện gần nhất), **`Usage`** (tách Chat/Image/TTS), **`Performance`** (`performance.jsonl`) và **`Diagnostics`** (`rp_...` raw vs extracted).

### 5.3. **Assistant**
- Quản lý **`Chuyên gia (Agents)`** (CRUD đội ngũ chuyên gia — sửa/xóa tự do miễn còn tối thiểu 1 chuyên gia, chọn **Vector Icon Lucide đơn sắc / chữ tắt monogram** qua `AgentIconPicker` portal, bản sắc/instructions riêng, model mặc định và cô lập Skills/MCP bằng `.ui-switch`), **`Bộ nhớ 2 tầng`** (tách `profile.md` chung với `playbook.md` + `notes.md` + `archive.md` riêng từng chuyên gia + tìm kiếm FTS5 theo scope), **`Lịch chạy (Cron)`** (giao chuyên gia phụ trách, hỗ trợ `preScript`/`preCommand`/`allowExec`/nhảy về thread Chat) và liên kết tới cài đặt Telegram (`/agents`, `/use <handle>`, hiển thị glyph đơn sắc).

### 5.4. **Settings** *(Master–Detail)*
- **Ứng dụng:** `Chung`, `Giao diện` (6 màu nhấn, 3 nền, font, cỡ chữ), `Cá nhân hóa`.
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
