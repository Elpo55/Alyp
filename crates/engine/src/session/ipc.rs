use super::status::{Reply, Session};
use crate::{
    android::{Adb, emulator_port, transports},
    cancel::Cancel,
    files,
    paths::Paths,
};
use anyhow::{Context, Result, bail, ensure};
use http_body_util::Full;
use hyper::{
    Method, Request, Response, StatusCode,
    body::{Bytes, Incoming},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use reqwest::blocking::Client;
use rusqlite::{Connection, ErrorCode};
use sha2::{Digest, Sha256};
use std::{
    convert::Infallible,
    fs,
    io::{ErrorKind, Read},
    net::TcpListener,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    thread::{self, JoinHandle},
    time::Duration,
};
use subtle::ConstantTimeEq;
use tokio::sync::{Semaphore, oneshot};
use uuid::Uuid;

const MAX_REPLY: u64 = 64 << 20;

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Endpoint(PathBuf);

impl Endpoint {
    fn new(folder: &Path, serial: &str) -> Self {
        Self(folder.join(format!("{:x}", Sha256::digest(serial.as_bytes()))))
    }
    fn boot(folder: &Path, port: u16, identifier: &str) -> Self {
        Self(folder.join(format!(
            "boot-{port}-{:x}",
            Sha256::digest(identifier.as_bytes())
        )))
    }
    fn address(&self) -> PathBuf {
        self.0.with_extension("json")
    }
    fn acquire(&self) -> Result<Option<Connection>> {
        let lease = Connection::open(self.0.with_extension("sqlite3"))?;
        lease.busy_timeout(Duration::ZERO)?;
        match lease.execute_batch("BEGIN IMMEDIATE") {
            Ok(()) => Ok(Some(lease)),
            Err(e)
                if matches!(
                    e.sqlite_error_code(),
                    Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(e.into()),
        }
    }

    fn clear_stale(&self) -> Result<bool> {
        let Some(_lease) = self.acquire()? else {
            return Ok(false);
        };
        match fs::remove_file(self.address()) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
            _ => Ok(true),
        }
    }

    fn request(&self, serial: &str, cmd: &str) -> Result<Option<Reply>> {
        let file = self.address();
        let data = match files::read_limited(&file, 4096) {
            Ok(bytes) => bytes,
            Err(e)
                if e.downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == ErrorKind::NotFound) =>
            {
                return Ok(None);
            }
            Err(e) => return Err(e),
        };
        let address =
            serde_json::from_slice::<(u16, String)>(&data)
                .ok()
                .filter(|(port, token)| {
                    *port > 0 && !token.is_empty() && token.bytes().all(|b| b.is_ascii_graphic())
                });
        let Some((port, token)) = address else {
            if self.clear_stale()? {
                return Ok(None);
            }
            bail!("The running Alyp session on {serial} has an unreadable address.");
        };
        match request(port, &token, cmd) {
            Ok(Ok(reply)) => Ok(Some(reply)),
            Ok(Err(message)) => bail!("{message}"),
            Err(_) if self.clear_stale()? => Ok(None),
            Err(_) => bail!("The running Alyp session on {serial} did not respond."),
        }
    }
}

fn request(port: u16, token: &str, cmd: &str) -> Result<Result<Reply, String>> {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    if CLIENT.get().is_none() {
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(2))
            .pool_max_idle_per_host(2)
            .build()?;
        let _ = CLIENT.set(client);
    }
    let response = CLIENT
        .get()
        .unwrap()
        .post(format!("http://127.0.0.1:{port}/{cmd}"))
        .bearer_auth(token)
        .body(Vec::new())
        .send()?;
    let code = response.status();
    ensure!(
        matches!(code, StatusCode::OK | StatusCode::CONFLICT),
        "Unexpected session response"
    );
    let mut body = Vec::new();
    response.take(MAX_REPLY + 1).read_to_end(&mut body)?;
    ensure!(body.len() as u64 <= MAX_REPLY, "Session response too large");
    if code == StatusCode::CONFLICT {
        return Ok(Err(String::from_utf8_lossy(&body).into_owned()));
    }
    Ok(Ok(if matches!(cmd, "preview" | "frame") {
        Reply::Bytes(body.into())
    } else {
        Reply::Json(serde_json::from_slice(&body)?)
    }))
}

pub(super) fn remote(paths: &Paths, serial: &str, cmd: &str) -> Result<Option<Reply>> {
    let folder = paths.sessions()?;
    if !folder.is_dir() {
        return Ok(None);
    }
    if let Some(reply) = Endpoint::new(&folder, serial).request(serial, cmd)? {
        return Ok(Some(reply));
    }
    let Some(port) = emulator_port(serial) else {
        return Ok(None);
    };
    let prefix = format!("boot-{port}-");
    let mut boot = false;
    let mut addresses = Vec::new();
    for entry in fs::read_dir(&folder)?.flatten() {
        let file = entry.file_name();
        let name = file.to_string_lossy();
        if name.ends_with(".json") {
            boot |= name.starts_with(&prefix);
            addresses.push(entry.path());
        }
    }
    if addresses.is_empty() {
        return Ok(None);
    }
    let peers = transports(port)
        .into_iter()
        .filter(|s| s != serial && addresses.contains(&Endpoint::new(&folder, s).address()))
        .collect::<Vec<_>>();
    if !boot && peers.is_empty() {
        return Ok(None);
    }
    let Ok(adb) = Adb::new(paths) else {
        return Ok(None);
    };
    let cancel = Cancel::default();
    if boot
        && let Some(id) = adb.boot(serial, &cancel)
        && let Some(result) = Endpoint::boot(&folder, port, &id).request(serial, cmd)?
    {
        return Ok(Some(result));
    }
    if !peers.is_empty()
        && let Some((_, aliases)) = adb.identity(serial, port, &cancel)
    {
        for name in peers {
            if aliases.contains(&name)
                && let Some(reply) = Endpoint::new(&folder, &name).request(serial, cmd)?
            {
                return Ok(Some(reply));
            }
        }
    }
    Ok(None)
}

pub(super) struct Server {
    routes: Vec<PathBuf>,
    leases: Vec<Connection>,
    stop: Option<oneshot::Sender<()>>,
    handle: Option<JoinHandle<()>>,
}

impl Server {
    pub fn start(paths: &Paths, session: Arc<Session>) -> Result<Self> {
        let folder = paths.sessions()?;
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.recursive(true).create(&folder)?;
        let mut routes = vec![Endpoint::new(&folder, &session.serial)];
        let mut targets = Vec::new();
        if let Some(port) = emulator_port(&session.serial)
            && let Ok(adb) = Adb::new(paths)
            && let Some((id, aliases)) = adb.identity(&session.serial, port, &session.stop)
        {
            routes.push(Endpoint::boot(&folder, port, &id));
            targets.extend(aliases.iter().map(|name| Endpoint::new(&folder, name)));
        }
        targets.extend(routes.iter().cloned());
        targets.sort();
        targets.dedup();
        let mut leases = Vec::new();
        for endpoint in targets {
            leases.push(
                endpoint
                    .acquire()?
                    .context("A session is already using this device")?,
            );
        }
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;
        let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let authorization = Arc::new(format!("Bearer {token}"));
        let (stop, shutdown) = oneshot::channel();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(3)
            .build()?;
        let handle = thread::Builder::new()
            .name("session-control".into())
            .spawn(move || {
                runtime.block_on(serve(listener, session, authorization, shutdown));
                runtime.shutdown_timeout(Duration::from_millis(500));
            })?;
        let mut server = Self {
            routes: Vec::new(),
            leases,
            stop: Some(stop),
            handle: Some(handle),
        };
        let bytes = serde_json::to_vec(&(port, token))?;
        for route in routes {
            let path = route.address();
            files::save(&path, &bytes)?;
            server.routes.push(path);
        }
        Ok(server)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        for path in &self.routes {
            let _ = fs::remove_file(path);
        }
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        self.leases.clear();
    }
}

async fn serve(
    socket: TcpListener,
    session: Arc<Session>,
    key: Arc<String>,
    mut shutdown: oneshot::Receiver<()>,
) {
    let Ok(listener) = tokio::net::TcpListener::from_std(socket) else {
        return;
    };
    let slots = Arc::new(Semaphore::new(16));
    loop {
        let result = tokio::select! {
            _ = &mut shutdown => break,
            result = listener.accept() => result,
        };
        let Ok((stream, _)) = result else { break };
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            continue;
        };
        let key = key.clone();
        let session = session.clone();
        tokio::spawn(async move {
            let _slot = permit;
            let service = service_fn(move |request| respond(request, session.clone(), key.clone()));
            let _ = http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(Duration::from_secs(4))
                .max_buf_size(16384)
                .serve_connection(TokioIo::new(stream), service)
                .await;
        });
    }
}

async fn respond(
    request: Request<Incoming>,
    session: Arc<Session>,
    key: Arc<String>,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let authorized = request
        .headers()
        .get("authorization")
        .is_some_and(|s| bool::from(s.as_bytes().ct_eq(key.as_bytes())));
    let (status, bytes) = if request.method() != Method::POST || !authorized {
        (StatusCode::FORBIDDEN, Bytes::new())
    } else {
        let path = request.uri().path().trim_start_matches('/').to_owned();
        tokio::task::spawn_blocking(move || match session.dispatch(&path) {
            Ok(Reply::Json(v)) => (StatusCode::OK, Bytes::from(v.to_string())),
            Ok(Reply::Bytes(data)) => (StatusCode::OK, Bytes::from_owner(data)),
            Err(e) => (StatusCode::CONFLICT, Bytes::from(e.to_string())),
        })
        .await
        .unwrap_or_else(|_| (StatusCode::INTERNAL_SERVER_ERROR, Bytes::new()))
    };
    let mut response = Response::new(Full::new(bytes));
    *response.status_mut() = status;
    Ok(response)
}
