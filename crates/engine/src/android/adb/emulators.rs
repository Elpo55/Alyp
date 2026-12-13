use super::Ports;
#[cfg(any(windows, test, target_os = "macos"))]
use super::port;
use crate::files;
#[cfg(any(windows, test))]
use anyhow::Result;
use indexmap::IndexMap;
#[cfg(any(windows, test))]
use quick_xml::{Reader, events::Event};
use regex::Regex;
use std::{
    collections::HashSet,
    env,
    path::{Path, PathBuf},
    sync::LazyLock,
};

fn blue_ports(data: &str) -> Vec<u16> {
    static RULE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"^bst\.instance\.([^.]+)\.(status\.)?adb_port="([0-9]{1,5})"$"#).unwrap()
    });
    let mut ports = IndexMap::new();
    let mut enabled = false;
    for line in data
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim_end)
    {
        if line == r#"bst.enable_adb_access="1""# {
            enabled = true;
        }
        if let Some(parts) = RULE.captures(line)
            && let Ok(port) = parts[3].parse::<u16>()
            && port >= 1024
            && (parts.get(2).is_some() || !ports.contains_key(&parts[1]))
        {
            ports.insert(parts[1].to_owned(), port);
        }
    }
    let mut seen = HashSet::new();
    if enabled {
        ports.into_values().filter(|p| seen.insert(*p)).collect()
    } else {
        Vec::new()
    }
}

pub(super) fn bluestacks() -> Vec<u16> {
    let path = if cfg!(windows) {
        env::var_os("ProgramData")
            .map(|root| Path::new(&root).join("BlueStacks_nxt/bluestacks.conf"))
    } else if cfg!(target_os = "macos") {
        Some(PathBuf::from(
            "/Users/Shared/Library/Application Support/BlueStacks/bluestacks.conf",
        ))
    } else {
        None
    };
    path.and_then(|path| files::read_limited(&path, 8 * 1024 * 1024).ok())
        .map_or_else(Vec::new, |data| blue_ports(&String::from_utf8_lossy(&data)))
}

#[cfg(any(windows, test))]
fn mumu_ports(data: &[u8]) -> Result<Vec<u16>> {
    let mut reader = Reader::from_reader(data);
    let mut ports = Vec::new();
    loop {
        match reader.read_event()? {
            Event::Start(node) | Event::Empty(node)
                if node.local_name().as_ref() == "Forwarding" =>
            {
                let mut host = None;
                let (mut tcp, mut adb, mut local) = (false, false, true);
                for field in node.attributes() {
                    let field = field?;
                    match field.key.as_ref() {
                        "proto" => tcp = field.value.as_ref() == "1",
                        "guestport" => adb = field.value.as_ref() == "5555",
                        "hostport" => host = port(&field.value),
                        "hostip" => local = matches!(field.value.as_ref(), "" | "127.0.0.1"),
                        _ => {}
                    }
                }
                if tcp
                    && adb
                    && local
                    && let Some(n) = host
                    && !ports.contains(&n)
                {
                    ports.push(n);
                }
            }
            Event::Eof => return Ok(ports),
            _ => {}
        }
    }
}

#[cfg(windows)]
pub(super) fn mumu() -> Ports {
    let mut groups = Vec::new();
    if let Some(root) = env::var_os("ProgramFiles")
        && let Ok(instances) = std::fs::read_dir(Path::new(&root).join("Netease/MuMuPlayer/vms"))
    {
        for folder in instances.flatten() {
            if let Ok(files) = std::fs::read_dir(folder.path()) {
                for file in files.flatten() {
                    let path = file.path();
                    if path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("nemu"))
                        && let Ok(xml) = files::read_limited(&path, 8 * 1024 * 1024)
                        && let Ok(ports) = mumu_ports(&xml)
                        && !ports.is_empty()
                    {
                        groups.push(ports);
                    }
                }
            }
        }
    }
    if groups.is_empty() {
        groups.push(vec![7555]);
    }
    groups
}

#[cfg(not(windows))]
pub(super) fn mumu() -> Ports {
    vec![vec![7555]]
}

#[cfg(target_os = "macos")]
fn mumu_tool() -> Option<PathBuf> {
    ["MuMuPlayer.app", "MuMuPlayer Pro.app"]
        .into_iter()
        .find_map(|app| {
            let dir = Path::new("/Applications").join(app).join("Contents/MacOS");
            ["mumu-cli", "mumutool"]
                .into_iter()
                .map(|name| dir.join(name))
                .find(|path| path.is_file())
        })
}

#[cfg(target_os = "macos")]
pub(super) fn mumu_instances(refresh: bool, cancel: &crate::cancel::Cancel) -> Vec<u16> {
    use crate::child::{command, execute};
    use std::time::Duration;

    if env::var_os("ALYP_OFFLINE").is_some() {
        return Vec::new();
    }
    let Some(tool) = mumu_tool() else {
        return Vec::new();
    };
    if refresh
        && let Ok(data) = execute(
            command(tool).args(["info", "all"]),
            Duration::from_secs(1),
            cancel,
        )
    {
        let ports = mac_ports(&data);
        if !ports.is_empty() {
            return ports;
        }
    }
    vec![16384]
}

#[cfg(any(target_os = "macos", test))]
fn mac_ports(data: &[u8]) -> Vec<u16> {
    use serde_json::Value;

    fn visit(node: &Value, out: &mut Vec<u16>) {
        match node {
            Value::Array(items) => {
                for item in items {
                    visit(item, out);
                }
            }
            Value::Object(fields) => {
                for key in ["adbPort", "adb_port", "customAdbPort"] {
                    if let Some(value) = fields.get(key)
                        && let Some(p) = value
                            .as_u64()
                            .and_then(|n| u16::try_from(n).ok())
                            .or_else(|| value.as_str().and_then(port))
                        && p >= 1024
                        && p != 5037
                    {
                        if !out.contains(&p) {
                            out.push(p);
                        }
                        return;
                    }
                }
                for v in fields.values() {
                    visit(v, out);
                }
            }
            _ => {}
        }
    }

    let mut ports = Vec::new();
    if let Ok(value) = serde_json::from_slice(data) {
        visit(&value, &mut ports);
    }
    ports
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mac_instances_only_report_valid_adb_ports() {
        let reply = br#"{"devices":[
            {"adbPort":16384,"customAdbPort":9999},
            {"status":{"adb_port":"16416"}},
            {"settings":{"customAdbPort":18100}},
            {"adbPort":16384},{"adbPort":-1},{"adbPort":65536},{"port":9000},
            {"adbPort":"example.invalid:8000"},{"adbPort":5037},{"adbPort":22}
        ]}"#;
        assert_eq!(mac_ports(reply), [16384, 16416, 18100]);
        assert!(mac_ports(b"not running").is_empty());
    }

    #[test]
    fn mumu_respects_local_forwardings() -> Result<()> {
        let config = br#"<VirtualBox>
            <n:Forwarding proto="1" guestport="5555" hostport="16384"/>
            <Forwarding proto="1" guestport="5555" hostport="7555" hostip="127.0.0.1"/>
            <Forwarding proto="2" guestport="5555" hostport="7556"/>
            <Forwarding proto="1" guestport="5555" hostip="192.0.2.1" hostport="7557"/>
        </VirtualBox>"#;
        assert_eq!(mumu_ports(config)?, [16384, 7555]);
        Ok(())
    }

    #[test]
    fn bluestacks_respects_enablement_and_instance_status() {
        let data = "bst.instance.Pie64.adb_port=\"5555\"\nbst.instance.Pie64.status.adb_port=\"5556\"\nbst.instance.other.adb_port=\"90000\"";
        assert!(blue_ports(data).is_empty());
        assert_eq!(
            blue_ports(&format!("\u{feff}bst.enable_adb_access=\"1\"\r\n{data}")),
            [5556]
        );
    }
}
