//! lazysop 的库入口：把各层暴露出来，方便集成测试与后续拆分。
//!
//! 分层（需求书 §13）：
//! - `keymap`  … 键位表（唯一数据源）
//! - `app`     … Context + Controller（哪个面板、按键干什么）
//! - `ui`      … Presentation（怎么画）
//! - `sops`/`ident`/`state`/`audit`/`gitx` … 被面板驱动的服务层
//! - `proc`/`mask`/`shm`/`clip` … 与外界接触的四条边（C3）+ 安全不变量

pub mod app;
pub mod audit;
pub mod bip39;
pub mod cipher;
pub mod clip;
pub mod cmdlog;
pub mod config;
pub mod gitx;
pub mod ident;
pub mod keymap;
pub mod mask;
pub mod materialize;
pub mod model;
pub mod proc;
pub mod shm;
pub mod sops;
pub mod state;
pub mod theme;
pub mod ui;
pub mod util;

/// 供测试与 --version 使用
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
