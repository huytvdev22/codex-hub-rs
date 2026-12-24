# Design System & UX Specification v2 — `Codex Hub` (`codex-hub-rs`)

> Tài liệu khóa chuẩn giao diện cho **Desktop Control Center (`apps/hub-desktop`, Tauri v2 + React 19)**, **CLI (`codex-hub`)** và **API DX**.  
> **Định hướng UI v2:** Lấy cảm hứng từ **Cherry Studio V2** — Neutral-First, Surface-Based Hierarchy, **Emerald Green** làm màu nhấn chủ đạo, hỗ trợ đầy đủ **Light / Dark / System**, mở thẳng màn **`Chat`** khi khởi chạy.

---

## 1. Triết lý thiết kế
- **Neutral-First & Surface Hierarchy:** Dùng các lớp bề mặt trung tính (`--bg-rail` → `--bg-sidebar` → `--bg-surface` → `--bg-elevated`) và viền mảnh `1px` để tạo chiều sâu thay cho đổ bóng nặng hay gradient màu mè.
- **Emerald Green Accent:** Dịu mắt khi làm việc dài giờ trên cả nền sáng (`#1a8f5a`) lẫn nền tối (`#28b561`).
- **Dual Theme (Light / Dark / System):** Chuyển nóng 1 chạm ngay trên Icon Rail hoặc trong `Settings`, tự đồng bộ `color-scheme` và thanh cuộn hệ thống.
- **Nhẹ & Phản hồi tức thì:** Giữ nguyên stack **Tauri v2 + React 19 + CSS Variables thuần** (không kéo Ant Design / Tailwind nặng RAM). Micro-interaction `140ms`; panel transition `240ms`.
- **Song ngữ tự nhiên (VI / EN):** Toàn bộ nhãn UI, tooltip, thông báo lỗi và CLI đều rõ nghĩa ở cả Tiếng Việt và Tiếng Anh.
- **Nhận diện nhất quán `Codex Hub`:** Logo squircle `CH` màu Emerald (`--primary`).

---

## 2. Design Tokens v2 (Light & Dark)

Nguồn chân lý: `apps/hub-desktop/src/styles/tokens.css`.

### 2.1. Light Mode (`:root`)
| Token | Giá trị | Mục đích |
| --- | --- | --- |
| `--bg-app` | `#ffffff` | Nền gốc cửa sổ |
| `--bg-rail` | `#f4f4f5` | Icon Rail trái (`52px`) |
| `--bg-sidebar` | `#fafafa` | Secondary panel (danh sách thread, provider) |
| `--bg-surface` | `#ffffff` | Khung nội dung chính (Chat canvas, page canvas) |
| `--bg-elevated` | `#f8f8f9` | Card, Inputbar, Popover |
| `--bg-muted` | `#f2f2f3` | Control hover / segmented track |
| `--bg-code` | `#f6f6f7` | Nền fenced code block & inline code |
| `--text-primary` | `#171717` | Văn bản chính |
| `--text-secondary` | `#525252` | Văn bản phụ |
| `--text-tertiary` | `#737373` | Metadata, placeholder |
| `--primary` | `#1a8f5a` | Emerald accent chính |
| `--primary-hover` | `#157a4c` | Hover accent |
| `--primary-soft` | `rgb(26 143 90 / 10%)` | Nền active/avatar/badge nhẹ |
| `--chat-user-bg` | `rgb(26 143 90 / 10%)` | Bong bóng tin nhắn User |
| `--chat-user-border` | `rgb(26 143 90 / 22%)` | Viền bong bóng User |
| `--border` | `#e5e5e7` | Viền chính `1px` |
| `--border-light` | `#efefef` | Viền phân cách trong bảng/card |
| `--border-heavy` | `#d4d4d8` | Viền nhấn (Inputbar, Popover) |

### 2.2. Dark Mode (`:root[data-theme="dark"]`)
| Token | Giá trị | Mục đích |
| --- | --- | --- |
| `--bg-app` | `#141414` | Nền gốc cửa sổ |
| `--bg-rail` | `#181818` | Icon Rail trái (`52px`) |
| `--bg-sidebar` | `#1c1c1c` | Secondary panel |
| `--bg-surface` | `#141414` | Khung nội dung chính |
| `--bg-elevated` | `#1e1e1e` | Card, Inputbar, Popover |
| `--bg-muted` | `#262626` | Control hover / active track |
| `--bg-code` | `#111111` | Nền fenced code block |
| `--text-primary` | `#ededed` | Văn bản chính |
| `--text-secondary` | `#a3a3a3` | Văn bản phụ |
| `--text-tertiary` | `#737373` | Metadata, placeholder |
| `--primary` | `#28b561` | Emerald accent chính |
| `--primary-hover` | `#32c96f` | Hover accent |
| `--primary-soft` | `rgb(40 181 97 / 14%)` | Nền active/avatar/badge nhẹ |
| `--chat-user-bg` | `rgb(40 181 97 / 14%)` | Bong bóng tin nhắn User |
| `--chat-user-border` | `rgb(40 181 97 / 28%)` | Viền bong bóng User |
| `--border` | `rgb(255 255 255 / 9%)` | Viền chính `1px` |
| `--border-light` | `rgb(255 255 255 / 5%)` | Viền phân cách trong bảng/card |
| `--border-heavy` | `rgb(255 255 255 / 16%)` | Viền nhấn |

### 2.3. Typography, Spacing, Radius & Motion
- **Font UI:** `"OpenAI Sans", -apple-system, BlinkMacSystemFont, "SF Pro Text", "Segoe UI", sans-serif`
- **Font Mono:** `ui-monospace, "SFMono-Regular", "SF Mono", Menlo, Consolas, monospace`
- **Sizes:** `--text-xs: 11px`, `--text-sm: 12px`, `--text-base: 14px`, `--text-lg: 16px`, `--text-title: 22px`
- **Layout:** `--rail-width: 52px`, `--secondary-width: 264px`, `--height-titlebar: 44px`, `--height-control: 32px`, `--chat-reading-width: 820px`
- **Radii:** `--radius-xs: 5px`, `--radius-sm: 8px`, `--radius-md: 12px`, `--radius-lg: 16px`, `--radius-round: 999px`
- **Motion:** `--duration-micro: 140ms`, `--duration-panel: 240ms`, `--ease-enter: cubic-bezier(0.16, 1, 0.3, 1)`

---

## 3. Kiến trúc CSS 6 module (`apps/hub-desktop/src/styles/`)

```text
styles/
├── tokens.css      # Light/Dark semantic tokens + alias tương thích ngược --color-*
├── base.css        # Reset, typography, scrollbar mảnh, helper layout (.row, .between, .mono)
├── shell.css       # Icon Rail 52px, Titlebar 44px, Workspace Canvas, Toast, Modal
├── components.css  # Button, Card, Input/Select, Segmented Tabs, Badge, Table, Alert, Picker, Command Palette
├── chat.css        # Secondary Thread Sidebar, Assistant Flat Message, User Bubble, Markdown, Inputbar 16px
└── pages.css       # Dashboard KPIs/7-phase bar, Setup Master–Detail, Models, Monitoring, Ecosystem, Cron
```

---

## 4. Kiến trúc App Shell 3 lớp (macOS Overlay Titlebar)

```text
┌─────────────────────────────────────────────────────────────────────────────┐
│ ● ● ●   [CH] Codex Hub / Chat                    ● Đang chạy  v1.6.0       │  <- window-topbar (38px, Overlay drag region)
├───────┬──────────────────┬──────────────────────────────────────────────────┤
│ Rail  │ Secondary Panel  │                                                  │
│ 52px  │ (264px, ẩn/hiện  │          Workspace Canvas                        │
│       │  bằng ⌘B/Ctrl+B) │   (Chat reading max-width: 820px;                │
│ Chat* │                  │    Admin pages max-width: 1520px)                │
│ Dash  │                  │                                                  │
│ Setup │                  │                                                  │
│ Model │                  │                                                  │
│ Monit │                  │                                                  │
│ Eco   │                  │                                                  │
│ Asst  │                  │                                                  │
│       │                  │                                                  │
│  ◐ Th │                  │                                                  │
│  VI   │                  │                                                  │
│  ⚙    │                  │                                                  │
└───────┴──────────────────┴──────────────────────────────────────────────────┘
```

- **Thanh đỉnh duy nhất (`.window-topbar`, `38px`):** dùng Tauri v2 `titleBarStyle: "Overlay"` + `hiddenTitle: true` để hòa làm một với Light/Dark Mode (hết hẳn dải đen native `28px` trên macOS). Vùng `padding-left: 78px` trên macOS chừa chuẩn 3 nút đèn giao thông; giữa là vùng kéo cửa sổ `data-tauri-drag-region`; phải là badge trạng thái Gateway (click nhảy về `Dashboard`) và version.
- **Đáy Icon Rail (`52px`):**
  - Nút đổi Theme xoay vòng: `Dark → Light → System` (`Moon` / `Sun` / `Monitor`).
  - Nút đổi ngôn ngữ `VI` / `EN`.
  - Nút `Settings`.

---

## 5. Đặc tả 8 màn hình

### 5.1. **Chat** *(màn mặc định khi mở app)*
- **Cột trái (`264px`, thu gọn `0px` bằng `⌘B / Ctrl+B` hoặc nút trên header):** ô tìm kiếm FTS5 dạng pill + nút `+` tạo hội thoại mới trên cùng 1 hàng, segmented filter (`Tất cả | Desktop | Telegram | Cron`), danh sách luồng tối giản (badge nguồn `DESK`/`TG`/`CRON`, ghim, đổi tên inline, xóa 2 bước).
- **Header mỏng (`44px`):** nút thu gọn cột trái, badge nguồn, tiêu đề thread, bộ đếm `đã tải/tổng`, badge `Safe / Full access` (click mở `/approval`).
- **Luồng tin nhắn (`max-width: 820px` căn giữa, Lazy Load `before_id` `PAGE_SIZE = 30`):**
  - **Assistant (phẳng kiểu Cherry Studio):** không đóng khung hộp nặng; có avatar tròn `24px` (`--primary-soft` / `--primary`) + tên model + giờ `HH:mm`; `<MarkdownView />` thoáng (H1–H6, checklist, nested list, bảng GFM, blockquote, code block có Copy); hàng action nhỏ bên dưới (`Copy`, `Regenerate`, `effort · Worked Xs`).
  - **User:** bong bóng bo `14px` nền `--chat-user-bg` viền `--chat-user-border`, căn phải; hàng action `Copy` / `Dùng lại`.
- **Inputbar (`border-radius: 16px`):** `<textarea>` tự co giãn (`42–180px`), thanh công cụ dưới gồm: icon đính kèm ảnh, `Model` pill (popover nhóm theo provider + badge `Thinking`), `Thinking` pill (5 mức + cảnh báo nếu model không hỗ trợ), `Skills` pill, và **nút Gửi tròn `32×32` màu `--primary`** (đang chạy đổi sang nút Dừng tròn đỏ).
- **15 lệnh gạch chéo `/` chuẩn Telegram:** `/menu`, `/new`, `/stop`, `/threads`, `/model`, `/thinking`, `/skills`, `/remember`, `/memory`, `/cron`, `/status`, `/limits`, `/mcp`, `/approval`, `/help`. Popover nổi phía trên toàn bộ Inputbar, không che ô nhập liệu.

### 5.2. **Dashboard**
- Trả lời nhanh 3 câu hỏi: **Có ổn không? Đang làm gì? Cần bấm gì không?**
- 5 khối phẳng trên bề mặt `--bg-elevated` (viền `1px`): Action Required, 4 KPI Cards, Live Turns & thanh tiến độ 7 pha thuần CSS, 2 cột Profiles Health / Tài nguyên & Tiến trình, bảng Sự kiện gần nhất (8 dòng).
- Luồng SSE tự đóng khi rời tab hoặc ẩn cửa sổ.

### 5.3. **Nhà cung cấp AI** *(Hợp nhất Profiles & Models — Master–Detail)*
- Cột trái (`224px`): 6 provider kèm chấm trạng thái, số `sẵn sàng/tổng` tài khoản + số model, cùng mục **Điều phối & Failover** (Auto-Switch & Load Balance dùng `ui-switch` + pill mảnh Emerald).
- Cột phải: Header provider (bật/tắt, Quét model, `+ Thêm tài khoản` inline) → **Tài khoản** dạng row phẳng (1 nút hành động chính theo ngữ cảnh + overflow menu `⋯` qua portal) → **Models** dạng row phẳng (không phân trang 15 dòng cứng, dropdown Thinking gọn, `ui-switch`). Sao lưu/Nhập `.codexprofiles` mở qua modal gọn.

### 5.4. **Tích hợp & Lưu trữ (trong `Settings`)**
- **`Trình duyệt & Nâng cao`:** bổ sung khối **Dung lượng & Dọn Cache** (Profiles, Cache, Logs, Thư mục mồ côi + nút dọn cache giữ cookie).
- **`Tích hợp & Codex`:** tập trung duy nhất cấu hình kết nối `~/.codex/config.toml` (trạng thái, `Subagents`, công tắc thay thế route, Kết nối / Ngắt kết nối) — không lặp lại ở màn Providers.

### 5.5. **Monitoring** (`Usage` · `Performance` · `Diagnostics`)
- Tách `Chat`/`Image`/`TTS`, bảng breakdown latency từ `performance.jsonl`, xem raw vs extracted `rp_...`.

### 5.6. **Ecosystem** (`MCP Servers` · `Personalization` · `Skills`)
- Quản lý MCP server (ẩn secret, 1-click import, test tools), personalization/memory hint, skills directory & turn-1 preview.

### 5.7. **Assistant** (`Bộ nhớ` · `Lịch chạy (Cron)` · `Cấu hình & Telegram`)
- Bộ nhớ Markdown + FTS5 + `archive.md` chỉ đọc; lịch Cron 24/7 (`allowExec` mặc định tắt, nhảy xem kết quả sang `Chat`); ghép đôi Telegram TTL 10 phút + Audit log.

### 5.8. **Settings** & **System Tray**
- Chọn **Theme (`Dark` / `Light` / `System`)**, Ngôn ngữ (`VI` / `EN`), Low-resource mode, Mute browser audio, Server Port, Autostart, Auto-Updater.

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
