//! Lớp lõi domain của `codex-hub-rs`: cấu hình, mô hình chuẩn hóa, phân loại lỗi và capability traits.

pub mod canonical;
pub mod config;
pub mod error;
pub mod provider;
pub mod traits;

pub use canonical::*;
pub use config::*;
pub use error::*;
pub use provider::*;
pub use traits::*;
