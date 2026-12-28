---
name: diagnostics-analyzer
description: >-
  Tra cứu và phân tích nhanh bản ghi Diagnostics (`rp_...`, `response-parse.jsonl`,
  `turn-traces`, `limits-state.json`, `quota-cycles.json`) của `codex-hub-rs`
  bằng các script Node.js có sẵn. Dùng khi user gửi ID bản ghi `rp_...`, `traceId`,
  báo lỗi browser/protocol/quota như `MISSING_RESPONSE_ENVELOPE`, `protocol_error`,
  lỗi chèn prompt, hoặc cần kiểm tra `rawResponse` vs `extractedResponse` và
  timing breakdown từng attempt.
---

# Diagnostics Analyzer (`codex-hub-rs`)

Skill này port từ bản Electron cũ và **chỉnh lại 100% theo đường dẫn & JSON schema thật của `codex-hub-rs`**, chạy thuần bằng Node.js (`.mjs`, không cần Python).

## 1. Vị trí dữ liệu mặc định

- Thư mục gốc: `$CODEX_HUB_HOME` hoặc mặc định `~/.codex-hub` (Windows: `%USERPROFILE%\.codex-hub`)
- Unified Turn Diagnostics Log: `<root>/logs/response-parse.jsonl` (và bản `.1` nếu có)
- Turn Traces (kèm breakdown & attempts): `<root>/logs/turn-traces/<trace_id>.json`
- Trạng thái hạn mức / failover / chu kỳ quota: `<root>/limits-state.json`, `<root>/failover-settings.json`, `<root>/quota-cycles.json`, `<root>/profiles/<provider>/<profile_id>/meta.json`

## 2. Tra cứu Diagnostics Log (`inspect-diagnostics.mjs`)

```powershell
# Tra cứu 1 hoặc nhiều bản ghi theo ID hoặc prefix (tự in kèm đường dẫn trace nếu có)
node .agents/skills/diagnostics-analyzer/scripts/inspect-diagnostics.mjs --id rp_956976ee

# Xem toàn bộ sự kiện cùng traceId hoặc conversationId
node .agents/skills/diagnostics-analyzer/scripts/inspect-diagnostics.mjs --trace turn_5284f3eb --full
node .agents/skills/diagnostics-analyzer/scripts/inspect-diagnostics.mjs --conversation <convId>

# Xem N bản ghi gần nhất theo provider / profile / category / chỉ lỗi
node .agents/skills/diagnostics-analyzer/scripts/inspect-diagnostics.mjs --recent 15 --provider gemini --errors-only
node .agents/skills/diagnostics-analyzer/scripts/inspect-diagnostics.mjs --recent 20 --category browser

# Kiểm tra trạng thái limits, cooldowns, quota cycles & failover settings
node .agents/skills/diagnostics-analyzer/scripts/inspect-diagnostics.mjs --limits --provider gemini

# Phân tích phiên Temporary/Ephemeral (mở mới / chat tiếp / reset theo provider & thread)
node .agents/skills/diagnostics-analyzer/scripts/inspect-diagnostics.mjs --ephemeral
node .agents/skills/diagnostics-analyzer/scripts/inspect-diagnostics.mjs --ephemeral --provider claude --recent 20
node .agents/skills/diagnostics-analyzer/scripts/inspect-diagnostics.mjs --thread assistant:desk_xxx --full

# Thống kê tổng hợp theo provider, category, status, errorCode
node .agents/skills/diagnostics-analyzer/scripts/inspect-diagnostics.mjs --summary
```

Tùy chọn thêm: `--dir <path>`, `--limit <N>`, `--profile <id>`, `--thread <threadId>`, `--ephemeral`, `--full`, `--json`.

## 3. Soi Turn Trace & Breakdown (`inspect-turn-trace.mjs`)

```powershell
# Soi turn trace mới nhất (hoặc lọc theo provider/profile)
node .agents/skills/diagnostics-analyzer/scripts/inspect-turn-trace.mjs --latest --provider gemini

# Tìm theo traceId hoặc conversationId
node .agents/skills/diagnostics-analyzer/scripts/inspect-turn-trace.mjs --trace turn_5284f3eb
node .agents/skills/diagnostics-analyzer/scripts/inspect-turn-trace.mjs --conversation <convId>

# Mở trực tiếp file trace và xem promptPreview (nếu có)
node .agents/skills/diagnostics-analyzer/scripts/inspect-turn-trace.mjs <path-to-trace.json> --show-prompt
```

## 4. Quy trình chẩn đoán nhanh (theo kiến trúc Rust)

1. **Khi user gửi `rp_...`:** Chạy `inspect-diagnostics.mjs --id <rp_id>`.
   - `category: protocol` (`errorCode` như `missing_response_envelope`, `multiple_response_envelopes`, `invalid_json_schema_output`...):
     - So sánh `rawResponse` vs `extractedResponse`: nếu raw sạch → kiểm tra `crates/hub-protocol/src/`; nếu dính rác UI web → kiểm tra `observer.rs` của adapter tương ứng trong `crates/adapters/adapter-*/src/`.
   - `category: browser` (nhập prompt không khớp, timeout, click/picker fail, mất kết nối CDP):
     - Kiểm tra `crates/hub-cdp/src/human.rs`, `verified_click.rs`, và `crates/adapters/adapter-*/src/`.
   - `category: quota` / `auth` / `blocked`:
     - Chạy `inspect-diagnostics.mjs --limits --provider <provider>` để kiểm tra `limitStatus`, `activeCooldowns` và `authStatus`.
     - Nếu gặp `google.com/sorry` / *unusual traffic* / Cloudflare → **dừng ngay**, không retry lặp, báo user kiểm tra qua **Show Browser**.
2. **Xem toàn cảnh lượt chạy:** Dùng `traceId` chạy `inspect-turn-trace.mjs --trace <traceId>` để xem `breakdown` (`acquireMs`, `cdpConnectMs`, `modelSelectMs`, `timeToSubmitMs`, `totalTurnMs`) và mảng `attempts`.
3. **Tra tiền sử lỗi:** Luôn kiểm tra [docs/troubleshooting/README.md](../../../docs/troubleshooting/README.md) trước khi sửa code.

## 5. Quy tắc an toàn

- Chỉ dùng Node.js (`.mjs`), không dùng Python.
- Không copy cookie, token, khóa bí mật hoặc nội dung prompt nhạy cảm của người dùng từ log/trace vào tài liệu hay commit.
