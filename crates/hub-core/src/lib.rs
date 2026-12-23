//! Lớp lõi domain của `codex-hub-rs`: cấu hình, mô hình chuẩn hóa, phân loại lỗi và capability traits.

pub mod canonical;
pub mod config;
pub mod error;
pub mod process;
pub mod provider;
pub mod service;
pub mod traits;
pub mod updater;

pub use canonical::*;
pub use config::*;
pub use error::*;
pub use process::*;
pub use provider::*;
pub use service::*;
pub use traits::*;
pub use updater::*;
