# Chặng 5 — Multi-Adapter Expansion (`codex-hub-rs`)

> Trạng thái: **✅ Hoàn tất**

## 1. Phạm vi đã triển khai

### 1.1 Capability Traits (`crates/hub-core`)
- Bổ sung `ImageReferenceInput` và các trường tùy chọn `#[serde(default)]` (`aspect_ratio`, `reference_images`, `model_slug`) cho `ImageTurnInput`.
- Bổ sung `SpeechSpeakerConfig` và các trường tùy chọn `#[serde(default)]` (`temperature`, `speakers`) cho `SpeechTurnInput`.

### 1.2 Gemini Image (`crates/adapters/adapter-gemini`)
- Bổ sung các selector chế độ `Create image` / `Tạo hình ảnh` (EN/VI), chip tỉ lệ khung hình (`1:1`, `16:9`, `9:16`, `4:3`, `3:4`), đính kèm ảnh tham chiếu in-memory (`DataTransfer`), và trích xuất ảnh (`data:` URL / `fetch` / `<canvas>`).
- Hiện thực `ImageGenerationProvider for GeminiAdapter` tại `src/image.rs` + unit tests + live Chrome mock test (`live_mock_gemini_image_generation_end_to_end`).

### 1.3 5 Adapter Crates độc lập dưới `crates/adapters/`
| Crate | Provider | Khả năng chính | Trạng thái kiểm thử |
| :--- | :--- | :--- | :--- |
| `adapter-chatgpt` | ChatGPT Web (`chatgpt.com`) | ProseMirror composer, Radix model picker, auth/Cloudflare/quota guard, copy salvage | Unit test PASS *(chưa đăng nhập tài khoản thật trên máy)* |
| `adapter-claude` | Claude Web (`claude.ai`) | Streaming observer, model selector, copy salvage, Cloudflare/usage-limit guard | Unit test PASS *(chưa đăng nhập tài khoản thật trên máy)* |
| `adapter-ai-studio` | Google AI Studio (`aistudio.google.com`) | Fast DOM insert tránh treo `cdkTextareaAutosize`, tách `thought-panel`, `SpeechSlotPool` (tối đa 3 slot song song) + `SpeechSynthesisProvider` | Unit test + concurrency test PASS *(chưa đăng nhập tài khoản thật trên máy)* |
| `adapter-duck-ai` | Duck.ai (`duck.ai`) | Dismiss location card, model discovery, quota detection, copy salvage | Unit test PASS *(chưa đăng nhập tài khoản thật trên máy)* |
| `adapter-m365` | M365 Copilot (`m365.cloud.microsoft`) | Fluent editor selector, quota guard EN/VI chống false-positive, strip prefix `"Copilot said:"` | Unit test PASS *(chưa đăng nhập tài khoản thật trên máy)* |

### 1.4 Engine, API, CLI & Desktop Control Center
- **`hub-turn-engine`**: Đăng ký mặc định `<provider>/auto` cho cả 6 providers (`gemini/auto` luôn giữ vị trí đầu tiên index `0`), bổ sung `generate_image` và `synthesize_speech` (không khóa toàn cục cho phép TTS song song).
- **`hub-api`**: Bổ sung 3 endpoint mới kèm `#[utoipa::path]` và test khớp 100% OpenAPI `3.0.3`:
  - `POST /v1/images/generations`
  - `POST /v1/images/edits` (hỗ trợ cả JSON base64 lẫn `multipart/form-data`)
  - `POST /v1beta/models/{model_and_method}` (tương thích Gemini TTS `generateContent` / `streamGenerateContent`)
- **`hub-cli` & `apps/hub-desktop/src-tauri`**: Đăng ký đầy đủ cả 6 adapters (Text, Discovery, Limits, Gemini Image, AI Studio Speech).
- **Desktop UI**: Mở khóa đủ 6 providers trong `SetupPage.tsx`, bổ sung chọn provider fetch model & bật/tắt provider trong `ModelsPage.tsx`.

## 2. Kết quả kiểm định
- `cargo fmt --all -- --check`: PASS
- `cargo clippy --workspace --all-targets -- -D warnings`: PASS (0 warnings)
- `cargo test --workspace`: PASS (gồm cả 2 live Chrome mock tests cho Gemini Text & Gemini Image, concurrency test của `SpeechSlotPool`, OpenAPI `3.0.3` parity test và media E2E tests)
- `apps/hub-desktop`: `npm run build` PASS (`879ms`)
- `apps/hub-desktop/src-tauri`: `cargo clippy --all-targets -- -D warnings` PASS (0 warnings)
