mod controller;
mod focus;
mod game;
mod input;
mod ipc;
mod preview;
mod runner;
mod status;
mod watch;
mod worker;
pub use controller::Controller;
pub(crate) use controller::Sessions;
pub use worker::run_worker;

pub(crate) type GoalListener = std::sync::Arc<dyn Fn(&serde_json::Value) + Send + Sync>;
