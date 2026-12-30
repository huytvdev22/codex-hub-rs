/**
 * Tiện ích sao chép & tải xuống ảnh (mở hộp thoại Save As bản địa trên Desktop Tauri).
 */
import { invoke } from "@tauri-apps/api/core";

interface DesktopSaveFileResult {
  canceled: boolean;
  savedPath: string | null;
  byteLen: number;
}

export type SaveDownloadResult =
  | { status: "saved"; path: string }
  | { status: "canceled" }
  | { status: "fallback" }
  | { status: "error"; message: string };

function sanitizeFilename(name: string): string {
  const base = name.split(/[\\/]/).pop()?.trim() || "image.png";
  return base.replace(/[<>:"/\\|?*\x00-\x1f]/g, "_");
}

function inferExtensionFromMime(mime?: string): string | null {
  const clean = (mime || "").split(";")[0]?.trim().toLowerCase() || "";
  if (clean === "image/png") return "png";
  if (clean === "image/jpeg" || clean === "image/jpg") return "jpg";
  if (clean === "image/webp") return "webp";
  if (clean === "image/gif") return "gif";
  if (clean === "image/svg+xml") return "svg";
  return null;
}

function ensureFilenameExtension(name: string, mime?: string): string {
  const safe = sanitizeFilename(name);
  if (/\.[a-z0-9]{1,10}$/i.test(safe)) return safe;
  const ext = inferExtensionFromMime(mime);
  return ext ? `${safe}.${ext}` : safe;
}

function isTauriDesktop(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

function loadImageElement(url: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.crossOrigin = "anonymous";
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error("Image load failed"));
    img.src = url;
  });
}

async function urlToPngBlob(url: string): Promise<Blob | null> {
  try {
    const res = await fetch(url);
    if (res.ok) {
      const rawBlob = await res.blob();
      if (rawBlob.type === "image/png") return rawBlob;
      const objUrl = URL.createObjectURL(rawBlob);
      try {
        const img = await loadImageElement(objUrl);
        const canvas = document.createElement("canvas");
        canvas.width = img.naturalWidth || img.width || 1;
        canvas.height = img.naturalHeight || img.height || 1;
        const ctx = canvas.getContext("2d");
        if (!ctx) return rawBlob;
        ctx.drawImage(img, 0, 0);
        return await new Promise<Blob | null>((resolve) =>
          canvas.toBlob((png) => resolve(png), "image/png"),
        );
      } finally {
        URL.revokeObjectURL(objUrl);
      }
    }
  } catch {
    // Fallback vẽ trực tiếp từ URL gốc.
  }

  try {
    const img = await loadImageElement(url);
    const canvas = document.createElement("canvas");
    canvas.width = img.naturalWidth || img.width || 1;
    canvas.height = img.naturalHeight || img.height || 1;
    const ctx = canvas.getContext("2d");
    if (!ctx) return null;
    ctx.drawImage(img, 0, 0);
    return await new Promise<Blob | null>((resolve) =>
      canvas.toBlob((png) => resolve(png), "image/png"),
    );
  } catch {
    return null;
  }
}

/**
 * Lưu `Blob` qua hộp thoại Save As bản địa của Tauri (truyền nhị phân thuần `Uint8Array`),
 * hoặc fallback `<a download>` khi chạy trên trình duyệt web thuần.
 */
export async function saveBlobWithDesktopDialog(
  blob: Blob,
  filename: string,
  prompt?: string,
): Promise<SaveDownloadResult> {
  const safeName = ensureFilenameExtension(filename, blob.type);
  if (isTauriDesktop()) {
    try {
      const buf = await blob.arrayBuffer();
      const res = await invoke<DesktopSaveFileResult>(
        "save_binary_file_with_dialog",
        new Uint8Array(buf),
        {
          headers: {
            "x-save-filename": encodeURIComponent(safeName),
            "x-save-prompt": encodeURIComponent(prompt || "Chọn nơi lưu tệp"),
          },
        },
      );
      if (res.canceled || !res.savedPath) {
        return { status: "canceled" };
      }
      return { status: "saved", path: res.savedPath };
    } catch (err) {
      return {
        status: "error",
        message: err instanceof Error ? err.message : String(err),
      };
    }
  }

  const objUrl = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = objUrl;
  a.download = safeName;
  document.body.appendChild(a);
  a.click();
  a.remove();
  window.setTimeout(() => URL.revokeObjectURL(objUrl), 1500);
  return { status: "fallback" };
}

/**
 * Sao chép ảnh vào clipboard dưới dạng `image/png` (`ClipboardItem`).
 * Trả về `true` nếu thành công, `false` nếu thất bại (không ném exception).
 */
export async function copyImageFromUrl(url: string): Promise<boolean> {
  if (
    !url ||
    typeof navigator === "undefined" ||
    !navigator.clipboard?.write ||
    typeof ClipboardItem === "undefined"
  ) {
    return false;
  }
  try {
    const pngBlob = await urlToPngBlob(url);
    if (!pngBlob) return false;
    await navigator.clipboard.write([new ClipboardItem({ "image/png": pngBlob })]);
    return true;
  } catch {
    return false;
  }
}

/**
 * Tải xuống ảnh từ blob/data/http URL và hỏi người dùng chọn nơi lưu trên Desktop.
 */
export async function downloadImageFromUrl(
  url: string,
  filename: string,
  prompt?: string,
): Promise<SaveDownloadResult> {
  if (!url) {
    return { status: "error", message: "Thiếu đường dẫn ảnh." };
  }
  const safeName = sanitizeFilename(filename);

  let blob: Blob | null = null;
  try {
    const res = await fetch(url);
    if (res.ok) {
      blob = await res.blob();
    }
  } catch {
    // Fallback vẽ lại ảnh qua canvas.
  }

  if (!blob) {
    blob = await urlToPngBlob(url);
  }

  if (!blob) {
    if (!isTauriDesktop()) {
      const a = document.createElement("a");
      a.href = url;
      a.download = safeName;
      document.body.appendChild(a);
      a.click();
      a.remove();
      return { status: "fallback" };
    }
    return { status: "error", message: "Không thể đọc dữ liệu ảnh để lưu." };
  }

  return saveBlobWithDesktopDialog(
    blob,
    ensureFilenameExtension(safeName, blob.type),
    prompt,
  );
}
