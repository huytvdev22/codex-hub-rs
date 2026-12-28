//! Parser thuần Rust cho định dạng Apple `Cookies.binarycookies` trên macOS (`WKWebsiteDataStore`).
//!
//! Lý do cần parser trực tiếp thay vì chỉ gọi `WKHTTPCookieStore::getAllCookies`:
//! - Khi chỉ mở cửa sổ `about:blank` ẩn, `WKWebsiteDataStore(forIdentifier:)` thường trả rỗng (`0` cookie)
//!   mặc dù `Cookies.binarycookies` trên đĩa đã lưu đầy đủ phiên đăng nhập.
//! - Crate `cookie-0.18` (được `wry`/`tauri` dùng) tự cắt dấu `.` đầu domain (`.google.com` → `google.com`)
//!   và `wry` macOS so sánh `sameSitePolicy` viết thường khiến 100% cookie bị gán `SameSite=None`.

use crate::bundle::{sanitize_portable_cookie, PortableWebviewCookie};
use hub_core::HubError;
use std::time::{SystemTime, UNIX_EPOCH};

const BINARY_COOKIES_MAGIC: &[u8; 4] = b"cook";
const MAX_PAGES: usize = 65_536;
const MIN_COOKIE_HEADER_LEN: usize = 56;
/// Hiệu số giây giữa Mac Absolute Time (`2001-01-01T00:00:00Z`) và Unix Epoch (`1970-01-01T00:00:00Z`).
const MAC_EPOCH_OFFSET_SECS: f64 = 978_307_200.0;
const EXPIRED_GRACE_SECS: i64 = 60;

fn current_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn read_u32_be(buf: &[u8], offset: usize) -> Option<u32> {
    let slice = buf.get(offset..offset.checked_add(4)?)?;
    let arr: [u8; 4] = slice.try_into().ok()?;
    Some(u32::from_be_bytes(arr))
}

fn read_u32_le(buf: &[u8], offset: usize) -> Option<u32> {
    let slice = buf.get(offset..offset.checked_add(4)?)?;
    let arr: [u8; 4] = slice.try_into().ok()?;
    Some(u32::from_le_bytes(arr))
}

fn read_f64_le(buf: &[u8], offset: usize) -> Option<f64> {
    let slice = buf.get(offset..offset.checked_add(8)?)?;
    let arr: [u8; 8] = slice.try_into().ok()?;
    Some(f64::from_le_bytes(arr))
}

fn read_cstr_utf8(record: &[u8], rel_offset: u32) -> Option<String> {
    let start = rel_offset as usize;
    let tail = record.get(start..)?;
    let nul_pos = tail.iter().position(|&b| b == 0)?;
    Some(String::from_utf8_lossy(&tail[..nul_pos]).into_owned())
}

fn decode_same_site(flags: u32, secure: bool) -> Option<String> {
    if (flags & 0x48) == 0x48 {
        Some("strict".to_string())
    } else if (flags & 0x08) != 0 {
        Some("lax".to_string())
    } else if secure && (flags & 0x10) == 0 {
        Some("none".to_string())
    } else {
        None
    }
}

/// Phân tích nội dung tệp `Cookies.binarycookies` thành danh sách `PortableWebviewCookie`.
/// Giữ nguyên dấu `.` đầu domain và lọc bỏ cookie cục bộ hoặc đã hết hạn.
pub fn parse_apple_binary_cookies(bytes: &[u8]) -> Result<Vec<PortableWebviewCookie>, HubError> {
    parse_apple_binary_cookies_at(bytes, current_unix_secs())
}

/// Phiên bản nhận mốc thời gian `now_unix` để kiểm thử xác định.
pub fn parse_apple_binary_cookies_at(
    bytes: &[u8],
    now_unix: i64,
) -> Result<Vec<PortableWebviewCookie>, HubError> {
    if bytes.len() < 8 {
        return Err(HubError::InvalidRequest(
            "Tệp Cookies.binarycookies quá ngắn hoặc bị hỏng.".to_string(),
        ));
    }
    if &bytes[..4] != BINARY_COOKIES_MAGIC {
        return Err(HubError::InvalidRequest(
            "Tệp Cookies.binarycookies sai header magic (mong đợi 'cook').".to_string(),
        ));
    }

    let num_pages = read_u32_be(bytes, 4).unwrap_or(0) as usize;
    if num_pages > MAX_PAGES {
        return Err(HubError::InvalidRequest(format!(
            "Tệp Cookies.binarycookies có số trang bất thường ({num_pages})."
        )));
    }

    let sizes_end = 8usize
        .checked_add(num_pages.checked_mul(4).ok_or_else(|| {
            HubError::InvalidRequest("Tràn số khi đọc bảng kích thước trang cookie.".to_string())
        })?)
        .ok_or_else(|| {
            HubError::InvalidRequest("Tràn số khi tính offset dữ liệu cookie.".to_string())
        })?;
    if sizes_end > bytes.len() {
        return Err(HubError::InvalidRequest(
            "Tệp Cookies.binarycookies bị cắt cụt ở bảng kích thước trang.".to_string(),
        ));
    }

    let mut page_sizes = Vec::with_capacity(num_pages);
    for i in 0..num_pages {
        let size = read_u32_be(bytes, 8 + i * 4).unwrap_or(0) as usize;
        page_sizes.push(size);
    }

    let mut cursor = sizes_end;
    let mut cookies = Vec::new();
    for page_size in page_sizes {
        let Some(page_end) = cursor.checked_add(page_size) else {
            break;
        };
        let Some(page) = bytes.get(cursor..page_end) else {
            break;
        };
        cursor = page_end;

        if page.len() < 8 {
            continue;
        }
        let num_cookies = read_u32_le(page, 4).unwrap_or(0) as usize;
        let Some(offsets_end) = num_cookies
            .checked_mul(4)
            .and_then(|n| 8usize.checked_add(n))
        else {
            continue;
        };
        if offsets_end > page.len() {
            continue;
        }

        for i in 0..num_cookies {
            let Some(c_off) = read_u32_le(page, 8 + i * 4).map(|v| v as usize) else {
                continue;
            };
            let Some(record_size) = read_u32_le(page, c_off).map(|v| v as usize) else {
                continue;
            };
            let record_end = if record_size >= MIN_COOKIE_HEADER_LEN {
                c_off.saturating_add(record_size).min(page.len())
            } else {
                page.len()
            };
            if c_off.saturating_add(MIN_COOKIE_HEADER_LEN) > record_end {
                continue;
            }
            let Some(record) = page.get(c_off..record_end) else {
                continue;
            };

            let flags = read_u32_le(record, 8).unwrap_or(0);
            let Some(domain_off) = read_u32_le(record, 16) else {
                continue;
            };
            let Some(name_off) = read_u32_le(record, 20) else {
                continue;
            };
            let Some(path_off) = read_u32_le(record, 24) else {
                continue;
            };
            let Some(value_off) = read_u32_le(record, 28) else {
                continue;
            };
            let exp_mac = read_f64_le(record, 40).unwrap_or(0.0);

            let (Some(domain), Some(name), Some(path), Some(value)) = (
                read_cstr_utf8(record, domain_off),
                read_cstr_utf8(record, name_off),
                read_cstr_utf8(record, path_off),
                read_cstr_utf8(record, value_off),
            ) else {
                continue;
            };

            let expires_unix = if exp_mac.is_finite() && exp_mac > 0.0 {
                let ts = (exp_mac + MAC_EPOCH_OFFSET_SECS).round();
                if ts.is_finite() && ts >= i64::MIN as f64 && ts <= i64::MAX as f64 {
                    Some(ts as i64)
                } else {
                    None
                }
            } else {
                None
            };
            if expires_unix.is_some_and(|ts| ts < now_unix - EXPIRED_GRACE_SECS) {
                continue;
            }

            let secure = (flags & 0x01) != 0;
            let http_only = (flags & 0x04) != 0;
            let same_site = decode_same_site(flags, secure);

            let candidate = PortableWebviewCookie {
                name,
                value,
                domain,
                path,
                expires_unix,
                secure,
                http_only,
                same_site,
            };
            if let Some(clean) = sanitize_portable_cookie(&candidate) {
                cookies.push(clean);
            }
        }
    }

    Ok(cookies)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_cookie_record(
        flags: u32,
        domain: &str,
        name: &str,
        path: &str,
        value: &str,
        exp_mac: f64,
    ) -> Vec<u8> {
        let mut rec = vec![0u8; MIN_COOKIE_HEADER_LEN];
        let domain_off = rec.len() as u32;
        rec.extend_from_slice(domain.as_bytes());
        rec.push(0);
        let name_off = rec.len() as u32;
        rec.extend_from_slice(name.as_bytes());
        rec.push(0);
        let path_off = rec.len() as u32;
        rec.extend_from_slice(path.as_bytes());
        rec.push(0);
        let value_off = rec.len() as u32;
        rec.extend_from_slice(value.as_bytes());
        rec.push(0);

        let total_size = rec.len() as u32;
        rec[0..4].copy_from_slice(&total_size.to_le_bytes());
        rec[8..12].copy_from_slice(&flags.to_le_bytes());
        rec[16..20].copy_from_slice(&domain_off.to_le_bytes());
        rec[20..24].copy_from_slice(&name_off.to_le_bytes());
        rec[24..28].copy_from_slice(&path_off.to_le_bytes());
        rec[28..32].copy_from_slice(&value_off.to_le_bytes());
        rec[40..48].copy_from_slice(&exp_mac.to_le_bytes());
        rec
    }

    fn build_page(records: &[Vec<u8>]) -> Vec<u8> {
        let header_len = 8 + records.len() * 4 + 4;
        let mut page = Vec::new();
        page.extend_from_slice(&[0x00, 0x00, 0x01, 0x00]); // page header
        page.extend_from_slice(&(records.len() as u32).to_le_bytes());
        let mut next_off = header_len as u32;
        for rec in records {
            page.extend_from_slice(&next_off.to_le_bytes());
            next_off += rec.len() as u32;
        }
        page.extend_from_slice(&[0u8; 4]); // page end marker
        for rec in records {
            page.extend_from_slice(rec);
        }
        page
    }

    fn build_binary_cookies(pages: &[Vec<u8>]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(BINARY_COOKIES_MAGIC);
        out.extend_from_slice(&(pages.len() as u32).to_be_bytes());
        for p in pages {
            out.extend_from_slice(&(p.len() as u32).to_be_bytes());
        }
        for p in pages {
            out.extend_from_slice(p);
        }
        out
    }

    #[test]
    fn parses_multiple_pages_preserving_leading_dot_and_flags() {
        let now_unix = 1_750_000_000i64;
        let future_mac = (now_unix + 3600) as f64 - MAC_EPOCH_OFFSET_SECS;
        let past_mac = (now_unix - 3600) as f64 - MAC_EPOCH_OFFSET_SECS;

        let p1 = build_page(&[
            build_cookie_record(
                0x4205, // secure + httpOnly, !(0x08), !(0x10) => none
                ".google.com",
                "__Secure-3PSID",
                "/",
                "tok-3p",
                future_mac,
            ),
            build_cookie_record(
                0x4215, // secure + httpOnly + 0x10 => None (fallback browser default)
                "gemini.google.com",
                "OSID",
                "/app",
                "tok-host",
                future_mac,
            ),
        ]);
        let p2 = build_page(&[
            build_cookie_record(
                0x420d, // secure + httpOnly + 0x08 => lax
                ".chatgpt.com",
                "__cf_bm",
                "/",
                "cf-val",
                future_mac,
            ),
            build_cookie_record(
                0x424d, // secure + httpOnly + 0x48 => strict
                ".claude.ai",
                "sessionKey",
                "/",
                "cl-val",
                0.0, // session cookie
            ),
            build_cookie_record(
                0x4200, // insecure, no 0x08, no 0x48 => None (NOT SameSite=None!)
                ".google.com",
                "PREF",
                "/",
                "pref-val",
                future_mac,
            ),
            build_cookie_record(0x01, ".example.com", "EXPIRED", "/", "old", past_mac),
            build_cookie_record(0x01, "localhost", "LOCAL", "/", "loc", future_mac),
            build_cookie_record(0x01, "127.0.0.1", "LOOP", "/", "lp", future_mac),
        ]);

        let raw = build_binary_cookies(&[p1, p2]);
        let parsed = parse_apple_binary_cookies_at(&raw, now_unix).expect("parse ok");
        assert_eq!(parsed.len(), 5);

        assert_eq!(parsed[0].domain, ".google.com");
        assert_eq!(parsed[0].name, "__Secure-3PSID");
        assert!(parsed[0].secure);
        assert!(parsed[0].http_only);
        assert_eq!(parsed[0].same_site.as_deref(), Some("none"));
        assert_eq!(parsed[0].expires_unix, Some(now_unix + 3600));

        assert_eq!(parsed[1].domain, "gemini.google.com");
        assert_eq!(parsed[1].path, "/app");
        assert!(parsed[1].secure);
        assert!(parsed[1].http_only);
        assert_eq!(parsed[1].same_site, None);

        assert_eq!(parsed[2].domain, ".chatgpt.com");
        assert_eq!(parsed[2].same_site.as_deref(), Some("lax"));

        assert_eq!(parsed[3].domain, ".claude.ai");
        assert_eq!(parsed[3].same_site.as_deref(), Some("strict"));
        assert_eq!(parsed[3].expires_unix, None);

        assert_eq!(parsed[4].domain, ".google.com");
        assert_eq!(parsed[4].name, "PREF");
        assert!(!parsed[4].secure);
        assert_eq!(parsed[4].same_site, None);
    }

    #[test]
    fn rejects_invalid_magic_and_truncated_input() {
        assert!(parse_apple_binary_cookies_at(b"bad!", 1_750_000_000).is_err());
        assert!(parse_apple_binary_cookies_at(b"nope1234", 1_750_000_000).is_err());
        let truncated_table = [b'c', b'o', b'o', b'k', 0, 0, 0, 2, 0, 0, 0, 1];
        assert!(parse_apple_binary_cookies_at(&truncated_table, 1_750_000_000).is_err());
    }
}
