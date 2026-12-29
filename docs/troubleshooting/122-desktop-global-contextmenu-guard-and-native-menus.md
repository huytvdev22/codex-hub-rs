# `122` — Chặn menu chuột phải kiểu trình duyệt web (`Reload` / `Inspect`) và chuẩn hóa menu ngữ cảnh Desktop

> **⚡ TL;DR**
> - **Triệu chứng:** Chuột phải ở hầu hết các vùng app (`App`, `Settings`, `Monitor`, `Providers`, `Ecosystem`, link `<a>`, Terminal PTY, popup `⋯`) vẫn hiện menu mặc định của WKWebView/WebView2 (`Reload`, `Inspect Element`, `Open Link`).
> - **Nguyên nhân gốc rễ:** Chưa có bộ chặn `contextmenu` toàn cục ở `AppShell`; chỉ có 3 menu tùy chỉnh (Thread, Project, File), còn Terminal `xterm.js`, dòng tài khoản và các overflow menu `⋯` chưa chặn `contextmenu`.
> - **Cách sửa:** Thêm `DesktopContextMenu` toàn cục trong `App.tsx` (chặn mặc định toàn app, giữ native menu cho ô nhập liệu thật, mở menu gọn cho link ngoài & text đang bôi đen, giữ escape hatch `DEV` + `Shift+Alt`), thêm menu chuột phải riêng cho `PtyTerminalView` (`Copy`/`Paste`/`Clear`), bật chuột phải dòng tài khoản trong `ProvidersPage` và chặn chuột phải trên popup `⋯` (`ProvidersPage`, `EcosystemPage`).

- **Trạng thái:** ⏳ Chờ User Test & Confirm
- **Crate / File đã sửa:**
  - `apps/hub-desktop/src/components/DesktopContextMenu.tsx` (mới)
  - `apps/hub-desktop/src/App.tsx`
  - `apps/hub-desktop/src/components/PtyTerminalView.tsx`
  - `apps/hub-desktop/src/pages/ProvidersPage.tsx`
  - `apps/hub-desktop/src/pages/EcosystemPage.tsx`
