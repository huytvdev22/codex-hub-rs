# 137 — Gemini Image trên Native WebView chỉ lấy preview `1344×756` (bỏ qua nút Download 2K) & lỗi `clickAttempted=false` trên React Base UI / Lexical mới

> **Trạng thái:** ⏳ Chờ User Test & Confirm  
> **Crate:** `hub-cdp`, `apps/hub-desktop/src-tauri`, `adapter-gemini`

## ⚡ TL;DR
- **Triệu chứng:** Khi tạo ảnh Gemini qua `browserEngine: "webview"`, ảnh lưu về thường chỉ là bản preview DOM (`1344×756`, ~`1.9 MB`), hoặc tải nhầm thumbnail `64×36` (~`4.9 KB` WebP) / plain-text URL `453` byte (`work.fife.usercontent.google.com/rd-gg-dl/...`); đồng thời tài khoản React Base UI / Lexical mới (`huytvdev26`) báo lỗi `clickAttempted=false` do kẹt overlay menu.
- **Nguyên nhân gốc rễ:** (1) `image.rs` trước đây bỏ qua nút Download trên WebView, mở popup `Aspect ratio` gây chồng overlay, thiếu nhãn tiếng Việt `"Lựa chọn khác"` / `"tùy chọn khác"` / `more_vert` + `"tải về"`, và chưa chờ `!isGenerating` trước khi bấm tải; (2) trên macOS `WKWebView`, `a.click()` sau >5s dễ bị chặn user-activation, trong khi endpoint Google Fife (`?alr=yes`) trả HTTP 200 plain-text chứa URL chuyển tiếp còn `build_full_size_image_candidate_urls` lại cắt mất hậu tố `=s0-d`/`=d-I` và thiếu kiểm tra magic bytes ảnh thật; (3) `perf-resource`, `fetch-clone`, `xhr` và `createObjectURL` ban đầu khớp nhầm ảnh preview (`=s1344-rw`, `=s64-w64-h64-rw`) thay vì URL tải 2K thật (`https://lh3.googleusercontent.com/gg-dl/...=d-I`).
- **Cách sửa:** Bỏ popup `Aspect ratio` (nối `Preferred aspect ratio: <ratio>.` vào prompt), chờ `!isGenerating` (`!stopVisible`, `data-turn-status`, `aria-busy`), bổ sung nhãn VI `"Lựa chọn khác"`/`more_vert`/`"tải về"`, cài hook tạm 5 kênh `window.__codexHubImgDlCap` kết hợp cầu nối `on_download` của Tauri v2, bảo toàn hậu tố `=s0-d`/`=d-I`, tự follow URL chuyển tiếp Fife `alr=yes`, bắt buộc kiểm tra magic bytes ảnh thật, lọc bỏ URL preview (`=s<n>`, `=w<n>`, `=h<n>`, `-rw`) và áp dụng ngưỡng `>= 100 KB` cho mọi kênh hook.

## Chi tiết thay đổi
1. **`crates/hub-cdp/src/{webview_bridge.rs,session.rs,downloads.rs,lib.rs}`:**
   - Thêm 4 phương thức proxy trên `NativeWebviewPage` / `CdpPageSession`: `block_downloads`, `allow_downloads_to`, `take_completed_download`, `has_download_started`.
   - Export `take_webview_completed_download` và `has_webview_download_started`.
2. **`apps/hub-desktop/src-tauri/src/webview_host.rs`:**
   - Thêm `WebviewDownloadState`, `resolve_safe_download_destination` (chống path traversal), và hook `.on_download(...)` cho worker window (fallback `pending_path` trên macOS nơi `Finished.path` luôn `None`).
   - Trong `build_webview_insert_text_js`: ưu tiên `paste` cho React Lexical (`!isQuill && !isProseMirror && expectedVisGain > 0`), thêm `__ensureCaret()` + `selectionchange`, bỏ dương tính giả ở `tryPaste()`, và thêm `tryBeforeInput()` (`insertFromPaste`).
   - Trong `TauriWebviewPage::press_key`: hỗ trợ `Backspace: 8` chống xóa đúp 2 ký tự trên Lexical.
3. **`crates/adapters/adapter-gemini/src/selectors.rs` & `crates/hub-cdp/src/human.rs`:**
   - Mở rộng `GEMINI_UPLOAD_AND_TOOLS_BUTTON`, `GEMINI_CREATE_IMAGE_MENU_ITEM`, `GEMINI_ASPECT_RATIO_CHIP`, gộp `GEMINI_GENERATED_IMAGE_DOWNLOAD_BUTTON` đồng bộ với `GEMINI_DOWNLOAD_FULL_SIZE_BUTTON`.
   - Thêm `selectionchange` và strategy `beforeinput_paste` trong `human.rs`.
4. **`crates/adapters/adapter-gemini/src/image.rs`:**
   - Thêm `build_prompt_with_aspect_ratio_hint` và xóa `select_aspect_ratio_if_available` để tránh chồng overlay popup (giữ đúng chiến lược repo cũ).
   - Chờ `!isGenerating` (`!stopVisible`, `data-turn-status === null || 'settled'`, không có `[aria-busy="true"]`) trước khi mở menu Download.
   - Nhận diện nút 3 chấm tiếng Việt (`"Lựa chọn khác"`, `"tùy chọn khác"`, `mat-icon[fonticon="more_vert"]`, text `more_vert`) và item `"tải về"`, kèm `scrollIntoView` + kiểm tra `elementFromPoint` trong viewport + fallback DOM full pointer click nếu menu vẫn mở sau `350ms`.
   - Cài hook tạm `window.__codexHubImgDlCap` bọc 5 kênh (`URL.createObjectURL`, anchor `click`/`dispatchEvent`, `window.fetch`, `XMLHttpRequest`, `window.open` + `performance.getEntriesByType('resource')`) và ưu tiên kiểm tra `on_download` trước trong vòng chờ.
   - Thêm `has_valid_image_magic_bytes`, `extract_fife_alr_redirect_url` (follow URL plain-text `?alr=yes` của Google Fife), `sanitize_image_url_for_log`; bảo toàn hậu tố `=s0-d`/`=s0-d-I` và ưu tiên URL gốc (`prefer_original = true`) cho `download_hook_remote`.
   - Áp dụng bộ lọc 2 chiều `!isPreviewSizeUrl` (loại bỏ `=s<n>`, `=w<n>`, `=h<n>`, `-rw`) + chỉ khớp URL tải thật (`/gg-dl/`, `upsampled_img`, `=s0-d`, `=d`/`=d-I`) và ngưỡng tối thiểu `>= 100_000` byte cho mọi kênh hook (`ready`, `remote_url`, `fetch-clone`, `xhr`, `createObjectURL`).
   - Bổ sung unit tests cho `build_prompt_with_aspect_ratio_hint`, `has_valid_image_magic_bytes`, `extract_fife_alr_redirect_url`, và giữ nguyên `=s0-d` / `=s0-d-I?alr=yes`.

## Kết quả kiểm thử thực tế (`hub-desktop` release, `browserEngine: "webview"`, `aspect_ratio: "16:9"`)
| Profile | Trước | Sau (lượt xác nhận cuối `task-1237` / `task-1239`) | Nguồn tải |
| :--- | :--- | :--- | :--- |
| **`huytvbackup1`** (React Base UI mới, `16:9`) | `1344 × 756` WebP mờ `1,500,994` B (`download_button_not_found=true` do Lightbox che nút `image-overflow-menu-button`) | **`2688 × 1512`, `8,478,818` B PNG (`8.09 MB`)**, `44.45s` (**gấp 4× số pixel**) | `more_options` (`download Tải xuống`) → `on_download` `bytes=8478818` **khớp tuyệt đối** `https://lh3.google.com/gg-dl/...=d-I` |
| **`huytvdev23`** (`16:9`) | `1344 × 756` PNG `2,224,368` B (`gg/...=d-I`) | **`1344 × 756`, `2,298,575` B PNG (`2.19 MB`)**, `17.86s` | `more_options` (`Download image`) → `download_button(more_options)` trực tiếp từ `on_download` (`bytes=2298575`) — **chứng minh giới hạn gốc gói tài khoản `huytvdev23` là `1344×756` PNG**, không phải lỗi app |
| **`huytv8895`** (VI, `16:9`) | `1344 × 756`, `~1.9 MB` (`dom_ready`), từng bỏ qua menu `"Lựa chọn khác"` | **`2688 × 1512`, `9,118,594` B PNG (`8.70 MB`)**, `29.31s` (**gấp 4× số pixel**) | `more_options` (`Tải hình ảnh xuống`) → `on_download` `bytes=9118594` **khớp tuyệt đối** `https://lh3.googleusercontent.com/gg-dl/...=d-I` |
| **`huytvdev27`** (EN, `16:9`, lượt trước) | `1344 × 756`, `1,954,239` B (`dom_ready`), chỉ đạt 2K `1/4` lượt | **`2688 × 1512`, `9,146,304` B PNG (`8.72 MB`)**, `31.61s` (**gấp 4× số pixel**) | `more_options` (`Download`) → `gg-dl/...=d-I` (`on_download` `success=true`) |
| **`huytvdev26`** (UI React Base UI mới) | Không bật được `Images`, `clickAttempted=false` | Đã bật `Deselect Create images`, chèn đủ `compLen=195`, nhưng vẫn kẹt portal `[role="menu"]` (`inertCount=2`) khi dùng synthetic JS event trên `WKWebView` | Ngoài phạm vi đợt sửa tải 2K này; chưa loop thêm theo chỉ định |

### Nhật ký diễn tiến xác minh chính (để tra cứu nhanh)
1. **Lượt `task-1069`:** Bỏ popup `Aspect ratio` + thêm `"Lựa chọn khác"` → cả 2 profile mở đúng `Tải xuống`/`Download` nhưng timeout về `1344×756` (hook cũ chỉ bọc `HTMLAnchorElement.prototype.click`).
2. **Lượt `task-1127` (`v2`):** Mở rộng hook 5 kênh → `perf-resource` bắt được kênh thật, lộ ra `huytvdev27` nhận `453` byte ASCII text URL `https://work.fife.usercontent.google.com/rd-gg-dl/...` (Google Fife `?alr=yes`) và thiếu kiểm tra magic bytes.
3. **Lượt `task-1171` (`v3`):** Thêm Fife redirect + magic bytes + giữ `=s0-d` → `huytv8895` đạt **`2688×1512` PNG (`9,946,564` B)** qua `gg-dl/...=d-I`, `huytvdev27` bị chốt sớm bởi preview `rd-gg-dl/...=s1344-rw` (`1344×756` WebP).
4. **Lượt `task-1202` (`final`):** Lọc `!isPreviewSize` ở `perf-resource` → lộ `fetch-clone` lọt thumbnail `64×36` WebP (`~4.9 KB`).
5. **Lượt `task-1237` (`verified`):** Áp dụng đồng bộ `!isPreviewSizeUrl` + `>= 100_000` byte cho mọi kênh hook → `huytv8895` & `huytvdev27` đạt **`2688×1512` PNG (~9.1 MB)**, `menuOpen=false`.
6. **Lượt `task-1485` (React Base UI `huytvbackup1` + đối chiếu `bytes=` `on_download`):** Đảo `More options` (`image-overflow-menu-button`, `more_horiz`, `[data-base-ui-portal]`) lên **trước** Lightbox, hỗ trợ `lh3.google.com`, ưu tiên chờ `on_download` trước `perf-resource`, và log `bytes=` tại `DownloadEvent::Finished` → **`huytvbackup1` tăng từ `1.4 MB` WebP mờ lên `2688×1512` PNG (`8,478,818` B)**, `huytv8895` **`2688×1512` PNG (`9,118,594` B)**, `huytvdev23` xác nhận file gốc `on_download` của tài khoản là **`1344×756` PNG (`2,298,575` B)**.
