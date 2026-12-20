//! `FreshSurfacePool`: registry cho các tab chưa gắn hội thoại kèm TTL & RAM Guard.

use crate::profile::unix_now_ms;
use crate::ram_guard::RamGuard;
use hub_core::ProviderId;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use uuid::Uuid;

pub const DEFAULT_FRESH_POOL_TTL_MS: u64 = 600_000;

/// Khóa nhận diện một surface text-chat trong pool.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreshSurfaceIdentity {
    pub provider: ProviderId,
    pub profile_id: String,
    pub surface_kind: String,
    pub bootstrap_target: String,
}

impl FreshSurfaceIdentity {
    pub fn text_chat(provider: ProviderId, profile_id: &str, bootstrap_target: &str) -> Self {
        Self {
            provider,
            profile_id: profile_id.trim().to_ascii_lowercase(),
            surface_kind: "text-chat".to_string(),
            bootstrap_target: bootstrap_target.to_string(),
        }
    }
}

/// Một slot prewarm đã sẵn sàng trong pool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreshSurfaceEntry {
    pub surface_id: String,
    pub cdp_ws_url: String,
    pub target_url: String,
    pub identity: FreshSurfaceIdentity,
    pub published_at_ms: u64,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SlotState {
    Prewarming,
    Available,
}

struct PoolSlot {
    token: String,
    identity: FreshSurfaceIdentity,
    state: SlotState,
    entry: Option<FreshSurfaceEntry>,
    expires_at_ms: u64,
}

/// Thống kê trạng thái hiện tại của `FreshSurfacePool`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FreshPoolStats {
    pub total_slots: usize,
    pub available_count: usize,
    pub prewarming_count: usize,
    pub unused_expired_count: u64,
}

/// Quản lý vòng đời các tab rảnh (`reserve` -> `publish` -> `claim` / `discard` / `evict`).
pub struct FreshSurfacePool {
    ttl_ms: u64,
    ram_guard: RamGuard,
    slots: VecDeque<PoolSlot>,
    unused_expired_count: u64,
}

impl FreshSurfacePool {
    pub fn new(ram_guard: RamGuard, ttl_ms: u64) -> Self {
        Self {
            ttl_ms: ttl_ms.max(1_000),
            ram_guard,
            slots: VecDeque::new(),
            unused_expired_count: 0,
        }
    }

    pub fn stats(&self) -> FreshPoolStats {
        let mut available_count = 0;
        let mut prewarming_count = 0;
        for slot in &self.slots {
            match slot.state {
                SlotState::Available => available_count += 1,
                SlotState::Prewarming => prewarming_count += 1,
            }
        }
        FreshPoolStats {
            total_slots: self.slots.len(),
            available_count,
            prewarming_count,
            unused_expired_count: self.unused_expired_count,
        }
    }

    /// Xin giữ 1 slot để bắt đầu prewarm tab mới. Trả về `token` nếu được phép.
    pub fn reserve(
        &mut self,
        identity: FreshSurfaceIdentity,
        current_total_tabs: usize,
    ) -> Option<String> {
        let now = unix_now_ms();
        self.reserve_at(identity, current_total_tabs, now)
    }

    pub fn reserve_at(
        &mut self,
        identity: FreshSurfaceIdentity,
        current_total_tabs: usize,
        now_ms: u64,
    ) -> Option<String> {
        if !self
            .ram_guard
            .should_allow_prewarm(current_total_tabs, self.slots.len())
        {
            return None;
        }
        // Không prewarm trùng cùng `(provider, profile_id)`.
        if self.slots.iter().any(|s| {
            s.identity.provider == identity.provider && s.identity.profile_id == identity.profile_id
        }) {
            return None;
        }
        let token = format!("fsp-{}", Uuid::new_v4());
        self.slots.push_back(PoolSlot {
            token: token.clone(),
            identity,
            state: SlotState::Prewarming,
            entry: None,
            expires_at_ms: now_ms.saturating_add(self.ttl_ms),
        });
        Some(token)
    }

    /// Đưa tab đã sẵn sàng vào slot đang giữ.
    pub fn publish(&mut self, token: &str, entry: FreshSurfaceEntry, now_ms: u64) -> bool {
        let Some(pos) = self.slots.iter().position(|s| s.token == token) else {
            return false;
        };
        if self.slots[pos].state != SlotState::Prewarming
            || self.slots[pos].identity != entry.identity
            || self.slots[pos].expires_at_ms <= now_ms
        {
            self.slots.remove(pos);
            return false;
        }
        let slot = &mut self.slots[pos];
        slot.state = SlotState::Available;
        slot.expires_at_ms = now_ms.saturating_add(self.ttl_ms);
        slot.entry = Some(FreshSurfaceEntry {
            published_at_ms: now_ms,
            expires_at_ms: slot.expires_at_ms,
            ..entry
        });
        true
    }

    /// Đưa trực tiếp 1 tab vừa được trả về (`retain = true`) vào pool nếu giới hạn cho phép.
    pub fn offer_ready(
        &mut self,
        entry: FreshSurfaceEntry,
        current_total_tabs: usize,
        now_ms: u64,
    ) -> bool {
        if !self
            .ram_guard
            .should_allow_prewarm(current_total_tabs, self.slots.len())
        {
            return false;
        }
        if self.slots.iter().any(|s| {
            s.entry
                .as_ref()
                .is_some_and(|e| e.surface_id == entry.surface_id)
        }) {
            return false;
        }
        let expires_at_ms = now_ms.saturating_add(self.ttl_ms);
        self.slots.push_back(PoolSlot {
            token: format!("fsp-{}", Uuid::new_v4()),
            identity: entry.identity.clone(),
            state: SlotState::Available,
            entry: Some(FreshSurfaceEntry {
                published_at_ms: now_ms,
                expires_at_ms,
                ..entry
            }),
            expires_at_ms,
        });
        true
    }

    /// Nhận lại 1 tab rảnh khớp `identity` (xóa khỏi pool ngay lập tức).
    pub fn claim(
        &mut self,
        identity: &FreshSurfaceIdentity,
        now_ms: u64,
    ) -> Option<(FreshSurfaceEntry, Vec<String>)> {
        let expired = self.reap_expired(now_ms);
        let pos = self
            .slots
            .iter()
            .position(|s| s.state == SlotState::Available && &s.identity == identity)?;
        let slot = self.slots.remove(pos)?;
        Some((slot.entry?, expired))
    }

    /// Hủy 1 slot theo `token`, trả về `surface_id` cần caller đóng nếu đã gắn tab thật.
    pub fn discard(&mut self, token: &str) -> Option<String> {
        let pos = self.slots.iter().position(|s| s.token == token)?;
        let slot = self.slots.remove(pos)?;
        slot.entry.map(|e| e.surface_id)
    }

    /// Gỡ một slot khớp `surface_id` nếu tồn tại trong pool.
    pub fn remove_by_surface_id(&mut self, surface_id: &str) -> bool {
        if let Some(pos) = self
            .slots
            .iter()
            .position(|s| s.entry.as_ref().is_some_and(|e| e.surface_id == surface_id))
        {
            self.slots.remove(pos);
            true
        } else {
            false
        }
    }

    /// Dọn các slot đã quá TTL, trả về danh sách `surface_id` cần đóng.
    pub fn reap_expired(&mut self, now_ms: u64) -> Vec<String> {
        let mut evicted = Vec::new();
        let mut keep = VecDeque::with_capacity(self.slots.len());
        while let Some(slot) = self.slots.pop_front() {
            if slot.expires_at_ms <= now_ms {
                if slot.state == SlotState::Available {
                    self.unused_expired_count += 1;
                }
                if let Some(entry) = slot.entry {
                    evicted.push(entry.surface_id);
                }
            } else {
                keep.push_back(slot);
            }
        }
        self.slots = keep;
        evicted
    }

    /// Hủy toàn bộ slot thuộc `(provider, profile_id)` (ví dụ khi đổi mode `HeadlessNew` ↔ `Headed`).
    pub fn invalidate_profile(&mut self, provider: ProviderId, profile_id: &str) -> Vec<String> {
        let target = profile_id.trim().to_ascii_lowercase();
        let mut evicted = Vec::new();
        let mut keep = VecDeque::with_capacity(self.slots.len());
        while let Some(slot) = self.slots.pop_front() {
            if slot.identity.provider == provider && slot.identity.profile_id == target {
                if let Some(entry) = slot.entry {
                    evicted.push(entry.surface_id);
                }
            } else {
                keep.push_back(slot);
            }
        }
        self.slots = keep;
        evicted
    }

    /// Thu hồi tab `Available` cũ nhất trong pool.
    pub fn evict_oldest_available(&mut self) -> Option<String> {
        let pos = self
            .slots
            .iter()
            .position(|s| s.state == SlotState::Available)?;
        let slot = self.slots.remove(pos)?;
        slot.entry.map(|e| e.surface_id)
    }

    /// Cưỡng chế giới hạn `max_idle_tabs` và ngưỡng RAM thấp, trả về các `surface_id` cần đóng.
    pub fn enforce_limits(&mut self) -> Vec<String> {
        let excess = self
            .ram_guard
            .excess_idle_tabs(self.stats().available_count);
        let mut evicted = Vec::new();
        for _ in 0..excess {
            if let Some(id) = self.evict_oldest_available() {
                evicted.push(id);
            } else {
                break;
            }
        }
        evicted
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ram_guard::MemoryProbe;
    use hub_core::LowResourceConfig;
    use std::sync::Arc;

    struct FixedProbe(u64);
    impl MemoryProbe for FixedProbe {
        fn available_ram_mb(&self) -> u64 {
            self.0
        }
    }

    #[test]
    fn supports_reserve_publish_claim_and_ttl_expiry() {
        let guard = RamGuard::new(
            LowResourceConfig {
                enabled: true,
                max_total_tabs: 3,
                max_idle_tabs: 2,
                min_free_ram_mb: 1024,
            },
            Arc::new(FixedProbe(4096)),
        );
        let mut pool = FreshSurfacePool::new(guard, 10_000);
        let id = FreshSurfaceIdentity::text_chat(
            ProviderId::Gemini,
            "p1",
            "https://gemini.google.com/app",
        );

        let token = pool.reserve_at(id.clone(), 0, 1_000).expect("reserve");
        assert!(pool.reserve_at(id.clone(), 0, 1_100).is_none());

        let entry = FreshSurfaceEntry {
            surface_id: "surf-1".into(),
            cdp_ws_url: "ws://127.0.0.1:9222/devtools/page/1".into(),
            target_url: "https://gemini.google.com/app".into(),
            identity: id.clone(),
            published_at_ms: 0,
            expires_at_ms: 0,
        };
        assert!(pool.publish(&token, entry, 1_200));

        let (claimed, expired) = pool.claim(&id, 2_000).expect("claim");
        assert_eq!(claimed.surface_id, "surf-1");
        assert!(expired.is_empty());
        assert_eq!(pool.stats().available_count, 0);

        // Kiểm tra hết hạn TTL.
        let tok2 = pool.reserve_at(id.clone(), 0, 5_000).expect("reserve 2");
        pool.publish(
            &tok2,
            FreshSurfaceEntry {
                surface_id: "surf-2".into(),
                cdp_ws_url: "ws://127.0.0.1:9222/devtools/page/2".into(),
                target_url: "about:blank".into(),
                identity: id,
                published_at_ms: 0,
                expires_at_ms: 0,
            },
            5_100,
        );
        let reaped = pool.reap_expired(20_000);
        assert_eq!(reaped, vec!["surf-2"]);
        assert_eq!(pool.stats().unused_expired_count, 1);
    }

    #[test]
    fn evicts_all_idle_surfaces_when_ram_is_low() {
        let guard = RamGuard::new(
            LowResourceConfig {
                enabled: true,
                max_total_tabs: 3,
                max_idle_tabs: 2,
                min_free_ram_mb: 2048,
            },
            Arc::new(FixedProbe(512)),
        );
        let mut pool = FreshSurfacePool::new(guard, 60_000);
        let id = FreshSurfaceIdentity::text_chat(ProviderId::Gemini, "p1", "about:blank");
        pool.slots.push_back(PoolSlot {
            token: "t1".into(),
            identity: id.clone(),
            state: SlotState::Available,
            entry: Some(FreshSurfaceEntry {
                surface_id: "s1".into(),
                cdp_ws_url: "ws://x".into(),
                target_url: "about:blank".into(),
                identity: id,
                published_at_ms: 1,
                expires_at_ms: 99_999,
            }),
            expires_at_ms: 99_999,
        });
        assert_eq!(pool.enforce_limits(), vec!["s1"]);
    }
}
