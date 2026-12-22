import Prism from "prismjs";

// Đảm bảo globalThis.Prism luôn tồn tại trước khi các module ngôn ngữ prism-*.js chạy trong ESM/Vite.
(globalThis as unknown as { Prism: typeof Prism }).Prism = Prism;

export default Prism;
