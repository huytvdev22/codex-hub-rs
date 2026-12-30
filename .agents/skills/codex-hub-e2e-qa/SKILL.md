---
name: codex-hub-e2e-qa
description: >-
  Runbook và script Node.js kiểm thử toàn diện `codex-hub-rs` (API smoke test,
  kiểm thử Skills E2E cho Codex 2 nguồn + Assistant 1 nguồn, đo RAM/CPU thực tế
  tách riêng Rust / WebKit / Chrome / defunct, kiểm thử UI Tauri v2 bằng
  cua-driver, và benchmark Codex CLI đơn/đa tab). Dùng khi cần nghiệm thu bản
  release mới, điều tra trùng cổng 17841, kiểm tra đồng bộ Skills, kiểm tra rò
  rỉ RAM, hoặc đối chiếu trước/sau tối ưu hiệu năng.
---

# `codex-hub-e2e-qa` — Quy Trình Kiểm Thử & Đo Hiệu Năng `codex-hub-rs`

> Quy ước môi trường: máy dùng **Node.js** (không có Python). Mọi lệnh `qa-probe.mjs` đều chỉ đọc token `~/.codex-hub/control-token` trong bộ nhớ — **tuyệt đối không in token ra log**.

## 0. Preflight — Kiểm tra cổng `17841` & tiến trình mồ côi

Luôn kiểm tra trước khi chạy test hoặc mở `hub-desktop`:

```sh
lsof -nP -iTCP:17841 -sTCP:LISTEN || echo "PORT_17841_FREE"
ps -axo pid,ppid,%cpu,rss,etime,command | grep -E "hub-desktop|codex-chatgpt-web/src/cli\.ts (serve|assistant)|Google Chrome.*\.codex-hub" | grep -v grep || echo "CLEAN"
```

- Nếu thấy `bun ... cli.ts serve` / `assistant serve` (`PPID = 1`) từ bản Electron cũ hoặc Chrome `.codex-hub` cũ còn sống mồ côi → **báo rõ PID**, chỉ `kill` sau khi xác nhận không còn dùng bản cũ.
- Khi cần chạy song song với Electron, đổi `port` tạm trong `~/.codex-hub/config.json` (ví dụ `17941`), mặc định phát hành vẫn giữ `17841`.

## 1. Smoke Test HTTP API & OpenAPI (Read-only)

Chạy script có sẵn:

```sh
node .agents/skills/codex-hub-e2e-qa/scripts/qa-probe.mjs api
```

Các tiêu chí **PASS** bắt buộc:
- `GET /healthz` → `200`, `status: "running"`, `activeTurns: 0`, `httpActiveTurns: 0`.
- `GET /openapi.json` → `200`, `openapi: "3.0.3"`, kiểm tra số `paths`.
- `GET /v1/models` → `200`, model đầu danh sách là `gemini/auto`.
- `GET /v1/limits` → `200`; nếu Google trả `"About this page"` / *unusual traffic* thì **`status` bắt buộc là `"blocked"` / `"unavailable"`** (tuyệt đối không báo giả `"ok"`).
- `GET /clients/assistant/v1/responses` → **`426`**.
- `GET /admin/storage` → **`401`** khi thiếu Bearer token, **`200`** khi có token.
- `GET /admin/updater/settings` → `repo` mặc định là **`huytvdev22/codex-hub-rs`**.
- `GET /admin/diagnostics` → mọi bản ghi mới đều có `category` (`response` / `protocol` / ...), không để `null`.
- `GET /admin/skills` → `200`, in số skill đang bật/tổng và xác nhận `system=0`.

### 1.1. Quy ước HTTP API & Schema log hay nhầm khi viết script QA
- Health check: **`GET /healthz`** (không dùng `/health`).
- Danh sách: `GET /admin/profiles` và `GET /admin/models` trả `{ object: "list", data: [...] }` (đọc `json.data`, không phải `.profiles`/`.models`).
- Đổi chế độ cửa sổ: **`PUT`** `/admin/profiles/{provider}/{profile_id}/window-mode` với body `{ "mode": "headed" | "headless-new" }` (`POST` sẽ trả `405`).
- Timing trong `~/.codex-hub/logs/performance.jsonl`: nằm trong **`breakdown`** (`breakdown.acquireMs`, `breakdown.cdpConnectMs`, `breakdown.modelSelectMs`, `breakdown.timeToSubmitMs`, `breakdown.totalTurnMs`), kèm `provider`, `profileId`, `modelSlug`, `status`, `hasEnvelope`.
- Khi quét `models-catalog.json`: key cấp cao là `version`, `providerEnabled`, `models`, `profileModels` (mỗi khóa `provider:profileId` ánh xạ `modelId -> string[]` mức reasoning).

## 2. Đo RAM / CPU Thực Tế (Tách chuẩn từng tầng)

Script tự tách: `hub-desktop` Rust, `WebKit` UI Admin (khớp thời gian `etime`), cây Chrome `.codex-hub` (đếm `renderers`, `heavyRenderers > 150MB`, `defunct`), và **tự loại bỏ `cargo`/`rustc`/`ChatGPT.app`** để không đo nhầm:

```sh
# Chụp 1 lần
node .agents/skills/codex-hub-e2e-qa/scripts/qa-probe.mjs ram

# Lấy mẫu liên tục mỗi 2 giây trong 20 giây (phù hợp khi đang chạy turn thật)
node .agents/skills/codex-hub-e2e-qa/scripts/qa-probe.mjs sample 10 2000
```

Mốc tham chiếu thực tế trên Mac M1 16GB (`ed4270a`):
- **Idle (có Chrome rỗi, không tính WebKit):** `~615–740 MB` · CPU `~0%`.
- **1 tab Gemini thật nóng (không tính WebKit):** `~1.22 GB` *(ẩn Tray)* / `~1.35 GB` *(mở UI)* · CPU `~1.3%`.
- **So sánh Electron cũ (1 tab Gemini):** `~1.29 GB` · CPU `23.5%–24.7%`.
- **3 tab song song trên 1 profile:** đỉnh `~2.20 GB`, nhưng dễ kích hoạt `google.com/sorry`!

## 3. Kiểm Thử UI Desktop Tauri v2 bằng `cua-driver`

Đọc skill `cua-driver` trước khi thao tác. Checklist kiểm tra nhanh:
1. `list_windows` → tìm `hub-desktop (pid ...) "Codex Hub"`.
2. **Settings — Nhà cung cấp AI** *(Master–Detail 6 provider + Điều phối & Failover)*:
   - Verify `Gateway: Đang chạy`, số `sẵn sàng/tổng` tài khoản + số model trên rail trái, banner đỏ `Trùng cổng` nếu test port conflict.
   - Đổi ngôn ngữ `VI → EN → VI`: kiểm tra dịch đủ tiêu đề, nút hành động và menu `⋯`.
   - **Điều phối & Failover:** kiểm tra độ tương phản chip chọn/chưa chọn (viền mảnh, dấu tích rõ); bật 1 công tắc → `Lưu cấu hình` → xác minh `~/.codex-hub/failover-settings.json` có quyền `0600`, sau đó trả lại giá trị gốc.
   - **Trình duyệt & Nâng cao (Storage & Clear Cache):** dọn cache phải giữ nguyên cookie/session (`cacheBytes → 0`, gọi 1 turn vẫn `HTTP 200`).
   - **Tích hợp & Codex:** kiểm tra cấu hình route `~/.codex/config.toml` không lặp lại ở màn Providers.
3. **Monitoring:**
   - **Usage:** tách `Chat`/`Image`/`TTS`; badge Limits phải là `blocked` (đỏ) khi gặp *unusual traffic*.
   - **Performance:** tách rõ `Process CPU` và `System CPU`; test `Start Session` → chạy 1 lượt ngắn → `Stop Session`.
   - **Diagnostics:** kiểm tra cột `CATEGORY`, bấm 1 dòng `rp_...` mở panel `Raw Response` vs `Extracted` và nút `Mở file trace`.
4. **Trợ lý & Telegram / MCP Servers / Skills / Settings:**
   - **Trợ lý & Telegram:** kiểm tra đủ 3 sub-tab (`Trợ lý`, `Telegram Bridge`, `Hội thoại & Nhật ký` — chuyển pill `Threads gần đây` / `Activity Audit`), không còn checkbox thô hay lặp cảnh báo `Full access`.
   - **MCP Servers:** kiểm tra 2 sub-tab (`Máy chủ`, `Nhập & Nguồn ngoài`), drawer `Tools`, portal menu `⋯` (`Test`/`Sửa`/`OAuth`/`Xóa` 2 bước), và modal `Thêm MCP`.
     Xác nhận nhóm **System MCP** hiển thị đủ 3 mục: `Hub Media`, `Hub Web`, **`Hub Self`** (`hub_help`, `hub_control`).
   - **Single-Instance & Chuột phải Desktop:** mở instance thứ 2 khi app đang chạy (hoặc đang ẩn dưới Tray) phải thoát ngay `exit 0`, không báo trùng cổng `17841` và đưa/tái tạo cửa sổ cũ lên trước; chuột phải vùng trống không hiện menu web (`Reload`/`Inspect`), chuột phải dòng tài khoản mở `ProfileOverflowMenu`.
   - **Skills:** kiểm tra 3 sub-tab (`Thư viện Skills` — toolbar 1 dòng không rớt nút `Sync`, `Thư mục nguồn`, `Xem trước Prompt`).
   - **Cập nhật:** hiện đúng `GitHub Repo = huytvdev22/codex-hub-rs`.
5. Xác nhận toast thông báo tự tắt sau ~4s hoặc ngay khi đổi tab.

### 3.1. Bẫy `cua-driver` trên macOS Tauri v2 (WKWebView)
- **Luôn gọi `bring_to_front` trước khi thao tác/chụp ảnh:** khi cửa sổ ở nền (đèn giao thông xám), WKWebView tạm dừng CSS `transition` khiến `.ui-switch` và active nav có thể bị đóng băng ở frame cũ dù DOM/state đã đổi.
- **Luôn truyền cùng `"session"` ở mọi lệnh CLI `cua-driver call`:** bỏ qua `session` khiến snapshot bị hủy ngay sau lệnh đọc và gây `stale_element_token`.
- **Đúng tên trường & tham số:** cây accessibility nằm ở `tree_markdown` (không phải `tree`); `scroll` dùng `direction` + `amount` (không có `delta_y`); luôn ưu tiên `element_token` thay vì tọa độ `x, y`.
- **Ánh xạ vai trò AX & đổi theme:** nút `role="switch"` / `aria-pressed` hiện là `AXCheckBox`; nút `aria-haspopup="menu"` hiện là `AXPopUpButton`; khi lọc regex trên `tree_markdown` luôn neo theo vai trò + nhãn (tránh match nhầm `[actions=[press]]`); nút đổi theme xoay **3 trạng thái** (`Sáng (Light)` → `Theo hệ thống` → `Tối (Dark)`).

### 3.2. Fallback sang `agent-desktop` & lưu ý cache model UI
- Nếu daemon `cua-driver` không chạy (báo `not running` dù đã cấp quyền Accessibility/Screen Recording), dùng **`agent-desktop` MCP** (`desktop_list_windows`, `desktop_snapshot`, `desktop_click`, `desktop_focus`, `desktop_screenshot`) với `window_id` dạng `w-<id>`. Riêng thao tác hover qua MCP bị chặn ở headless mode; nếu cần di chuột thật dùng CLI `agent-desktop --headed hover --xy=X,Y`.
- `ChatPage` hiện chỉ gọi `hubApi.listModels()` lúc mount — nếu vừa chạy `POST /admin/models/refresh` từ script ngoài, cần **reload/restart `hub-desktop`** trước khi chụp kiểm tra `ModelThinkingPicker`.
- Trước khi kiểm tra **Light Mode** & **Dark Mode**, chụp lại `GET /admin/ui-state` (cần Bearer token). Có thể test nhanh SSE `ui_state_updated` bằng `PUT /admin/ui-state` (`themeMode: "dark"`, `accent: "blue"`), xác nhận cửa sổ tự đổi màu `0ms` không cần reload, rồi **`PUT` khôi phục nguyên trạng** toàn bộ cấu hình gốc của user.

## 4. Test `codex exec` Đơn / Đa Tab / Tạo Web App

> **Quan trọng với `codex-cli 0.171.0`:**
> - **Không dùng** `--full-auto` (cờ cũ, lỗi `unexpected argument`). Dùng **`--sandbox read-only`** (hỏi đáp) hoặc **`--sandbox workspace-write`** (tạo/sửa file).
> - Ghi chú known issue: `codex-cli 0.171.0` hiện thử WebSocket `GET /v1/responses` (nhận `426`, reconnect `5/5`) trước khi fallback sang HTTP SSE.
> - **Luật an toàn anti-bot:** Nếu gặp `google.com/sorry` / *unusual traffic / CAPTCHA* → **DỪNG NGAY**, không retry lặp và tuyệt đối không tìm cách giải/bypass; báo user tự xác minh trong **Setup → Show Browser** (hoặc đổi mạng/IP).

### 4.1. Smoke test đơn (`gemini/auto` hoặc `gemini/helium`)
```sh
codex exec -m gemini/auto --skip-git-repo-check --sandbox read-only "Chỉ trả lời đúng 1 dòng tiếng Việt: OK."
codex exec -m gemini/helium --skip-git-repo-check --sandbox read-only "Chỉ trả lời đúng 1 dòng tiếng Việt: OK."
```
*(Nếu `gemini/helium` báo `Không tìm thấy nút Mode Picker`, kiểm tra vòng lặp chờ hydrate `bard-mode-menu-button` trong `crates/adapters/adapter-gemini/src/capability.rs`.)*

### 4.2. Benchmark đa tab song song (mặc định an toàn: `2` tab; stress test: `3` tab)
```sh
# Mặc định 2 tab song song (giảm nguy cơ Google rate-limit)
node .agents/skills/codex-hub-e2e-qa/scripts/qa-probe.mjs bench-parallel --tabs 2 --model gemini/auto
```
Sau mỗi lần stress test có tab bị timeout hoặc kill `SIGTERM`:
1. Kiểm tra `GET /healthz` xem `activeTurns` / `httpActiveTurns` có bị treo không.
2. Nếu còn treo, gọi `POST /admin/cancel-turns` kèm Bearer token để dọn sạch.

### 4.3. Test end-to-end tạo trang web hoàn chỉnh
Chạy trong thư mục scratch tách biệt (không chạm workspace chính):
```sh
codex exec -m gemini/auto --skip-git-repo-check --sandbox workspace-write \
  "Tạo landing page tiếng Việt gồm đúng 3 file index.html, styles.css, app.js (không framework, không CDN ngoài), có dark/light toggle, bộ lọc menu và giỏ hàng VNĐ. Xong chạy node --check app.js và tóm tắt ngắn."
```
Tiêu chí kiểm chứng:
- Đủ 3 file `index.html`, `styles.css`, `app.js` khác rỗng.
- `node --check app.js` thoát `0`.
- Không còn `activeTurns` treo, `defunct: 0`.

### 4.4. Kiểm thử đa gói (Free / Plus / Pro) ChatGPT & Claude
- Khi kiểm chứng đổi model/thinking sau khi sửa adapter, chạy lần lượt:
  1. `POST /admin/models/refresh` với `{ "provider": "chatgpt" }` và `{ "provider": "claude" }`; kiểm tra `models-catalog.json → profileModels` đủ cả tài khoản Free lẫn Plus/Pro (nếu profile Free chưa kịp hydrate ở lần đầu thì refresh lại 1 lần để xác nhận trước khi kết luận lỗi).
  2. Gửi `POST /v1/responses` (`stream: false`, `reasoning: { effort: "low" | "high" | "xhigh" }`) trên model hỗ trợ và đối chiếu `performance.jsonl` (`status: "ok"`, `hasEnvelope: true`, `breakdown.modelSelectMs > 0` khi có đổi model/effort).
  3. Với ChatGPT Plus/Pro, nếu có cửa sổ `Show Browser`, chụp ảnh xác nhận nhãn composer đổi khớp mức yêu cầu (ví dụ `low` → `6.2 Sol Instant`).

## 5. Kiểm Thử Skills E2E (Codex 2 nguồn + Assistant 1 nguồn)

Xác minh đồng thời 3 tầng: cấu hình UI (`GET /admin/skills`), luồng **Codex CLI** (hợp nhất skills dự án `.agents/skills/` từ Codex Host + skills đang bật trên `Ecosystem → Skills`), và luồng **Assistant API** (`POST /clients/assistant/v1/responses`, **chỉ** chứa skills trên `Ecosystem → Skills`):

```sh
# Tự tạo dự án tạm có `.agents/skills/qa-local-sentinel` (tự dọn sau khi chạy)
node .agents/skills/codex-hub-e2e-qa/scripts/qa-probe.mjs skills-e2e

# Chạy trên một dự án thật có `.agents/skills/`
node .agents/skills/codex-hub-e2e-qa/scripts/qa-probe.mjs skills-e2e --project /duong/dan/du-an

# Chỉ kiểm tra GET /admin/skills (không gọi AI live)
node .agents/skills/codex-hub-e2e-qa/scripts/qa-probe.mjs skills-e2e --skip-live
```

Tiêu chí **PASS**:
- **Check 1 (`GET /admin/skills`):** HTTP `200`, không rò skill `.system/` (`openai-docs`, `imagegen`, `skill-creator`, `skill-installer`).
- **Check 2 (Codex CLI):** có đủ skill cục bộ `.agents/skills/` của dự án, có đủ skills đang bật trên UI (khi tổng ≤ 25), không trùng tên, không có `.system/`.
- **Check 3 (Assistant API):** khi `assistant.json.skillsEnabled` bật thì thấy đủ skills đang bật trên UI; **không** rò skill riêng của dự án Codex, **không** có `.system/`.
- **Anti-bot guard:** nếu gặp `google.com/sorry` / *unusual traffic* / `CAPTCHA` → script dừng ngay với exit code `2` (không retry).
- **Telegram app thật:** phần API đã kiểm chứng đầy đủ danh sách và prompt Turn 1 của Assistant; chỉ cần mở bot Telegram gõ `/skills` để kiểm tra tay giao diện nút bấm inline trên điện thoại.

## 6. Kiểm Thử E2E Assistant Live (Provider Switch / Fork / Tool Call)

- **Kiểm chứng tool thật, tránh câu hỏi meta:** Yêu cầu AI gọi trực tiếp công cụ (ví dụ `session_search({ "limit": 3 })` hoặc `read_file` trên `Cargo.toml`). **Tránh** đặt câu hỏi meta bắt web AI trích nguyên văn hướng dẫn cầu nối (dễ bị Gemini chặn bằng `CannedRefusal`).
- **Kiểm tra phả hệ Fork (khi test `upToMessageId`):** Đối chiếu đủ 3 trường `parentThreadId`, `forkedFromMessageId`, `forkedFromModel` trên cả phản hồi `POST /admin/assistant/threads/:id/fork` và danh sách `GET /admin/assistant/threads`, đồng thời kiểm tra `forkedFromModel` phản ánh đúng model của tin nhắn cuối được copy (không lấy nhầm `last_model` của nhánh cha).
- **Hậu kiểm sau E2E trên `~/.codex-hub` thật:**
  1. **Giữ lại các thread test (gồm cả thread gốc lẫn thread fork)** — **không** tự động gọi `DELETE /admin/assistant/threads/:id` để user mở xem trực tiếp kết quả trên Desktop UI (chỉ xóa khi user yêu cầu rõ). Nên đặt tên/ID rõ ràng (ví dụ `qa-<tên>-<timestamp>`) để dễ phân biệt.
  2. Kiểm tra và gỡ các dòng thử nghiệm AI đã ghi qua `memory_manage` khỏi `~/.codex-hub/memory/notes.md` (giữ nguyên quyền `0600`).
  3. Kiểm tra `GET /healthz` về `activeTurns: 0` và `httpActiveTurns: 0`; nếu gặp profile web bị kẹt `"generating"`, gọi `POST /admin/cancel-turns` kèm Bearer token và ghi rõ tên profile kẹt trong báo cáo.
