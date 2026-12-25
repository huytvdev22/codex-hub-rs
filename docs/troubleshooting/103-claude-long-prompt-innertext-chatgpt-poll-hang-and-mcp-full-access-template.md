# 103 — Lỗi `innerText` cắt cụt prompt dài trên Claude (#38), treo polling ChatGPT (#39) & mẫu `[MCP KHẢ DỤNG]` mâu thuẫn `Full access` (#40)

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Phạm vi:** `hub-cdp`, `adapter-claude`, `adapter-chatgpt`, `hub-assistant`

## ⚡ TL;DR
- **Triệu chứng:** Claude báo lỗi giả `innerTextLen=5045 / textContentLen=34015` khi gửi prompt dài (~34KB) và không bấm gửi (#38); ChatGPT đã trả lời xong nhưng app treo chờ đến timeout 180s (#39); khi bật `Full access`, khối `[MCP KHẢ DỤNG]` vẫn ghi `"phiên này không bật công cụ chạy shell hay sửa file cục bộ"` (#40).
- **Nguyên nhân gốc rễ:** (1) `read_selector_state` ưu tiên cứng `innerText` (bị Chromium/WebView2 cắt ở phần ngoài khung nhìn khi ProseMirror bật `content-visibility: auto`) thay vì đối chiếu thêm `textContent`; (2) `adapter-chatgpt` chỉ query `[data-markdown-text-style="assistant-message"]`, không check `isVis` nút Stop, không lưu `last_assistant_message_id`/`last_assistant_text_sig` và cuộn liên tục khi đếm `stable_cycles`; (3) `McpToolCatalog::build_instruction_block` hardcode câu từ chối shell bất kể `effective_allow_exec`.
- **Cách sửa:** (1) Bổ sung `composer_candidates_match` kiểm tra cả `innerText` lẫn `textContent` và dùng `Math.max` độ dài composer ở `read_*_submit_state`; (2) ưu tiên `[data-message-author-role="assistant"]`, theo dõi `last_msg_id`/`last_text_sig`, chỉ coi `generating` khi Stop hiển thị && Send chưa bật && chưa có nút Copy ở turn cuối, chỉ scroll khi đang sinh/đổi độ dài và chốt nhanh ở `2` cycles khi đã có Copy (kèm kiểm tra `isVis` nút Stop cho Claude); (3) thêm `build_instruction_block_for_mode(allow_exec, has_read_file)` và nối dây từ `hub-assistant/src/lib.rs`.

## Chi tiết thay đổi

### 1. Card Trello #38 — Prompt dài trên ProseMirror bị `innerText` cắt cụt
- `crates/hub-cdp/src/human.rs`:
  - Thêm `text_content: String` (`#[serde(default)]`) vào `SelectorReadState` và trả `textContent` trong `read_selector_state`.
  - Thêm hàm thuần `composer_candidates_match(inner_value, text_content, expected)` thay cho kiểm tra chỉ `inner_value` ở 3 điểm trong `insert_text` và `assign_value_fallback`.
  - Kiểm tra composer rỗng trong `clear_selector_value` dựa trên cả `value` lẫn `text_content` (và `Math.max(innerText, textContent)` trong JS).
  - Thêm unit test `composer_candidates_match_handles_virtualized_inner_text_truncation`.
- `crates/adapters/adapter-claude/src/lib.rs` & `crates/adapters/adapter-chatgpt/src/lib.rs`:
  - Đổi `composerTextLen` thành `Math.max((comp.innerText || '').trim().length, (comp.textContent || '').trim().length)`.

### 2. Card Trello #39 — ChatGPT trả lời xong nhưng app treo không trích xuất
- `crates/adapters/adapter-chatgpt/src/selectors.rs`:
  - Thêm `CHATGPT_ASSISTANT_ROLE_MESSAGE = "[data-message-author-role=\"assistant\"]"`.
- `crates/adapters/adapter-chatgpt/src/turn_steps.rs` (+ `saved_mode.rs`, `temporary_mode.rs`, `lib.rs`):
  - Dùng helper JS `js_query_chatgpt_assistant_messages` ưu tiên `[data-message-author-role="assistant"]`, fallback sang `[data-markdown-text-style="assistant-message"]` đồng nhất ở `wait_for_existing_conversation_hydrated`, `read_chatgpt_submit_state`, `probe_temp_dom`, `read_dom_baselines`, `poll_and_extract_step` và bước bấm nút Copy.
  - Mở rộng `ChatGptDomBaselines` thêm `last_assistant_message_id` và `last_assistant_text_sig`.
  - Tách 2 hàm thuần có unit test: `is_chatgpt_new_assistant_message` và `is_chatgpt_poll_generating`.
  - Chỉ gọi `__codexScrollToBottom(last)` khi đang sinh hoặc độ dài đổi; ưu tiên trích HTML từ node markdown con (lọc bỏ khối thought/reasoning); chốt vòng lặp sau `2` cycles khi turn cuối đã hiện nút Copy (hoặc `3` cycles nếu chưa thấy).
- `crates/adapters/adapter-claude/src/turn_steps.rs`:
  - Kiểm tra `isVis(el)` cho nút Stop trong `poll_and_extract_step` và tính `len` bằng `Math.max(innerText, textContent)`.

### 3. Card Trello #40 — Khối `[MCP KHẢ DỤNG]` mâu thuẫn khi bật `Full access`
- `crates/hub-assistant/src/mcp_runtime.rs`:
  - Thêm `build_instruction_block_for_mode(&self, allow_exec: bool, has_read_file: bool)` cho 3 trạng thái rõ ràng (`Full access`, `read_file + MCP`, `MCP-only`); giữ `build_instruction_block` làm wrapper tương thích ngược `(false, false)`.
  - Bổ sung assertion kiểm tra cả 3 chế độ trong `sanitizes_wire_name_builds_compact_block_and_enforces_policy`.
- `crates/hub-assistant/src/lib.rs`:
  - Gọi `mcp_catalog.build_instruction_block_for_mode(effective_allow_exec, enable_tools_mode)`.

## Tự kiểm thử
- **Cổng kiểm định & Build:** `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo test --manifest-path apps/hub-desktop/src-tauri/Cargo.toml` (6/6), `npm run build` (`1.63s`), `cargo build --release` (`1m 50s`) → tất cả exit `0`.
- **UI Desktop (`cua-driver`):** Kiểm tra trực quan Light Mode & Dark Mode (đã khôi phục về Light Mode): icon **Settings** nằm ngay dưới 3 nút (`Chat`, `Giám sát`, `Assistant`) trên rail trái, thanh active indicator đồng nhất, `rail-footer` còn đúng 2 nút (đổi theme + `VI`).
- **E2E live (`scratch/e2e-trello-38-39.mjs`, tổng `42s`):**
  - **Card #38 (Claude `hieuclaudpro`):** Gửi tin nhắn `31.177` ký tự qua Assistant Desktop → PASS (`11.320ms`, `extractionSource=clipboard-copy`, trả đúng `DA_NHAN_DU_35K_OK`; lưu ý lớp Assistant tự rút gọn đoạn giữa tin nhắn user thành `[Rút gọn ngữ cảnh]` nên case `innerText` bị cắt 5KB vs `textContent` 34KB được khóa chặt thêm bằng unit test `composer_candidates_match_handles_virtualized_inner_text_truncation`).
  - **Card #39 (ChatGPT `hieupro`):** Multi-turn + codeblock JSON → T1 PASS (`20.527ms`, `cid=6b2e2b8d-...`), T2 PASS (`8.488ms`, `sameCid=true`, `hasCode=true`, `extractionSourceT2=dom-markdown`, trả đúng `{"test_code": "CGPT_POLL_39"}`, không còn treo 180s).
  - **Card #40 (`[MCP KHẢ DỤNG]`):** Đã xác minh đủ 3 chế độ (`allow_exec=true`, `allow_exec=false + has_read_file=true`, `allow_exec=false + has_read_file=false`) qua unit test `sanitizes_wire_name_builds_compact_block_and_enforces_policy`.
  - Đã dọn sạch 2 thread test tạm (`HTTP 200`).

### 4. Bản vá bổ sung thực địa cho ChatGPT (Chọn Model/Thinking `6.2 Sol` & trích xuất `</> Markdown` / `clipboard-copy`)
- **Triệu chứng user phản ánh:** Chọn `chatgpt/gpt-6.2-sol` + `medium` bị sai/không đổi được mức Thinking, và khi ChatGPT trả lời xong bằng hộp `</> Markdown`, phía Codex không lấy được sạch nội dung dẫn tới báo lỗi giao thức / retry (kèm treo tạm thời khi bật `useSavedChats: false`).
- **Nguyên nhân gốc rễ:**
  1. `normalize_chatgpt_short_version_label` chỉ gắn tiền tố `GPT-` cho chuỗi thuần số/dấu chấm nên nhãn mới `"6.2 Sol"` / `"6.2 Sol Instant"` lệch với `"gpt-6.2-sol"`, làm mở thừa `viewToggle` & submenu `Legacy models`.
  2. `ensure_chatgpt_slider_effort` lấy `track = row || ...` (toàn chiều rộng dòng menuitem) **và** `TauriWebviewPage::click_at` gọi `rawEl.closest('..., [role="menuitem"], ...')` leo lên menuitem rồi `.click()`, làm đóng sập Radix Menu thay vì kéo `[role="slider"]`.
  3. Clipboard salvage chỉ được cài trước khi Copy chứ không cài từ `DocumentStart` trên worker WebView, và `html_to_clean_markdown` (`htmd`) khi gặp cấu trúc `<pre><div><div>Markdown</div><div><code>...</code></div></div></pre>` của ChatGPT làm rớt sạch `\n`, biến cả khối thành 1 dòng inline code `` Markdown\n\n`[[RESP]] ... [[/RESP]]` ``.
  4. `ensure_chatgpt_temporary_active` chưa kiểm tra nhãn `"turn off"` / `"tắt"` / banner đã active trước khi bấm.
- **Cách sửa:**
  - `crates/adapters/adapter-chatgpt/src/model_discovery.rs`: chuẩn hóa nhãn ngắn bắt đầu bằng chữ số (`"6.2 Sol"` → `"GPT-6.2 Sol"`), so khớp không phân biệt tiền tố `gpt-`, fast-path giữ nguyên Simple View nếu model đã khớp, ưu tiên điều khiển `[role="slider"]` bằng bàn phím `ArrowLeft`/`ArrowRight` (fallback pointer events trên `track` con / `dots`, không click `[role="menuitem"]`), gia cố `close_chatgpt_menus` và thêm log xác nhận `trigger_after`.
  - `apps/hub-desktop/src-tauri/src/webview_host.rs`: chặn `.closest('[role="menuitem"]')` trong `click_at` khi mục tiêu nằm trong `[role="slider"]`/`[data-reasoning-slider="true"]`, bổ sung `pointerId: 1, isPrimary: true`, và cài `hub_cdp::build_clipboard_salvage_script(true)` ngay từ `initialization_script` cho worker WebView.
  - `crates/hub-protocol/src/markdown.rs`: thêm `normalize_pre_code_blocks_for_htmd` + `convert_html_preserving_pre_blocks` bóc header/div bọc quanh `<code>` trong `<pre>` và tự nâng fence 4-backtick khi chứa ```` ``` ```` hoặc `[[RESP]]`.
  - `crates/adapters/adapter-chatgpt/src/{turn_steps.rs,lib.rs,temporary_mode.rs}`: mở rộng `findTurnContainer`, lọc nút Copy trong `.cm-editor`/`.contain-inline-size`, bắn đủ pointer+mouse event khi bấm Copy, bảo toàn `.cm-content` CodeMirror, ưu tiên DOM Markdown khi clipboard bị gộp mất `\n`, và chống bấm tắt nhầm Temporary Chat.
- **Tự kiểm thử bổ sung:**
  - Cổng `fmt`, `clippy -D warnings`, `cargo test --workspace` (`adapter-chatgpt` 17/17, `hub-protocol` 48/48 + 3/3 golden parity), `src-tauri` (6/6), `cargo build --release` (`1m 57s`) → exit `0`.
  - E2E live trên `chatgpt/hieupro` (`useSavedChats: false`, đúng cài đặt user): **4/4 lượt đều `attempts=1` (`0` retry) & `extractionSource=clipboard-copy`**:
    - Assistant Ephemeral `gpt-6.2-sol` + `medium`: PASS (`18.839ms`, `modelSelectMs=1210`).
    - Thinking Switch `low` → `high`: `low` PASS (`15.532ms`, `modelSelectMs=2293`, `OK_LOW`), `high` PASS (`8.629ms`, `modelSelectMs=1614`, `OK_HIGH`).
    - Codex `/v1/responses` + Tool Call + `medium`: PASS (`16.267ms`, `modelSelectMs=1215`, giữ nguyên newline `[[RESP]]`/`[[STEP]]`/`[[CALL]]`, trả đúng `exec_command` `cmd="pwd"`).
  - Xác nhận trực quan trên ảnh chụp cửa sổ `Codex Hub — chatgpt/hieupro`: thanh trên hiện `Temporary chat`, composer dưới hiện đúng **`Medium`** (đã tự chuyển từ `High` về `Medium`).
  - Hậu kiểm `/healthz`: `ok: true`, `activeTurns: 0`, `defunct: 0`, `rustMB: 181.4 MB`.
