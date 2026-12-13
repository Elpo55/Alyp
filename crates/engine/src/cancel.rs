use anyhow::Result;
use parking_lot::{Condvar, Mutex};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Signal {
    stop: AtomicBool,
    gate: Mutex<()>,
    wake: Condvar,
    parent: Option<Cancel>,
    condition: Option<Box<dyn Fn() -> bool + Send + Sync>>,
}

#[derive(Default, Clone)]
pub struct Cancel(Arc<Signal>);

#[derive(Debug)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cancelled")
    }
}
impl std::error::Error for Cancelled {}

impl Cancel {
    pub fn child(&self) -> Self {
        Self(Arc::new(Signal {
            parent: Some(self.clone()),
            ..Signal::default()
        }))
    }
    pub fn until(&self, condition: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self(Arc::new(Signal {
            parent: Some(self.clone()),
            condition: Some(Box::new(condition)),
            ..Signal::default()
        }))
    }
    pub fn stop(&self) {
        let _lock = self.0.gate.lock();
        self.0.stop.store(true, Ordering::Release);
        self.0.wake.notify_all();
    }
    pub fn stopped(&self) -> bool {
        self.0.stop.load(Ordering::Acquire)
            || self.0.parent.as_ref().is_some_and(Self::stopped)
            || self.0.condition.as_ref().is_some_and(|f| f())
    }
    pub fn check(&self) -> Result<()> {
        if self.stopped() {
            Err(Cancelled.into())
        } else {
            Ok(())
        }
    }
    pub fn wait(&self, delay: Duration) -> Result<()> {
        let deadline = Instant::now() + delay;
        let mut lock = self.0.gate.lock();
        while !self.stopped() {
            let end = if self.0.parent.is_some() {
                deadline.min(Instant::now() + Duration::from_millis(75))
            } else {
                deadline
            };
            if self.0.wake.wait_until(&mut lock, end).timed_out() && end == deadline {
                break;
            }
        }
        self.check()
    }
}

pub fn now() -> f64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}
