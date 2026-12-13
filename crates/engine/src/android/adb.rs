use crate::{
    cancel::Cancel,
    child::{command, execute},
    paths::Paths,
};
use anyhow::{Result, bail, ensure};
use indexmap::IndexMap;
use regex::Regex;
use std::{
    collections::{HashMap, HashSet},
    env,
    net::{Ipv4Addr, TcpStream},
    path::{Path, PathBuf},
    process::Command,
    sync::LazyLock,
    time::Duration,
};

pub type States = IndexMap<String, String>;
mod emulators;
use emulators::{bluestacks, mumu};
type Ports = Vec<Vec<u16>>;
const SETTLE: Duration = Duration::from_millis(250);
const UUID: &str = "/proc/sys/kernel/random/boot_id";

#[derive(Clone, Debug)]
pub struct Adb {
    path: PathBuf,
}

fn adb_path(paths: &Paths) -> Result<PathBuf> {
    let filename = if cfg!(windows) { "adb.exe" } else { "adb" };
    let sdk = |p: PathBuf| p.join("platform-tools").join(filename);
    let mut options = Vec::new();
    if let Some(path) = env::var_os("ALYP_ADB") {
        options.push(PathBuf::from(path));
    }
    options.push(paths.platform_tools().join(filename));
    for variable in ["ANDROID_SDK_ROOT", "ANDROID_HOME"] {
        if let Some(root) = env::var_os(variable) {
            options.push(sdk(root.into()));
        }
    }
    if let Some(path) = env::var_os("PATH") {
        options.extend(
            env::split_paths(&path)
                .filter(|p| p.is_absolute())
                .map(|p| p.join(filename)),
        );
    }
    if let Some(home) = dirs::home_dir() {
        options.push(sdk(home.join("Android/Sdk")));
        options.push(sdk(home.join("Library/Android/sdk")));
    }
    if cfg!(windows) {
        if let Some(base) = env::var_os("LOCALAPPDATA") {
            options.push(sdk(Path::new(&base).join("Android/Sdk")));
        }
        options.push(sdk("C:/Android/Android".into()));
        if let Some(root) = env::var_os("ProgramFiles") {
            options.push(Path::new(&root).join("BlueStacks_nxt/HD-Adb.exe"));
        }
    }
    if let Some(path) = options.into_iter().find(|p| p.is_file()) {
        return Ok(path);
    }
    if cfg!(windows) && !cfg!(debug_assertions) {
        bail!(
            "ADB is missing from this installation. Extract the entire Alyp ZIP and open Alyp.exe."
        );
    }
    if cfg!(target_os = "macos") && !cfg!(debug_assertions) {
        bail!(
            "ADB is missing from Alyp.app. Extract the entire ZIP and move Alyp.app to Applications."
        );
    }
    bail!(
        "ADB was not found. Install Android platform-tools or set ALYP_ADB to the emulator's ADB executable."
    )
}

fn parse_states(data: &str) -> States {
    let mut states = States::new();
    if let Some((_, body)) = data.split_once("List of devices attached") {
        for line in body.lines() {
            let mut fields = line.split_whitespace();
            let (Some(serial), Some(state)) = (fields.next(), fields.next()) else {
                continue;
            };
            let state = match state {
                "device" | "offline" | "unauthorized" | "recovery" | "bootloader" | "sideload"
                | "rescue" | "host" | "connecting" | "authorizing" => state,
                "no" if fields.next() == Some("permissions") => "no permissions",
                _ => continue,
            };
            states.insert(serial.into(), state.into());
        }
    }
    states
}

fn port(s: &str) -> Option<u16> {
    (s.len() <= 5 && s.as_bytes().iter().all(u8::is_ascii_digit))
        .then(|| s.parse::<u16>().ok())
        .flatten()
        .filter(|p| *p > 0)
}

pub fn emulator_port(serial: &str) -> Option<u16> {
    if let Some(value) = serial.strip_prefix("emulator-") {
        return port(value)?.checked_add(1);
    }
    let (host, p) = serial.rsplit_once(':')?;
    if host.eq_ignore_ascii_case("localhost") || matches!(host, "127.0.0.1" | "[::1]") {
        port(p)
    } else {
        None
    }
}

pub fn transports(port: u16) -> [String; 4] {
    [
        format!("emulator-{}", port.saturating_sub(1)),
        format!("127.0.0.1:{port}"),
        format!("localhost:{port}"),
        format!("[::1]:{port}"),
    ]
}

pub fn network_address(addr: &str) -> bool {
    static ADDRESS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:[A-Za-z0-9][A-Za-z0-9.-]*|\[[0-9a-fA-F:]+\]):([0-9]{1,5})$").unwrap()
    });
    ADDRESS.captures(addr).and_then(|c| port(&c[1])).is_some()
}

pub fn acknowledged(output: &str, address: &str) -> bool {
    output == format!("connected to {address}")
        || output == format!("already connected to {address}")
}

fn listed(states: &States, p: u16) -> bool {
    states
        .iter()
        .any(|(serial, state)| state != "offline" && emulator_port(serial) == Some(p))
}

fn candidates(
    states: &States,
    groups: &Ports,
    configured: &[u16],
    preferred: Option<u16>,
    mut listener: impl FnMut(u16) -> bool,
) -> Vec<u16> {
    let mut ports = configured
        .iter()
        .copied()
        .filter(|&p| !listed(states, p) && listener(p))
        .collect::<Vec<_>>();
    for group in groups {
        if group.iter().any(|&p| listed(states, p)) {
            continue;
        }
        let first = preferred.filter(|p| group.contains(p));
        for p in first.into_iter().chain(group.iter().copied()) {
            if ports.contains(&p) {
                break;
            }
            if listener(p) {
                ports.push(p);
                break;
            }
        }
    }
    ports
}

fn parallel<T: Sync, U: Send>(items: &[T], f: impl Fn(&T) -> U + Sync) -> Vec<U> {
    let mut results = Vec::with_capacity(items.len());
    for chunk in items.chunks(4) {
        if let [only] = chunk {
            results.push(f(only));
            continue;
        }
        std::thread::scope(|s| {
            let workers = chunk
                .iter()
                .map(|item| s.spawn(|| f(item)))
                .collect::<Vec<_>>();
            results.extend(workers.into_iter().map(|w| w.join().unwrap()));
        });
    }
    results
}

fn deduplicate(
    states: &mut States,
    preferred: &str,
    groups: &Ports,
    boot: impl Fn(&str) -> Option<String> + Sync,
) {
    let mut candidates = IndexMap::<u16, Vec<&str>>::new();
    for (serial, state) in states.iter() {
        if state == "device"
            && let Some(n) = emulator_port(serial)
        {
            let group = groups.iter().find(|g| g.contains(&n)).map_or(n, |g| g[0]);
            candidates.entry(group).or_default().push(serial);
        }
    }
    let mut hidden = HashSet::new();
    for list in candidates.into_values().filter(|v| v.len() > 1) {
        let mut ids = HashMap::<String, Vec<&str>>::new();
        let boots = parallel(&list, |s| boot(s));
        for (name, id) in list.into_iter().zip(boots) {
            if let Some(id) = id {
                ids.entry(id).or_default().push(name);
            }
        }
        for aliases in ids.values().filter(|v| v.len() > 1) {
            let keep = if aliases.contains(&preferred) {
                preferred
            } else {
                aliases
                    .iter()
                    .copied()
                    .find(|a| a.starts_with("emulator-"))
                    .unwrap_or(aliases[0])
            };
            hidden.extend(
                aliases
                    .iter()
                    .filter(|&&a| a != keep)
                    .map(|s| s.to_string()),
            );
        }
    }
    if !hidden.is_empty() {
        states.retain(|name, _| !hidden.contains(name));
    }
}

impl Adb {
    pub fn new(paths: &Paths) -> Result<Self> {
        Ok(Self {
            path: adb_path(paths)?,
        })
    }

    pub fn command(&self, serial: &str) -> Command {
        let mut cmd = command(&self.path);
        cmd.args(["-s", serial]);
        cmd
    }
    fn run(&self, args: &[&str], timeout: u64, cancel: &Cancel) -> Result<String> {
        Ok(String::from_utf8_lossy(&execute(
            command(&self.path).args(args),
            Duration::from_secs(timeout),
            cancel,
        )?)
        .trim()
        .into())
    }
    pub fn states(&self, timeout: u64, cancel: &Cancel) -> Result<States> {
        Ok(parse_states(&self.run(&["devices"], timeout, cancel)?))
    }

    pub fn boot(&self, serial: &str, cancel: &Cancel) -> Option<String> {
        let id = self
            .run(&["-s", serial, "exec-out", "cat", UUID], 1, cancel)
            .ok()?
            .to_ascii_lowercase();
        (id.len() == 36 && uuid::Uuid::try_parse(&id).is_ok()).then_some(id)
    }

    pub fn identity(&self, serial: &str, n: u16, cancel: &Cancel) -> Option<(String, Vec<String>)> {
        let states = self.states(1, cancel).ok()?;
        if states.get(serial)?.as_str() != "device" {
            return None;
        }
        let names = states
            .into_iter()
            .filter_map(|(name, state)| {
                (emulator_port(&name) == Some(n) && state == "device").then_some(name)
            })
            .collect::<Vec<_>>();
        let ids = parallel(&names, |s| self.boot(s, cancel));
        let id = ids[names.iter().position(|name| name == serial)?].clone()?;
        let aliases = names
            .into_iter()
            .zip(ids)
            .filter_map(|(name, key)| (name != serial && key.as_ref() == Some(&id)).then_some(name))
            .collect();
        Some((id, aliases))
    }

    pub fn choices(&self, mut states: States, preferred: &str, cancel: &Cancel) -> Result<States> {
        if states
            .iter()
            .filter(|(k, v)| v.as_str() == "device" && emulator_port(k).is_some())
            .take(2)
            .count()
            == 2
        {
            deduplicate(&mut states, preferred, &mumu(), |s| self.boot(s, cancel));
        }
        cancel.check()?;
        Ok(states)
    }

    pub fn devices(&self, aliases: bool, cancel: &Cancel) -> Result<Vec<String>> {
        let mut states = self.states(10, cancel)?;
        if !aliases {
            states = self.choices(states, "", cancel)?;
        }
        Ok(states
            .into_iter()
            .filter_map(|(serial, state)| (state == "device").then_some(serial))
            .collect())
    }

    pub(super) fn connect_host(&self, addr: &str, timeout: u64, cancel: &Cancel) -> Result<String> {
        ensure!(network_address(addr), "Enter an ADB address as host:port");
        self.run(&["connect", addr], timeout, cancel)
    }

    pub fn connect(&self, addr: &str, cancel: &Cancel) -> Result<(String, States)> {
        let reply = self.connect_host(addr, 15, cancel)?;
        let ack = acknowledged(&reply, addr);
        let mut states = self.states(10, cancel)?;
        for _ in 0..4 {
            if !ack
                || !matches!(
                    states.get(addr).map(String::as_str),
                    None | Some("offline" | "connecting" | "authorizing")
                )
            {
                break;
            }
            cancel.wait(SETTLE)?;
            states = self.states(2, cancel)?;
        }
        match states.get(addr).map(String::as_str) {
            Some("device") => Ok((reply, states)),
            Some("unauthorized") => bail!("Approve USB debugging on {addr}, then reconnect."),
            Some(state) => bail!("ADB reports {addr} as {state}."),
            None if reply.is_empty() || ack => bail!("{addr} is missing from the ADB device list."),
            None => bail!("{reply}"),
        }
    }

    pub fn discover(&self, preferred: &str, settle: bool, cancel: &Cancel) -> Result<States> {
        let mut states = self.states(10, cancel)?;
        let mut configured = bluestacks();
        if configured.is_empty()
            && !matches!(
                preferred.to_ascii_lowercase().as_str(),
                "127.0.0.1:5555" | "localhost:5555"
            )
        {
            configured.push(5555);
        }
        #[cfg(target_os = "macos")]
        {
            for port in emulators::mumu_instances(settle, cancel) {
                if !configured.contains(&port) {
                    configured.push(port);
                }
            }
            cancel.check()?;
        }
        let groups = mumu();
        let mut listeners = HashMap::new();
        let mut local = |n: u16| {
            *listeners.entry(n).or_insert_with(|| {
                TcpStream::connect_timeout(
                    &(Ipv4Addr::LOCALHOST, n).into(),
                    Duration::from_millis(150),
                )
                .is_ok()
            })
        };
        let target = emulator_port(preferred);
        let ports = candidates(&states, &groups, &configured, target, &mut local);
        if settle {
            for i in 0..4 {
                let waiting = ports.iter().any(|&p| !listed(&states, p))
                    || states.is_empty() && i < 2
                    || !states.values().any(|s| s == "device")
                        && states.values().any(|s| s == "offline");
                if !waiting {
                    break;
                }
                cancel.wait(SETTLE)?;
                states = self.states(10, cancel)?;
            }
        }
        let missing = ports
            .iter()
            .copied()
            .filter(|&p| {
                !listed(&states, p)
                    && !groups
                        .iter()
                        .any(|g| g.contains(&p) && g.iter().any(|&alias| listed(&states, alias)))
            })
            .collect::<Vec<_>>();
        if parallel(&missing, |p| {
            self.connect_host(&format!("127.0.0.1:{p}"), 2, cancel)
                .is_ok()
        })
        .contains(&true)
        {
            states = self.states(10, cancel)?;
        }
        if settle && missing.iter().any(|&p| !listed(&states, p)) {
            cancel.wait(SETTLE)?;
            states = self.states(10, cancel)?;
        }
        if network_address(preferred)
            && states.get(preferred).is_none_or(|s| s == "offline")
            && !ports.iter().any(|p| preferred == format!("127.0.0.1:{p}"))
            && (settle || target.is_none_or(&mut local) || preferred.starts_with('['))
            && !configured.iter().any(|&p| {
                listed(&states, p)
                    && transports(p)[1..3].iter().any(|n| n == preferred)
                    && !states
                        .iter()
                        .any(|(s, v)| v == "device" && emulator_port(s) == Some(p))
            })
            && self.connect_host(preferred, 2, cancel).is_ok()
        {
            states = self.states(10, cancel)?;
        }
        deduplicate(&mut states, preferred, &groups, |s| self.boot(s, cancel));
        cancel.check()?;
        Ok(states)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn addresses_and_states_are_unambiguous() {
        for value in [
            "127.0.0.1:5555",
            "localhost:7555",
            "[::1]:1000",
            "my-phone.local:65535",
        ] {
            assert!(network_address(value));
        }
        for value in [
            "-s:5555",
            "test:0",
            "a:65536",
            "a:+1",
            "a; b:5555",
            "123:12\n",
        ] {
            assert!(!network_address(value));
        }
        assert_eq!(emulator_port("emulator-5554"), Some(5555));
        assert_eq!(emulator_port("x:5555"), None);
        let values = parse_states(
            "* server started\r\nList of devices attached\r\nABC\tno permissions (info)\r\n123 device usb:123\nx offline\nfake fake\n",
        );
        assert_eq!(values.len(), 3);
        assert_eq!(values["ABC"], "no permissions");
    }

    #[test]
    fn choose_preferred_local_port_and_keep_only_confirmed_aliases() {
        let groups = vec![vec![16384, 7555]];
        assert_eq!(
            candidates(&States::new(), &groups, &[5555], Some(7555), |_| true),
            [5555, 7555]
        );
        let mut states = parse_states(
            "List of devices attached\nemulator-16383 device\n127.0.0.1:7555 device\nemulator-5554 device\n127.0.0.1:5555 device\n",
        );
        assert!(candidates(&states, &groups, &[5555], None, |_| true).is_empty());
        deduplicate(
            &mut states,
            "127.0.0.1:7555",
            &groups,
            |serial| match serial {
                "127.0.0.1:5555" => None,
                "emulator-5554" => Some("two".into()),
                _ => Some("one".into()),
            },
        );
        assert!(!states.contains_key("emulator-16383"));
        assert_eq!(states.len(), 3);
    }
}
