//! Bảo vệ RAM (`RamGuard`) và áp dụng trần tab theo `LowResourceConfig`.

use hub_core::LowResourceConfig;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use sysinfo::System;

/// Giao diện đo bộ nhớ khả dụng (dễ mock trong unit test).
pub trait MemoryProbe: Send + Sync {
    fn available_ram_mb(&self) -> u64;
}

/// Probe đo RAM thật của hệ điều hành thông qua `sysinfo`.
pub struct SystemMemoryProbe {
    sys: Mutex<System>,
}

impl Default for SystemMemoryProbe {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemMemoryProbe {
    pub fn new() -> Self {
        Self {
            sys: Mutex::new(System::new()),
        }
    }
}

impl MemoryProbe for SystemMemoryProbe {
    fn available_ram_mb(&self) -> u64 {
        let Ok(mut sys) = self.sys.lock() else {
            return u64::MAX;
        };
        sys.refresh_memory();
        sys.available_memory() / (1024 * 1024)
    }
}

/// Ảnh chụp trạng thái RAM Guard hiện tại.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RamGuardSnapshot {
    pub low_resource_enabled: bool,
    pub available_ram_mb: u64,
    pub min_free_ram_mb: u64,
    pub max_total_tabs: usize,
    pub max_idle_tabs: usize,
    pub is_memory_low: bool,
}

/// Kiểm tra áp lực RAM và trần tab trước khi mở hoặc prewarm surface mới.
#[derive(Clone)]
pub struct RamGuard {
    config: LowResourceConfig,
    probe: Arc<dyn MemoryProbe>,
}

impl RamGuard {
    pub fn new(config: LowResourceConfig, probe: Arc<dyn MemoryProbe>) -> Self {
        Self { config, probe }
    }

    pub fn system_default(config: LowResourceConfig) -> Self {
        Self::new(config, Arc::new(SystemMemoryProbe::new()))
    }

    pub fn config(&self) -> &LowResourceConfig {
        &self.config
    }

    pub fn snapshot(&self) -> RamGuardSnapshot {
        let available = self.probe.available_ram_mb();
        let is_low = self.config.enabled && available < self.config.min_free_ram_mb;
        RamGuardSnapshot {
            low_resource_enabled: self.config.enabled,
            available_ram_mb: available,
            min_free_ram_mb: self.config.min_free_ram_mb,
            max_total_tabs: self.config.max_total_tabs,
            max_idle_tabs: self.config.max_idle_tabs,
            is_memory_low: is_low,
        }
    }

    pub fn is_memory_low(&self) -> bool {
        self.config.enabled && self.probe.available_ram_mb() < self.config.min_free_ram_mb
    }

    /// Có được phép mở thêm 1 tab mới không.
    pub fn can_open_new_tab(&self, current_total_tabs: usize) -> bool {
        if !self.config.enabled {
            return true;
        }
        current_total_tabs < self.config.max_total_tabs
    }

    /// Có nên giữ hoặc prewarm thêm tab rảnh (idle) trong `FreshSurfacePool` không.
    pub fn should_allow_prewarm(
        &self,
        current_total_tabs: usize,
        current_idle_tabs: usize,
    ) -> bool {
        if !self.config.enabled {
            return true;
        }
        !self.is_memory_low()
            && current_total_tabs < self.config.max_total_tabs
            && current_idle_tabs < self.config.max_idle_tabs
    }

    /// Số tab idle dư thừa cần evict ngay.
    pub fn excess_idle_tabs(&self, current_idle_tabs: usize) -> usize {
        if !self.config.enabled {
            return 0;
        }
        if self.is_memory_low() {
            return current_idle_tabs;
        }
        current_idle_tabs.saturating_sub(self.config.max_idle_tabs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockProbe(u64);
    impl MemoryProbe for MockProbe {
        fn available_ram_mb(&self) -> u64 {
            self.0
        }
    }

    #[test]
    fn enforces_low_resource_caps_and_ram_threshold() {
        let cfg = LowResourceConfig {
            enabled: true,
            max_total_tabs: 3,
            max_idle_tabs: 2,
            min_free_ram_mb: 1024,
        };
        let healthy = RamGuard::new(cfg.clone(), Arc::new(MockProbe(2048)));
        assert!(!healthy.is_memory_low());
        assert!(healthy.can_open_new_tab(2));
        assert!(!healthy.can_open_new_tab(3));
        assert!(healthy.should_allow_prewarm(2, 1));
        assert!(!healthy.should_allow_prewarm(2, 2));
        assert_eq!(healthy.excess_idle_tabs(4), 2);

        let low = RamGuard::new(cfg, Arc::new(MockProbe(512)));
        assert!(low.is_memory_low());
        assert!(!low.should_allow_prewarm(0, 0));
        assert_eq!(low.excess_idle_tabs(2), 2);
    }
}
