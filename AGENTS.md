# Quy Tắc Hoạt Động Của Agent (`codex-hub-rs`)

> Tài liệu này là kim chỉ nam bắt buộc cho Antigravity và mọi coding agent làm việc trên **`codex-hub-rs`**.

## 1. Thứ tự nạp ngữ cảnh đầu phiên (Zero-Re-Research)
Mỗi phiên mới **bắt buộc** đọc theo thứ tự sau trước khi đề xuất hoặc sửa code:
1. [AGENTS.md](./AGENTS.md) — quy tắc, kiến trúc và cổng kiểm định.
2. [ARCHITECTURE.md](./ARCHITECTURE.md) — sơ đồ crate, API contract, error taxonomy và luồng dữ liệu.
3. [DESIGN.md](./DESIGN.md) — design tokens, bố cục UI Desktop Tauri v2, CLI UX.
4. [docs/plans/ROADMAP.md](./docs/plans/ROADMAP.md) — chặng hiện tại và mục tiêu kế tiếp.
5. [docs/troubleshooting/README.md](./docs/troubleshooting/README.md) — tiền sử lỗi đã gặp.
6. [docs/architecture/LONG_TASK_HARNESS.md](./docs/architecture/LONG_TASK_HARNESS.md) — khung 10 bất biến xử lý tác vụ dài (`INV-01` → `INV-10`).

Không cần quay lại nghiên cứu repo TypeScript/Electron cũ (`../codex-chatgpt-web`) trừ khi cần đối chiếu chi tiết selector DOM của một adapter mới chưa port.

## 2. Quy trình Troubleshooting bắt buộc
1. Tra cứu [docs/troubleshooting/README.md](./docs/troubleshooting/README.md) trước khi điều tra hoặc sửa lỗi tương tự.
2. Sau mỗi lần fix lỗi, **bắt buộc** tạo file `docs/troubleshooting/XXX-<ten-loi>.md` và thêm 1 dòng vào bảng index.
3. Định dạng ngắn gọn tối ưu cho AI đọc nhanh: mở đầu bằng `⚡ TL;DR` đúng 3 dòng (**Triệu chứng**, **Nguyên nhân gốc rễ**, **Cách sửa**).
4. Đặt trạng thái ban đầu là `⏳ Chờ User Test & Confirm`; chỉ đổi sang `✅ Đã Confirm` khi user xác nhận.

## 3. Ngôn ngữ & Môi trường
- 100% phản hồi, lập kế hoạch, commit message và release notes bằng **Tiếng Việt**.
- Máy user **không có Python**. Mọi script phụ trợ chỉ viết bằng Rust CLI (`codex-hub`) hoặc Node.js (`.mjs`/`.js`).
- Không tác động dữ liệu `~/.codex-m365-copilot` của bản Electron cũ. Dự án này luôn dùng **`~/.codex-hub`** (hoặc biến môi trường `CODEX_HUB_HOME`).

## 4. Tư duy phản biện & Đồng hành
- Không thực hiện lệnh một cách máy móc. Nếu yêu cầu mơ hồ, mâu thuẫn kiến trúc hoặc có phương án tốt hơn rõ rệt về hiệu năng/độ ổn định/bảo mật, hãy thẳng thắn phản biện kèm lý do và giải pháp đề xuất trước khi sửa code.

## 5. Kiến trúc Rust thực dụng (Pragmatic Rust Architecture)
- Tách crate theo ranh giới domain rõ ràng. Hai workspace gốc và `apps/hub-desktop/src-tauri` giữ `target/` riêng để khớp `.github/workflows/release.yml` (cấm ép `target-dir` toàn cục trong `.cargo/config.toml`).
- Dùng **Capability Traits** đúng chỗ trong `crates/hub-core`:
  - `WebTextTurnProvider` (mọi web adapter)
  - `ModelDiscoveryProvider` & `UsageLimitProvider`
  - `ImageGenerationProvider` (Gemini Image, ...)
  - `SpeechSynthesisProvider` (AI Studio TTS — không ép adapter khác phải implement stub)
  - `BrowserSurfaceHost` (trừu tượng hóa `ManagedChromeHost` và backend tương lai)
- Lỗi domain dùng `thiserror` (`HubError`). **Cấm** `.unwrap()` / `.expect()` trên dữ liệu đầu vào, mạng, file hay DOM trong code runtime (chỉ cho phép trong unit/integration test hoặc `OnceLock`/`Regex` hằng số tĩnh đã kiểm chứng).
- Crate `regex` của Rust **không hỗ trợ** backreference (`\1`) và lookaround (`(?=...)`, `(?<=...)`). Ưu tiên viết bộ quét chuỗi/dòng tường minh `O(n)` cho parser Markdown/XML.
- Khi thêm cờ cấu hình trong `HubConfig` hoặc trường mới trong model SQLite, bắt buộc nối dây runtime xuyên suốt cả 3 entrypoint (`hub-cli`, `apps/hub-desktop/src-tauri`, và hot-reload trong `hub-api/src/admin_extra.rs`) cùng mọi DTO liên quan (`assistant_chat_routes` + `ecosystem_routes`) — cấm tạo công tắc UI Settings chỉ lưu JSON mà chưa nối logic xử lý.

## 6. Chiến lược Prompt cho Web Chatbot
- Các web AI (Gemini, ChatGPT, Claude, AI Studio, Duck.ai, M365 Copilot) **không phải API thuần** — chúng luôn có system prompt gốc của nền tảng.
- **KHÔNG** viết prompt kiểu system prompt API áp đặt danh tính (*"Bạn là trợ lý chạy trên máy..."*).
- Luôn viết theo ngôi **"mình – bạn"** tự nhiên, **User-first ở Turn 1**: nhờ chatbot bọc toàn bộ phản hồi trong ĐÚNG 1 codeblock 4-backtick ```` ````markdown ... ```` ```` chứa cặp `[[RESP]]`...`[[/RESP]]` (bên trong có `[[CALL]]`, `[[PATCH]]...[[/PATCH]]` và `[[STEP]]` nếu cần checklist tiến độ) để ứng dụng cục bộ chạy hộ rồi gửi lại `[[RESULT]]` (nói rõ không giới hạn số lượt) — giữ nguyên raw Markdown, link tương đối và không để từng web AI tự render HTML/widget khác nhau.

## 7. An toàn CDP Click, Dual-UI, Submit & Thinking đa gói
- Khi kiểm tra post-condition (`read_state`) cho dropdown/menu dễ tự đóng (detach khỏi DOM ngay sau click), bắt buộc evaluate ở mức `Page` (`document`) kèm timeout ngắn tường minh — không giữ handle phần tử dễ detach.
- Mọi Web Adapter phải hỗ trợ **Dual-UI** khi nhà cung cấp A/B rollout song song giao diện cũ/mới (ví dụ Gemini: Angular/Quill cũ + React Base UI/Lexical mới) và nhãn giao diện song ngữ **EN/VI**.
- **Verified Submit & chống gửi đúp:** Mọi adapter phải bắt buộc `click_attempted == true` mới xác nhận đã gửi (loại trừ trường hợp prompt dài thành Pasted Chip làm composer rỗng); scope selector nút `Stop` trong `form` và chỉ báo busy khi `stop_visible && !send_visible_enabled`; không đánh dấu giả `SignedIn` khi chưa thấy dấu hiệu đăng nhập/composer thật.
- **Model / Thinking đa gói theo từng tài khoản:** Không hardcode mức reasoning chung cho cả provider; phải dò control thật theo gói (Free/Plus/Pro) trước khi đóng/chuyển chế độ menu (ví dụ ChatGPT: `Think` pill `aria-pressed` cho Free vs thanh trượt ngang `[role="slider"]` 4 nấc cho Plus/Pro trước khi bấm `viewToggle`; Claude: submenu `Effort` trong `model-selector-dropdown`, hỗ trợ cả `"max"`/`"extra"` cho `xhigh`) và luôn truyền `input.reasoning_effort` vào bước chọn capability.
- **Phím mũi tên trên Native WebView:** `TauriWebviewPage::press_key` bắt buộc duy trì `keyCodeMap` đầy đủ (`Enter`, `Escape`, `ArrowLeft/Up/Right/Down`, `Home`, `End`) để điều khiển slider/menu tương thích React/Radix/Base UI.

## 8. Đồng bộ OpenAPI 3.0.3 (Một nguồn chân lý)
- Khi triển khai `crates/hub-api` (Chặng 3+), mọi HTTP route và request/response schema bắt buộc khai báo bằng `utoipa::ToSchema` + `#[utoipa::path]`.
- Với route nhận/trả tệp nhị phân (`axum::body::Bytes` không implement `ToSchema`), bắt buộc khai báo tường minh `request_body(content = Vec<u8>, content_type = "application/octet-stream", ...)` trong `#[utoipa::path]`; mọi metadata header tùy chỉnh cần đọc từ WebView phải thêm vào `CorsLayer::expose_headers`.
- Bắt buộc có test tự động kiểm tra `/openapi.json` hợp lệ chuẩn OpenAPI 3.0.3 và khớp 100% route đã đăng ký trong Axum router.

## 9. Tối ưu hiệu năng dựa trên số đo (Measure-First) & Bảo vệ tài nguyên M1 16GB
- Không kết luận tối ưu thành công chỉ từ unit test. Luôn đo breakdown timing (`acquire_ms`, `cdp_connect_ms`, `model_select_ms`, `time_to_submit_ms`, `total_turn_ms`) vào `performance.jsonl` trước và sau khi sửa.
- Giữ `.cargo/config.toml` với `jobs = 4` trên máy M1 16GB để tránh tranh chấp RAM/swap.
- Chống phình `target/debug` trên ổ đĩa: giữ `[profile.dev] debug = "line-tables-only"` và `[profile.dev.package."*"] debug = false` ở cả `Cargo.toml` gốc và `apps/hub-desktop/src-tauri/Cargo.toml` (**cấm** đặt `split-debuginfo = "unpacked"` vì lỗi CI Windows MSVC).
- Truyền tải & đóng gói tệp nhị phân lớn (`.codexprofiles`, backup, media): **cấm** dùng JSON Base64 kèm `Uint8Array.from(atob(...))` hoặc vòng lặp `String.fromCharCode` trong WebView (gây OOM/Swap). Bắt buộc dùng `application/octet-stream` (`res.blob()` + trì hoãn `revokeObjectURL`, gửi raw `File` body, mật khẩu UTF-8 qua header Base64, nén/giải nén trong `tokio::task::spawn_blocking`), đóng gói `user-data/` Chrome theo **allowlist phiên đăng nhập** (trần kích thước tệp đơn lẻ), stream ZIP bằng `std::io::copy` và mã hóa in-place (`encrypt_in_place_detached`).

## 10. Cổng kiểm định bắt buộc trước khi commit / đóng chặng
Mọi lệnh phải thoát exit code `0`:
```sh
export PATH="$HOME/.cargo/bin:$PATH"
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```
Khi có sửa `apps/hub-desktop` (FE hoặc `src-tauri`), bắt buộc chạy thêm:
```sh
(cd apps/hub-desktop && npm run build)
cargo fmt --manifest-path apps/hub-desktop/src-tauri/Cargo.toml --all -- --check
cargo clippy --manifest-path apps/hub-desktop/src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path apps/hub-desktop/src-tauri/Cargo.toml
```

## 11. Quy tắc Git & Release Notes
- Commit message bằng **Tiếng Việt**, ngắn gọn, đúng phạm vi thay đổi.
- Mỗi bản release đính kèm **release notes Tiếng Việt** cô đọng (tính năng mới, lỗi đã sửa, cải thiện hiệu năng/kiến trúc — không quá dài, không quá sơ sài).
- Trước khi commit, luôn kiểm tra `git status` và `git diff` để nhận diện thay đổi từ phiên làm việc song song: chỉ `git add` đích danh các file thuộc phạm vi task hiện tại (cấm `git add -A` / `git commit -a` hay `git restore` / `git stash` lên file ngoài phạm vi khi chưa được user yêu cầu).

## 12. Bảo mật dữ liệu
- Không ghi cookie, token, mật khẩu hoặc prompt thật vào log/fixture test.
- Mọi fixture trong `fixtures/` chỉ dùng dữ liệu tổng hợp (synthetic).
- Thư mục dữ liệu `~/.codex-hub` và các file cấu hình luôn ghi atomic với quyền `0700` (dir) / `0600` (file) trên Unix.

## 13. Chuẩn UI Desktop Settings & Design Tokens (`apps/hub-desktop`)
- Ưu tiên bố cục phẳng (`.settings-section`, `.settings-row`, segmented sub-tabs `.asst-settings-tabs`), **không dùng `<input type="checkbox">` thô** (luôn dùng `.ui-switch`) và không lồng `.card` trong `.card`.
- Mọi overflow menu (`⋯`), context menu và modal đều render qua `createPortal(..., document.body)` (`.thread-ctx-menu`, `.ws-modal-backdrop`) kèm clamp mép viewport để không bị cắt bởi `overflow: hidden`.
- Chip/toggle đang chọn phải tương thích tốt với theme đơn sắc (Monochrome/Graphite): phân biệt bằng dấu tích + nền `--primary-soft` + viền mảnh `1px solid color-mix(in srgb, var(--primary) 35%, var(--border))` (tránh viền `1.5px+ solid var(--primary)` gây nặng mắt).
- Chỉ dùng token thật trong `tokens.css` (`--bg-elevated`, `--bg-code`, `--primary`, `--danger`) và class badge thật (`ready`, `warning`, `error`, `neutral`) — cấm biến/class chết (`--color-bg-elevated`, `--color-accent`, `--color-danger`, `.badge.ok`/`.warn`/`.danger`).
- Khi mention file hoặc đoạn code trong Chat (`@file`, `@file:L1-L2`), chỉ đính kèm tham chiếu (reference-only), không đổ thẳng toàn bộ nội dung file vào prompt để tránh tràn ngữ cảnh.
- Trước khi sửa hoặc thiết kế mới giao diện FE (`apps/hub-desktop`), **bắt buộc** dựng mockup UI (ưu tiên HTML tương tác) gửi user xem và chốt bố cục/trải nghiệm trước khi viết code triển khai (trừ các sửa nhỏ mang tính kỹ thuật như sửa typo, lỗi CSS vỡ layout đơn lẻ hoặc token màu).
- **Tư duy UX Desktop bản địa:**
  - Icon Xuất/Nhập tệp dùng đúng chiều ứng dụng Desktop (`FileOutput` = xuất ra, `FileInput` = nhập vào) thay vì `Download`/`Upload` kiểu web.
  - Mọi menu/popover `.thread-ctx-menu` mới phải gắn `onContextMenu={(e) => e.preventDefault()}` để không lộ menu chuột phải trình duyệt (`Reload`/`Inspect`). Không gỡ bộ chặn toàn cục `DesktopContextMenu.tsx`.
  - Với chuỗi ternary đổi loại `<button>` hành động tại cùng vị trí DOM (vd `Hoàn tất` / `Sign in` / `Show Browser`), bắt buộc gắn `key` riêng từng nhánh (và guard ngắn khi chuyển từ trạng thái bất đồng bộ) để React không tráo `onClick` ngay dưới con trỏ chuột.

## 14. Quy trình Tự kiểm thử UI & Bảng Trello dự án
- Sau khi sửa UI Desktop, chủ động chạy cổng kiểm định + `cargo build --release`, khởi động lại `hub-desktop` và tự kiểm thử trực quan cả **Light & Dark Mode** bằng `cua-driver` (không cần hỏi lại user). Trước khi đổi theme để test, hãy đọc & lưu lại `GET /admin/ui-state` và **khôi phục nguyên trạng** toàn bộ preset gốc của user (`themeMode`, `accent`, `surface`, `font`, `fontScale`, `language`) sau khi test xong.
- Khi tự kiểm thử E2E Assistant live, **không tự động xóa các thread test tạm (hoặc thread fork)** — mặc định giữ nguyên để user mở xem trực tiếp trên Desktop UI (chỉ xóa khi user yêu cầu rõ).
- Khi user yêu cầu kiểm tra/xử lý thẻ Trello cho `codex-hub-rs`, chỉ tập trung board **`opensource`**, list **`codex-hub`** (xử lý & tự test xong thì chuyển thẻ sang **`chờ review`**).

## 15. Đồng bộ Kiến trúc & Tự nhận thức (`hub_self`) khi thêm/đổi tính năng
- Khi thêm/đổi cờ cấu hình `HubConfig`, tùy chọn giao diện, System MCP, công cụ nội bộ hoặc quy tắc vận hành: **bắt buộc** cập nhật đồng thời `crates/hub-assistant/src/self_tools.rs` (`hub_help` + `hub_control`) và `assets/builtin-skills/codex-hub-guide/SKILL.md` để chính Codex Hub luôn tự hiểu đúng về bản thân.
- Khi thêm/đổi crate, giao thức, nhóm route HTTP/SSE/WS mới hoặc cấu trúc thư mục `~/.codex-hub/`: **bắt buộc** cập nhật [ARCHITECTURE.md](./ARCHITECTURE.md).
- Khi thêm/đổi preset giao diện (`accent`/`surface`/`font`/`fontScale`), design tokens, cấu trúc màn hình chính hoặc chuẩn tương tác Desktop: **bắt buộc** cập nhật [DESIGN.md](./DESIGN.md).
