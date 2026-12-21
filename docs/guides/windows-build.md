# Hướng Dẫn Cài Đặt & Build `codex-hub-rs` Trên Windows (Lưu Dữ Liệu Ổ `D:`)

> Tài liệu chuẩn hóa quy trình phát triển và build `codex-hub-rs` trên Windows **PowerShell 5.1+**, dồn toàn bộ toolchain, cache và artifact biên dịch sang ổ **`D:`** — hỗ trợ **cả máy không có quyền Admin** (Portable LLVM + Win11 SDK) lẫn máy có quyền Admin (VS 2022 Build Tools).

---

## 1. ⚡ TL;DR: Lệnh sửa code & build lại hằng ngày

Mỗi khi mở **cửa sổ PowerShell mới**, chạy dòng nạp môi trường **1 lần duy nhất** (đang ở cùng cửa sổ đã nạp thì **không cần** chạy lại):

```powershell
. D:\dev\codex-hub-dev-env.ps1
cd D:\HUYTVDEV\codex-hub-rs
```

### Phát triển giao diện Desktop (`apps/hub-desktop`) — nhanh nhất (hot-reload)
```powershell
cd D:\HUYTVDEV\codex-hub-rs\apps\hub-desktop
npm run tauri:dev
```
- Sửa React/CSS → tự reload tức thì.
- Sửa Rust → Tauri tự biên dịch lại backend.

### Build lại file Release `.exe` sau khi sửa code
> **Lưu ý:** Nhớ **tắt** `codex-hub.exe` / `hub-desktop.exe` bản vừa build nếu đang chạy, nếu không Windows sẽ khóa file `.exe` khiến linker báo lỗi.

- **Chỉ sửa CLI / crates Rust:**
  ```powershell
  cd D:\HUYTVDEV\codex-hub-rs
  cargo build --release -p hub-cli
  ```
  → Kết quả: `D:\dev\cargo-target\codex-hub-rs\release\codex-hub.exe`

- **Sửa UI hoặc Rust của Desktop (`hub-desktop.exe`):**
  ```powershell
  cd D:\HUYTVDEV\codex-hub-rs\apps\hub-desktop
  npm run build                                              # bắt buộc nếu có sửa UI
  cargo build --release --manifest-path src-tauri/Cargo.toml
  ```
  → Kết quả: `D:\dev\cargo-target\codex-hub-rs\release\hub-desktop.exe`

- **Đóng gói bộ cài Windows (`.msi` & NSIS `-setup.exe`):**
  ```powershell
  cd D:\HUYTVDEV\codex-hub-rs\apps\hub-desktop
  npx tauri build
  ```
  → Kết quả nằm trong `D:\dev\cargo-target\codex-hub-rs\release\bundle\` *(do `CARGO_TARGET_DIR` được gom chung về ổ `D:`)*

### Cổng kiểm định bắt buộc trước khi commit
```powershell
cd D:\HUYTVDEV\codex-hub-rs
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```
*(Chạy nhanh 1 crate đang sửa: `cargo test -p <ten-crate>`, ví dụ `cargo test -p hub-core`.)*

---

## 2. Bản đồ dữ liệu trên ổ `D:` & cách chạy song song bản cài sẵn

Root `Cargo.toml` và `apps/hub-desktop/src-tauri/Cargo.toml` là **2 Cargo workspace tách rời**. Đặt chung `CARGO_TARGET_DIR` giúp tái sử dụng crate đã biên dịch thay vì nhân đôi thư mục `target/` (tiết kiệm 4–8 GB và rút ngắn thời gian build).

| Thành phần dữ liệu | Mặc định (ổ `C:`) | Biến / cơ chế chuyển sang ổ `D:` | Phạm vi nên đặt |
| :--- | :--- | :--- | :--- |
| Rust toolchain (`rustc`, std, clippy) | `%USERPROFILE%\.rustup` | `RUSTUP_HOME=D:\dev\rust\.rustup` | User env (cố định) |
| Cargo registry cache & binary | `%USERPROFILE%\.cargo` | `CARGO_HOME=D:\dev\rust\.cargo` *(thêm `\bin` vào `PATH`)* | User env (cố định) |
| Artifact biên dịch (`target/`) | 2 thư mục `target/` trong repo | `CARGO_TARGET_DIR=D:\dev\cargo-target\codex-hub-rs` | User env (cố định) |
| Portable LLVM (`clang-cl`, `lld-link`, `llvm-lib`, `llvm-rc`) | — | `D:\dev\llvm\bin` *(thêm vào `PATH`)* | User env (cố định) |
| Shim `rc.exe` (NTFS hardlink) | — | `D:\dev\llvm-shims\rc.exe` → `llvm-rc.exe` | Nạp trong script dev |
| Microsoft CRT & Windows 11 SDK | — | `D:\dev\xwin-cache\xwin\{crt,sdk}` (`XWIN_CACHE_DIR`) | User env + script dev |
| Dữ liệu runtime dev (profiles, logs, Chrome portable) | `%USERPROFILE%\.codex-hub` | `CODEX_HUB_HOME=D:\dev\codex-hub-data` | **Chỉ trong phiên dev** |
| Cache WebView2 khi chạy Desktop dev | `%LOCALAPPDATA%\dev.huytv.codexhub` | `WEBVIEW2_USER_DATA_FOLDER=D:\dev\codex-hub-data\webview2` | **Chỉ trong phiên dev** |
| File tạm khi test / link MSVC | `%LOCALAPPDATA%\Temp` | `TEMP=D:\dev\temp`, `TMP=D:\dev\temp` | **Chỉ trong phiên dev** |
| Cache Bun *(nếu dùng Bun)* | `%USERPROFILE%\.bun\install\cache` | `BUN_INSTALL_CACHE_DIR=D:\dev\bun-cache` | **Chỉ trong phiên dev** |
| Tauri bundler cache (WiX / NSIS) | `%LOCALAPPDATA%\tauri` | NTFS Junction → `D:\dev\tauri-cache` | Tạo 1 lần |

### Chạy song song với bản `Codex Hub` đã cài sẵn
- **KHÔNG** đặt `CODEX_HUB_HOME` ở cấp User nếu bạn vẫn dùng bản `Codex Hub` cài sẵn (tránh app thật đọc nhầm thư mục dev).
- Bản cài sẵn mặc định lắng nghe cổng `17841`. Khi cần chạy song song, tạo file `D:\dev\codex-hub-data\config.json` đổi sang cổng khác (ví dụ `17842`):
  ```json
  {
    "port": 17842
  }
  ```
  *(Hoặc thoát `Codex Hub` ở System Tray trước khi chạy bản vừa build trên cổng `17841`.)*
- Nên dùng **`npm`** cho `apps/hub-desktop` vì `tauri.conf.json` gọi `npm run dev` / `npm run build` và lockfile là `package-lock.json`.
- Không sửa `.cargo/config.toml` (`jobs = 4` theo quy ước dự án). Nếu cần tăng luồng tạm trong phiên Windows nhiều core/RAM, truyền `$env:CARGO_BUILD_JOBS = "8"`.

---

## 3. Cài đặt môi trường từ đầu trên Windows

### Bước chung: tạo thư mục, đặt User env & tạo Junction Tauri cache
Chạy **trước** khi cài Rust:

```powershell
New-Item -ItemType Directory -Force -Path `
  'D:\dev\rust\.rustup', `
  'D:\dev\rust\.cargo\bin', `
  'D:\dev\cargo-target\codex-hub-rs', `
  'D:\dev\codex-hub-data\webview2', `
  'D:\dev\temp', `
  'D:\dev\tauri-cache', `
  'D:\dev\llvm', `
  'D:\dev\llvm-shims', `
  'D:\dev\xwin-cache' | Out-Null

[Environment]::SetEnvironmentVariable('RUSTUP_HOME', 'D:\dev\rust\.rustup', 'User')
[Environment]::SetEnvironmentVariable('CARGO_HOME', 'D:\dev\rust\.cargo', 'User')
[Environment]::SetEnvironmentVariable('CARGO_TARGET_DIR', 'D:\dev\cargo-target\codex-hub-rs', 'User')
[Environment]::SetEnvironmentVariable('XWIN_CACHE_DIR', 'D:\dev\xwin-cache', 'User')

# Tạo NTFS Junction cho cache WiX/NSIS của Tauri (không cần Admin)
cmd /c "mklink /J `"$env:LOCALAPPDATA\tauri`" `"D:\dev\tauri-cache`""
```

---

### Phương án A — Không cần quyền Admin (Portable LLVM + Win11 SDK) — *khuyên dùng khi bị khóa UAC*

1. **Cài Rust vào `D:\dev\rust\`** (sau khi mở lại PowerShell để nhận `RUSTUP_HOME` / `CARGO_HOME`):
   ```powershell
   curl.exe -fsSL -o 'D:\dev\temp\rustup-init.exe' 'https://win.rustup.rs/x86_64'
   & 'D:\dev\temp\rustup-init.exe' -y --default-toolchain stable --default-host x86_64-pc-windows-msvc --profile default --no-modify-path
   $env:PATH = "D:\dev\rust\.cargo\bin;$env:PATH"
   rustup component add rustfmt clippy
   ```
   Thêm `D:\dev\rust\.cargo\bin` vào User `Path` (hoặc để script dev tự nạp).

2. **Tải & giải nén Portable LLVM vào `D:\dev\llvm\`:**
   - Tải bản `clang+llvm-*-x86_64-pc-windows-msvc.tar.zst` (~260 MB) từ GitHub Releases của `llvm/llvm-project` về `D:\dev\temp\llvm.tar.zst`.
   - Nếu `tar.exe --zstd` báo lỗi bộ nhớ cửa sổ (`Frame requires too much memory for decoding`), giải nén bằng **Node v22+/v24+** (có sẵn `zlib.createZstdDecompress`):
     ```powershell
     node -e "const fs=require('fs'), zlib=require('zlib'), {pipeline}=require('stream/promises'); (async()=>{ const dec=zlib.createZstdDecompress({params:{[zlib.constants.ZSTD_d_windowLogMax]:31}}); await pipeline(fs.createReadStream('D:/dev/temp/llvm.tar.zst'), dec, fs.createWriteStream('D:/dev/temp/llvm.tar')); })();"
     tar.exe -xf 'D:\dev\temp\llvm.tar' --strip-components=1 -C 'D:\dev\llvm'
     Remove-Item -Force 'D:\dev\temp\llvm.tar', 'D:\dev\temp\llvm.tar.zst'
     ```
   - Tạo NTFS hardlink `rc.exe` (không cần Admin) để `tauri-winres` tự nhận diện:
     ```powershell
     cmd /c "mklink /H `"D:\dev\llvm-shims\rc.exe`" `"D:\dev\llvm\bin\llvm-rc.exe`""
     ```

3. **Tải Microsoft CRT & Windows 11 SDK vào `D:\dev\xwin-cache\xwin\`:**
   - Tải prebuilt `cargo-xwin-*-windows-x64.zip` từ GitHub Releases của `rust-cross/cargo-xwin`, bung `cargo-xwin.exe` vào `D:\dev\rust\.cargo\bin\`.
   - Chạy `cargo-xwin` 1 lần để tải & giải nén `crt/` và `sdk/`:
     ```powershell
     $env:XWIN_CACHE_DIR = 'D:\dev\xwin-cache'
     $env:XWIN_ACCEPT_LICENSE = 'yes'
     cargo xwin cache xwin
     ```
     > **Lưu ý:** Trên Windows không có quyền Admin / chưa bật Developer Mode, bước cuối có thể báo `os error 1314` khi cố tạo symlink `sdk\lib\10.0.26100 -> .`. Lúc đó dữ liệu trong `D:\dev\xwin-cache\xwin\crt` và `D:\dev\xwin-cache\xwin\sdk` **đã đầy đủ** — chỉ cần dùng trực tiếp lệnh `cargo` qua script `codex-hub-dev-env.ps1` bên dưới, không cần chạy `cargo xwin` nữa.
   - Sau khi build thử thành công, xóa 2 thư mục tạm thừa để giải phóng ~1 GB:
     ```powershell
     Remove-Item -Recurse -Force 'D:\dev\xwin-cache\xwin\dl', 'D:\dev\xwin-cache\xwin\unpack'
     ```

4. **Tạo script `D:\dev\codex-hub-dev-env.ps1`** *(bắt buộc lưu bằng **UTF-8 with BOM** nếu có tiếng Việt để PowerShell 5.1 không lỗi parse)*:
   ```powershell
   $xwinRoot = 'D:\dev\xwin-cache\xwin'

   $dirEnv = [ordered]@{
     RUSTUP_HOME              = 'D:\dev\rust\.rustup'
     CARGO_HOME               = 'D:\dev\rust\.cargo'
     CARGO_TARGET_DIR         = 'D:\dev\cargo-target\codex-hub-rs'
     XWIN_CACHE_DIR           = 'D:\dev\xwin-cache'
     CODEX_HUB_HOME           = 'D:\dev\codex-hub-data'
     WEBVIEW2_USER_DATA_FOLDER = 'D:\dev\codex-hub-data\webview2'
     TEMP                     = 'D:\dev\temp'
     TMP                      = 'D:\dev\temp'
     BUN_INSTALL_CACHE_DIR    = 'D:\dev\bun-cache'
   }

   foreach ($entry in $dirEnv.GetEnumerator()) {
     if (-not (Test-Path -LiteralPath $entry.Value)) {
       New-Item -ItemType Directory -Force -Path $entry.Value | Out-Null
     }
     Set-Item -Path "Env:$($entry.Key)" -Value $entry.Value
   }

   $msvcEnv = [ordered]@{
     LIB = @(
       "$xwinRoot\crt\lib\x86_64",
       "$xwinRoot\sdk\lib\um\x86_64",
       "$xwinRoot\sdk\lib\ucrt\x86_64"
     ) -join ';'
     INCLUDE = @(
       "$xwinRoot\crt\include",
       "$xwinRoot\sdk\include\ucrt",
       "$xwinRoot\sdk\include\um",
       "$xwinRoot\sdk\include\shared",
       "$xwinRoot\sdk\include\winrt",
       "$xwinRoot\sdk\include\cppwinrt"
     ) -join ';'
     CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = 'lld-link'
     CC_x86_64_pc_windows_msvc                  = 'clang-cl'
     CXX_x86_64_pc_windows_msvc                 = 'clang-cl'
     AR_x86_64_pc_windows_msvc                  = 'llvm-lib'
     RC_x86_64_pc_windows_msvc                  = 'llvm-rc'
   }

   foreach ($entry in $msvcEnv.GetEnumerator()) {
     Set-Item -Path "Env:$($entry.Key)" -Value $entry.Value
   }

   foreach ($binDir in @('D:\dev\rust\.cargo\bin', 'D:\dev\llvm\bin', 'D:\dev\llvm-shims')) {
     if (-not (Test-Path -LiteralPath $binDir)) {
       New-Item -ItemType Directory -Force -Path $binDir | Out-Null
     }
     $pathEntries = ($env:PATH -split ';') | Where-Object { $_ -ne '' }
     if (-not ($pathEntries | Where-Object { $_.TrimEnd('\') -ieq $binDir.TrimEnd('\') })) {
       $env:PATH = "$binDir;$env:PATH"
     }
   }
   ```

5. **Cài frontend dependencies & kiểm chứng:**
   ```powershell
   . D:\dev\codex-hub-dev-env.ps1
   cd D:\HUYTVDEV\codex-hub-rs
   cargo test -p hub-core
   cargo build -p hub-cli
   D:\dev\cargo-target\codex-hub-rs\debug\codex-hub.exe doctor --json

   cd apps\hub-desktop
   npm ci
   npm run build
   cargo check --manifest-path src-tauri/Cargo.toml
   ```

---

### Phương án B — Có quyền Admin (Visual Studio 2022 Build Tools)

1. Chạy `vs_BuildTools.exe` (hoặc `winget install Microsoft.VisualStudio.2022.BuildTools --interactive`).
2. Trong tab **Installation locations**, đổi 3 đường dẫn (*Tools*, *Download cache*, *Shared components/SDKs*) sang `D:\dev\vs-build-tools\...` *(Windows vẫn giữ khoảng 1–2 GB lõi SDK trên ổ `C:`)*.
3. Chọn workload **Desktop development with C++** (giữ *MSVC v143 build tools* + *Windows 11 SDK*).
4. Cài Rust bằng `rustup-init.exe` sau khi đã đặt `RUSTUP_HOME` & `CARGO_HOME` sang `D:\dev\rust\...`, rồi thêm `rustfmt` và `clippy`. *(Không cần set các biến `LIB`, `INCLUDE`, `clang-cl`, `lld-link` hay `llvm-shims`.)*

---

## 4. Các lỗi thường gặp & cách xử lý nhanh

| Triệu chứng | Nguyên nhân | Cách xử lý |
| :--- | :--- | :--- |
| `failed to symlink ... os error 1314` khi chạy `cargo xwin` | Không có quyền Admin / chưa bật Developer Mode | Dùng thẳng `cargo` kèm bộ biến `LIB`/`INCLUDE`/`CC`/`LINKER` trong `codex-hub-dev-env.ps1` (Phương án A). |
| `Are you sure you have RC.EXE in your $PATH?` | `tauri-winres` không tìm thấy `rc.exe` khi dùng Portable LLVM | Tạo hardlink `D:\dev\llvm-shims\rc.exe` → `D:\dev\llvm\bin\llvm-rc.exe`, đặt `RC_x86_64_pc_windows_msvc=llvm-rc` và thêm `D:\dev\llvm-shims` vào `PATH`. |
| `tar.exe: Zstd decompression failed: Frame requires too much memory` | `bsdtar` giới hạn bộ nhớ cửa sổ zstd mặc định | Giải nén bằng Node `zlib.createZstdDecompress` với `ZSTD_d_windowLogMax: 31` rồi `tar.exe -xf`. |
| Lỗi parse tiếng Việt trong `.ps1` (`TerminatorExpectedAtEndOfString`) | PowerShell 5.1 đọc UTF-8 không BOM thành ANSI | Lưu lại file `.ps1` bằng encoding **UTF-8 with BOM**. |
| `npm ci` bị `ETIMEDOUT` | Máy đang trỏ npm registry tới proxy nội bộ không truy cập được | Chạy tạm `npm ci --registry=https://registry.npmjs.org/`. |
| Màn hình trắng khi mở `hub-desktop.exe` bản release | Quên `npm run build` hoặc build thiếu default feature `custom-protocol` | Chạy `npm run build` rồi `cargo build --release --manifest-path src-tauri/Cargo.toml` (xem [003-tauri-release-white-screen-custom-protocol.md](../troubleshooting/003-tauri-release-white-screen-custom-protocol.md)). |
| Linker báo không ghi được `hub-desktop.exe` / `codex-hub.exe` | Tiến trình bản cũ vẫn đang chạy ngầm (System Tray) | Thoát app từ System Tray rồi build lại. |
| Xuất hiện `windows-schema.json` (untracked) & diff LF/CRLF ở `desktop-schema.json` | `tauri-build` tự sinh schema khi build lần đầu trên Windows | Hành vi bình thường; tùy chọn commit hoặc `git restore` khi không cần. |


Build lại cả UI + Rust + start lại (dùng profile thật):

```powershell
Stop-Process -Name hub-desktop -ErrorAction SilentlyContinue; . D:\dev\codex-hub-dev-env.ps1; npm --prefix D:\HUYTVDEV\codex-hub-rs\apps\hub-desktop run build; if ($LASTEXITCODE -eq 0) { cargo build --release --manifest-path D:\HUYTVDEV\codex-hub-rs\apps\hub-desktop\src-tauri\Cargo.toml }; if ($LASTEXITCODE -eq 0) { Remove-Item Env:CODEX_HUB_HOME, Env:WEBVIEW2_USER_DATA_FOLDER -ErrorAction SilentlyContinue; Start-Process 'D:\dev\cargo-target\codex-hub-rs\release\hub-desktop.exe' }
```