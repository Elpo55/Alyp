pub mod android;
pub mod bots;
pub mod cancel;
mod child;
pub mod combat;
pub mod diagnostics;
pub mod files;
pub mod frame;
pub mod history;
pub mod hud;
pub mod i18n;
pub mod media;
pub mod menu;
pub mod ocr;
pub mod overlay;
pub mod paths;
pub mod recording;
pub mod replay;
pub mod runtime;
mod service;
pub mod session;
pub mod settings;
pub mod strategy;
#[cfg(test)]
mod test_support;
pub mod vision;

pub use service::Service;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
