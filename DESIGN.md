# Design System & UX Specification — `Codex Hub` (`codex-hub-rs`)

> Tài liệu khóa chuẩn giao diện cho **Desktop Control Center (`apps/hub-desktop`, Tauri v2 + React 19)**, **CLI (`codex-hub`)** và **API DX**.

## 1. Triết lý thiết kế
- **Dark-first Developer Tool:** Tối giản, độ tương phản cao, mật độ thông tin hợp lý, không hiệu ứng thừa.
- **Tốc độ phản hồi tức thì:** Mọi micro-interaction `< 140ms`; panel transition `300ms`.
- **Song ngữ tự nhiên (EN / VI):** Toàn bộ nhãn UI, trạng thái lỗi và thông báo CLI đều dễ hiểu cho cả dev Việt và Anh.
- **Nhận diện nhất quán `Codex Hub`:** Icon ứng dụng chuẩn squircle (`824/1024` trên macOS, `92%` trên Windows).

---

## 2. Design Tokens chuẩn

Trích xuất chính xác từ bộ token gốc của `Codex Hub`:

```css
:root {
  color-scheme: dark;

  /* Neutrals */
  --gray-0: #ffffff;
  --gray-100: #ededed;
  --gray-300: #afafaf;
  --gray-500: #5d5d5d;
  --gray-600: #414141;
  --gray-700: #303030;
  --gray-750: #282828;
  --gray-800: #212121;
  --gray-900: #181818;
  --gray-1000: #0d0d0d;

  /* Accents & Semantic */
  --blue-100: #99ceff;
  --blue-300: #339cff;
  --blue-900: #00284d;
  --green-300: #40c977;
  --orange-300: #ff8549;
  --red-300: #ff6764;
  --red-400: #fa423e;

  /* Surfaces */
  --color-background-surface-under: #000000;
  --color-background-surface: var(--gray-900);
  --color-background-sidebar: var(--gray-800);
  --color-background-elevated: var(--gray-750);
  --color-background-control: rgb(255 255 255 / 3%);
  --color-background-control-hover: rgb(255 255 255 / 7%);
  --color-background-control-active: rgb(255 255 255 / 10%);
  --color-background-button-secondary: rgb(255 255 255 / 5%);
  --color-background-button-secondary-hover: rgb(255 255 255 / 8%);
  --color-background-status-success: rgb(4 184 76 / 16%);
  --color-background-status-warning: rgb(255 133 73 / 12%);
  --color-background-status-error: rgb(250 66 62 / 13%);

  /* Text */
  --color-text-primary: var(--gray-0);
  --color-text-secondary: rgb(255 255 255 / 70%);
  --color-text-tertiary: rgb(255 255 255 / 50%);
  --color-text-disabled: rgb(255 255 255 / 32%);
  --color-text-accent: var(--blue-100);
  --color-text-success: var(--green-300);
  --color-text-warning: var(--orange-300);
  --color-text-error: var(--red-300);

  /* Borders */
  --color-border: rgb(255 255 255 / 8%);
  --color-border-light: rgb(255 255 255 / 4%);
  --color-border-heavy: rgb(255 255 255 / 16%);
  --color-border-focus: rgb(51 156 255 / 70%);

  /* Typography */
  --font-ui: "OpenAI Sans", -apple-system, BlinkMacSystemFont, "SF Pro Text", "Hiragino Sans", "Yu Gothic UI", "Meiryo", "Segoe UI", sans-serif;
  --font-mono: ui-monospace, "SFMono-Regular", "SF Mono", Menlo, Consolas, monospace;
  --text-xs: 11px;
  --text-sm: 12px;
  --text-base: 14px;
  --text-lg: 16px;
  --text-title: 24px;

  /* Layout & Spacing */
  --height-titlebar: 46px;
  --height-row: 30px;
  --height-control: 32px;
  --sidebar-width: 252px;
  --content-width: 720px;
  --settings-width: 672px;
  --content-width-medium: 1120px;
  --content-width-wide: 1600px;

  /* Radii */
  --radius-xs: 4px;
  --radius-sm: 7px;
  --radius-md: 10px;
  --radius-lg: 14px;
  --radius-round: 999px;

  /* Motion */
  --ease-enter: cubic-bezier(0.16, 1, 0.3, 1);
  --ease-exit: cubic-bezier(0.4, 0, 1, 1);
  --duration-micro: 140ms;
  --duration-panel: 300ms;
}
```

---

## 3. Bố cục Desktop Control Center (`apps/hub-desktop` — Chặng 4)

Khung cửa sổ sử dụng Sidebar cố định `--sidebar-width: 252px`, Titlebar `--height-titlebar: 46px`, vùng nội dung rộng tối đa `--content-width-wide: 1600px` cho các màn quản trị nhiều dữ liệu:

### 3.0. Màn **Dashboard** (Trang mặc định — Realtime Control Overview)
- Trả lời nhanh 3 câu hỏi trong 3 giây: **Có ổn không? Đang làm gì? Cần tôi bấm gì không?**
- **Cực nhẹ CPU/RAM (`0%` overhead nền):** Không dùng thư viện biểu đồ nặng hay `<canvas>`. Chỉ dùng HTML/CSS thuần kết hợp luồng SSE `GET /admin/dashboard/events` (fallback poll 5s khi rớt kết nối). Luồng SSE **tự đóng ngay** khi rời tab Dashboard hoặc ẩn cửa sổ xuống System Tray (`visibilitychange` / `AbortController`); bộ lấy mẫu `sysinfo` chỉ chạy khi có client Dashboard mở (throttle `1.2s`, cache size TTL `30s`).
- **Bố cục 5 khối:**
  1. **Action Required:** chỉ hiện khi có cảnh báo (`port_conflict`, `chrome_missing`, `profile_blocked_captcha`, `profile_signed_out`, `profile_quota_exhausted`, `zombie_detected`, `high_cache`, `codex_disconnected`) kèm đúng **1 nút xử lý trực tiếp**.
  2. **4 KPI Cards:** `Gateway & Codex`, `Live Turns` (`X chạy · Y chờ`), `RAM / CPU` (`Rust + Chrome`), và `Hôm nay (24h)` (tổng lượt, tỷ lệ OK %, `avg totalMs`, lỗi/blocked).
  3. **Live Turns & Hàng đợi:** danh sách turn đang chạy & chờ slot Semaphore, thanh tiến độ 7 pha CSS thuần (`queued → acquiring → navigating → selecting_model → submitting → generating → extracting`), đồng hồ `elapsed` live (chỉ chạy interval khi có turn), nút `Hủy` / `Hủy tất cả`.
  4. **2 cột song song:** **Sức khỏe Profiles** (trạng thái, số tab active, cooldown reset, nút nhanh `Show Browser` / `Refresh`) và **Tài nguyên & Tiến trình** (Rust Core, Chrome Managed, renderers/heavy/ext, `defunct`, dung lượng cache + nút `Dọn Cache`, tóm tắt Assistant/Telegram).
  5. **Sự kiện gần nhất (8 dòng):** bấm vào 1 dòng nhảy thẳng sang `Monitoring → Diagnostics` và mở chi tiết `rp_...` tương ứng.

### 3.1. Màn **Setup** (Master–Detail + Multi-Profile Grid)
- **Cột trái (Master):** Danh sách providers (`Gemini` đầu tiên ở MVP 1; các provider sau mở khóa ở Chặng 5) kèm trạng thái bật/tắt nhanh và số profile đang sẵn sàng.
- **Cột phải (Detail):** Lưới thẻ Profile:
  - Huy hiệu trạng thái: `Ready` (xanh), `Signed out` (đỏ), `Cooldown / Resets at HH:mm` (cam), `Paused` (xám).
  - Hành động trên từng thẻ:
    - **Sign in:** Mở cửa sổ trình duyệt thật (`Headed`) trỏ vào đúng `--user-data-dir` của profile.
    - **Show / Hide Browser:** Chuyển nóng giữa chế độ gỡ lỗi (`Headed`) và chạy ngầm (`HeadlessNew`).
    - **Fetch Models:** Quét model thực tế riêng cho profile đó.
    - **Pause / Resume:** Ngủ đông profile mà không xóa session.
    - **Delete:** Xác nhận 2 bước, dọn sạch thư mục `user-data/` mồ côi.
- **Export / Import `.codexprofiles`:** Đóng gói/nhập cấu hình profile có mã hóa *(Chặng 6)*.
- **Banner thiếu trình duyệt:** Chỉ hiển thị khi `BrowserLocator` không tìm thấy Chrome/Edge/Brave/Chromium, cung cấp 1 nút tải *Chrome for Testing* vào `~/.codex-hub/browser/`.

### 3.2. Màn **Models**
- Bật/tắt toàn bộ provider đồng bộ với trạng thái trong Setup.
- Luôn ưu tiên `<provider>/auto` ở đầu danh sách (`priority: 0`).
- Cho phép cấu hình override reasoning/thinking level mặc định.

### 3.3. Màn **Monitoring** (`Usage` · `Performance` · `Diagnostics`)
- **Usage:** Hạn mức từng profile, mốc giờ reset (`Resets at HH:mm`), thống kê lượt Chat / Image / TTS.
- **Performance:** Biểu đồ & bảng breakdown (`acquire_ms`, `cdp_connect_ms`, `model_select_ms`, `time_to_submit_ms`, `total_turn_ms`) đọc từ `performance.jsonl`.
- **Diagnostics:** Lọc theo `category` (`browser`, `quota`, `loop_guard`, `bridge`, `protocol`), xem chi tiết `rp_...` (raw response vs extracted response) và `turn-traces/`.

### 3.4. Màn **Settings** & **System Tray**
- **Low-resource mode:** Bật/tắt giới hạn trần **3 tab**, tối đa **2 tab idle** kèm RAM guard.
- **Mute browser audio:** Tắt âm toàn bộ tab trình duyệt nền.
- **Autostart & Server Port:** Cấu hình bind `127.0.0.1:17841`, khởi động cùng hệ điều hành.
- **Auto-Updater:** Kiểm tra và cập nhật phiên bản mới qua `tauri-plugin-updater`.
- **System Tray Menu:** Hiện trạng thái gateway (`Running` / `Draining` / `Stopped`), số tab active, đổi profile nhanh, mở cửa sổ chính, thoát an toàn.

---

## 4. Chuẩn CLI UX (`codex-hub`)

- Mọi lệnh chẩn đoán/quản trị hỗ trợ cờ **`--json`** cho script và CI.
- Thông báo lỗi luôn nêu **nguyên nhân cụ thể + bước khắc phục** (không ném stack trace thô).
- Exit code `0` khi đạt điều kiện khỏe mạnh/thành công, khác `0` khi thiếu phụ thuộc bắt buộc hoặc lỗi.
- Không ghi dữ liệu vào `~/.codex-hub` ngoài chủ đích kiểm tra (hỗ trợ `CODEX_HUB_HOME`).

---

## 5. Chuẩn API DX (`hub-api`)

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
