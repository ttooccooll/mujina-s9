//! The miner's own identity: version, host name and MAC address.

use std::{fs, path::Path};

use crate::api_client::types::SystemInfo;

/// Reads the identity of this machine. Called once when the API starts.
pub fn read() -> SystemInfo {
    read_from(Path::new("/"))
}

fn read_from(root: &Path) -> SystemInfo {
    let hostname = fs::read_to_string(root.join("proc/sys/kernel/hostname"))
        .or_else(|_| fs::read_to_string(root.join("etc/hostname")))
        .ok()
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty());

    let route = fs::read_to_string(root.join("proc/net/route")).unwrap_or_default();
    let mut interfaces = Vec::new();
    if let Some(iface) = default_route_interface(&route) {
        interfaces.push(iface);
    }
    interfaces.push("eth0".into());
    if let Ok(dir) = fs::read_dir(root.join("sys/class/net")) {
        let mut names: Vec<String> = dir
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n != "lo")
            .collect();
        names.sort();
        interfaces.extend(names);
    }
    let mac = interfaces.iter().find_map(|iface| {
        let text =
            fs::read_to_string(root.join("sys/class/net").join(iface).join("address")).ok()?;
        let mac = text.trim().to_lowercase();
        (mac.len() == 17 && mac != "00:00:00:00:00:00").then_some(mac)
    });

    SystemInfo {
        version: env!("CARGO_PKG_VERSION").to_string(),
        hostname,
        mac,
    }
}

/// The interface of the IPv4 default route in `/proc/net/route`.
fn default_route_interface(route: &str) -> Option<String> {
    route.lines().skip(1).find_map(|line| {
        let mut fields = line.split_whitespace();
        let iface = fields.next()?;
        let destination = fields.next()?;
        (destination == "00000000").then(|| iface.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A fresh, empty directory standing in for `/`.
    fn scratch_root(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("mujina-system-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn finds_the_default_route() {
        let route = "Iface\tDestination\tGateway\tFlags\n\
                     br-lan\t0000A8C0\t00000000\t0001\n\
                     eth0\t00000000\t0100A8C0\t0003\n";
        assert_eq!(default_route_interface(route).as_deref(), Some("eth0"));
        assert_eq!(default_route_interface("Iface\tDestination\n"), None);
    }

    #[test]
    fn reads_name_and_mac_from_a_root() {
        let root = scratch_root("full");
        let p = root.as_path();
        fs::create_dir_all(p.join("proc/sys/kernel")).unwrap();
        fs::create_dir_all(p.join("proc/net")).unwrap();
        fs::create_dir_all(p.join("sys/class/net/lo")).unwrap();
        fs::create_dir_all(p.join("sys/class/net/wlan0")).unwrap();
        fs::write(p.join("proc/sys/kernel/hostname"), "antminer\n").unwrap();
        fs::write(p.join("sys/class/net/lo/address"), "00:00:00:00:00:00\n").unwrap();
        fs::write(p.join("sys/class/net/wlan0/address"), "AA:BB:CC:00:11:22\n").unwrap();
        fs::write(
            p.join("proc/net/route"),
            "Iface\tDestination\nwlan0\t00000000\n",
        )
        .unwrap();

        let info = read_from(p);
        assert_eq!(info.hostname.as_deref(), Some("antminer"));
        assert_eq!(info.mac.as_deref(), Some("aa:bb:cc:00:11:22"));
        assert!(!info.version.is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_files_leave_fields_empty() {
        let root = scratch_root("empty");
        let info = read_from(&root);
        assert_eq!(info.hostname, None);
        assert_eq!(info.mac, None);
        let _ = fs::remove_dir_all(&root);
    }
}
