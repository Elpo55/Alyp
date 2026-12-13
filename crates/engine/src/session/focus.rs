use crate::{
    android::Device,
    cancel::{Cancel, now},
};
use anyhow::{Context, Result, bail};
use std::{
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    thread::{self, JoinHandle},
};

const REFRESH_AFTER: f64 = 0.9;
const MAX_AGE: f64 = 1.;
const STOPPED: &str = "Android focus check stopped";
type Observation = Result<(f64, bool)>;

struct Check {
    stop: Cancel,
    reply: Sender<Observation>,
}

pub(super) struct Focus {
    requests: Option<Sender<Check>>,
    worker: Option<JoinHandle<()>>,
    pending: Option<(Cancel, Receiver<Observation>)>,
    last: Option<(f64, bool)>,
}

impl Focus {
    pub fn new(mut device: Device, package: String) -> Result<Self> {
        Self::spawn(move |stop| {
            device.cancel = stop;
            device.visible(&package)
        })
    }

    fn spawn(mut probe: impl FnMut(Cancel) -> Result<bool> + Send + 'static) -> Result<Self> {
        let (tx, rx) = mpsc::channel::<Check>();
        let worker = thread::Builder::new()
            .name("android-focus".into())
            .spawn(move || {
                for check in rx {
                    let result = probe(check.stop);
                    let _ = check.reply.send(result.map(|v| (now(), v)));
                }
            })?;
        Ok(Self {
            requests: Some(tx),
            worker: Some(worker),
            pending: None,
            last: None,
        })
    }

    pub fn invalidate(&mut self) {
        if let Some((stop, _)) = self.pending.take() {
            stop.stop();
        }
        self.last = None;
    }

    pub fn visible(&mut self, cancel: &Cancel) -> Result<bool> {
        loop {
            cancel.check()?;
            let (checked, visible) = self.last.unwrap_or((f64::NEG_INFINITY, false));
            let age = now() - checked;
            if self.pending.is_none() {
                if age < REFRESH_AFTER {
                    return Ok(visible);
                }
                let (reply, result) = mpsc::channel();
                let stop = cancel.child();
                self.requests
                    .as_ref()
                    .context(STOPPED)?
                    .send(Check {
                        stop: stop.clone(),
                        reply,
                    })
                    .ok()
                    .context(STOPPED)?;
                self.pending = Some((stop, result));
            }
            let (_, reply) = self.pending.as_ref().unwrap();
            let observation = match reply.try_recv() {
                Ok(value) => value,
                Err(TryRecvError::Empty) if age < MAX_AGE => return Ok(visible),
                Err(TryRecvError::Empty) => reply.recv().context(STOPPED)?,
                Err(TryRecvError::Disconnected) => bail!(STOPPED),
            };
            self.pending = None;
            self.last = None;
            let (at, focused) = observation?;
            cancel.check()?;
            if now() - at < MAX_AGE {
                self.last = Some((at, focused));
                return Ok(focused);
            }
        }
    }
}

impl Drop for Focus {
    fn drop(&mut self) {
        self.invalidate();
        self.requests.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn expired_focus_waits_for_the_inflight_check() -> Result<()> {
        let (tx, rx) = mpsc::channel();
        let mut focus = Focus::spawn(move |_| Ok(rx.recv_timeout(Duration::from_secs(2))?))?;
        let cancel = Cancel::default();
        tx.send(true)?;
        assert!(focus.visible(&cancel)?);
        assert!(focus.visible(&cancel)?);
        assert!(focus.pending.is_none());
        focus.last = Some((now() - REFRESH_AFTER, true));
        assert!(focus.visible(&cancel)?);
        assert!(focus.pending.is_some());
        focus.last = Some((now() - MAX_AGE, true));
        tx.send(false)?;
        assert!(!focus.visible(&cancel)?);
        assert!(focus.pending.is_none());
        Ok(())
    }

    #[test]
    fn resuming_discards_inflight_and_expired_replies() -> Result<()> {
        let mut first = true;
        let mut focus = Focus::spawn(move |stop| {
            if std::mem::take(&mut first) {
                stop.wait(Duration::from_secs(3))?;
                return Ok(true);
            }
            Ok(false)
        })?;
        let cancel = Cancel::default();
        focus.last = Some((now() - REFRESH_AFTER, true));
        assert!(focus.visible(&cancel)?);
        focus.invalidate();
        assert!(!focus.visible(&cancel)?);
        let (tx, rx) = mpsc::channel();
        tx.send(Ok((now() - MAX_AGE, true)))?;
        focus.pending = Some((cancel.child(), rx));
        assert!(!focus.visible(&cancel)?);
        cancel.stop();
        assert!(focus.visible(&cancel).is_err());
        Ok(())
    }
}
