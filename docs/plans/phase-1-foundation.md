# Kế Hoạch Chặng 1 — Khởi Tạo Nền Móng `codex-hub-rs`

## Mục tiêu
Dựng xong khung Cargo Workspace mở rộng đa adapter, bộ tài liệu thiết kế chuẩn *"Zero-Re-Research"*, GitHub Actions CI/CD, lõi `hub-core`, lõi `hub-protocol` (vượt bộ golden parity cases) và `codex-hub doctor` nhận diện trình duyệt trên macOS/Windows/Linux.

## Checklist
- [x] Khởi tạo thư mục repo `/Users/huytv/IdeaProjects/1.m365-codex/codex-hub-rs` và cài Rust stable (`rustfmt`, `clippy`).
- [x] `git init -b main`, `.gitignore`, `LICENSE` (MIT), `.cargo/config.toml` (`jobs = 4`).
- [x] Bộ tài liệu chuẩn: `AGENTS.md`, `ARCHITECTURE.md`, `DESIGN.md`, `README.md`, `docs/plans/ROADMAP.md`, `docs/troubleshooting/README.md`.
- [x] GitHub Actions: `.github/workflows/ci.yml` và `.github/workflows/release.yml`.
- [x] `crates/hub-core`: config `~/.codex-hub`, `HubError` taxonomy, canonical structs, capability traits.
- [x] `crates/hub-protocol`: sanitizer, normalizer, prompt compiler (*"mình – bạn"*), canned refusal detector, strict `<webResponse>` parser, `tiktoken-rs`, `htmd`.
- [x] `fixtures/protocol-golden.json` & `crates/hub-protocol/tests/golden_parity.rs`.
- [x] `crates/hub-browser-host`: `BrowserLocator` đa nền tảng.
- [x] Khung biên dịch sạch cho `hub-cdp`, `hub-turn-engine`, `adapters/adapter-gemini`, `hub-api`.
- [x] `crates/hub-cli`: `doctor [--json]`, `info`.
- [x] Pass `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test --workspace`, smoke test `codex-hub doctor --json`, initial commit Tiếng Việt.

## Ghi chú kết thúc chặng
- Toolchain: `rustc 1.100.1` (`stable-aarch64-apple-darwin`), `cargo 1.100.1`, `clippy 0.1.100`, `rustfmt 1.11.0-stable`.
- Sẵn sàng chuyển sang **Chặng 2: `hub-cdp` & `ManagedChromeHost`**.
