/**
 * Tiện ích sao chép & tải xuống ảnh an toàn cho WKWebView macOS và WebView2 Windows.
 */

function sanitizeFilename(name: string): string {
  const base = name.split(/[\\/]/).pop()?.trim() || "image.png";
  return base.replace(/[<>:"/\\|?*\x00-\x1f]/g, "_");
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
 * Tải xuống ảnh từ blob/data/http URL. Trì hoãn `revokeObjectURL` để WebView kịp ghi tệp.
 */
export async function downloadImageFromUrl(url: string, filename: string): Promise<void> {
  if (!url) return;
  const safeName = sanitizeFilename(filename);

  const triggerDownload = (href: string, revokeLater: boolean) => {
    const a = document.createElement("a");
    a.href = href;
    a.download = safeName;
    document.body.appendChild(a);
    a.click();
    a.remove();
    if (revokeLater) {
      window.setTimeout(() => URL.revokeObjectURL(href), 1500);
    }
  };

  if (url.startsWith("blob:") || url.startsWith("data:")) {
    triggerDownload(url, false);
    return;
  }

  try {
    const res = await fetch(url);
    if (res.ok) {
      const blob = await res.blob();
      const objUrl = URL.createObjectURL(blob);
      triggerDownload(objUrl, true);
      return;
    }
  } catch {
    // Fallback mở tải trực tiếp từ URL gốc.
  }

  triggerDownload(url, false);
}
