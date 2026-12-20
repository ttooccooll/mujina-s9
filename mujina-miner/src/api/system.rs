//! Version, host name and MAC address of the machine running the miner.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::OnceLock,
};

use crate::api_client::types::SystemInfo;

/// Reads the machine's identity, and keeps it once it is complete.
///
/// At boot the network may not be up yet, so the host name or the
/// default route can be missing at first. Until both are found, each
/// call reads them again, so an early answer does not fix the MAC
/// address of the wrong interface.
#[derive(Debug)]
pub(crate) struct SystemIdentity {
    root: PathBuf,
    complete: OnceLock<SystemInfo>,
}

impl SystemIdentity {
    /// Creates a reader for this machine.
    pub fn new() -> Self {
        Self::with_root("/")
    }

    /// Returns the machine's identity, reading it if not yet complete.
    pub fn get(&self) -> SystemInfo {
        if let Some(info) = self.complete.get() {
            return info.clone();
        }
        let (info, on_default_route) = read_from(&self.root);
        if info.hostname.is_some() && on_default_route {
            let _ = self.complete.set(info.clone());
        }
        info
    }

    fn with_root(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            complete: OnceLock::new(),
        }
    }
}

/// Reads the identity, and whether the MAC address came from the
/// interface on the default route.
fn read_from(root: &Path) -> (SystemInfo, bool) {
    let hostname = fs::read_to_string(root.join("proc/sys/kernel/hostname"))
        .or_else(|_| fs::read_to_string(root.join("etc/hostname")))
        .ok()
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty());

    let (mac, on_default_route) = match read_mac(root) {
        Some((mac, on_default_route)) => (Some(mac), on_default_route),
        None => (None, false),
    };
    let info = SystemInfo {
        version: env!("CARGO_PKG_VERSION").to_string(),
        hostname,
        mac,
    };
    (info, on_default_route)
}

/// Reads the MAC address of the interface on the default route, or else
/// of the first network interface by name. Also returns whether it came
/// from the default route.
///
/// Only interfaces backed by a device count. Bridges, tunnels and
/// container interfaces can get a new address on every boot, which would
/// make the machine look like a different one.
fn read_mac(root: &Path) -> Option<(String, bool)> {
    let net = root.join("sys/class/net");
    let is_device = |iface: &str| net.join(iface).join("device").exists();

    let mut interfaces: Vec<String> = fs::read_dir(&net)
        .map(|dir| {
            dir.flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|iface| is_device(iface))
                .collect()
        })
        .unwrap_or_default();
    interfaces.sort();

    let route = fs::read_to_string(root.join("proc/net/route")).unwrap_or_default();
    let default = default_route_interface(&route).filter(|iface| interfaces.contains(iface));
    if let Some(iface) = &default {
        interfaces.retain(|i| i != iface);
        interfaces.insert(0, iface.clone());
    }

    interfaces.iter().find_map(|iface| {
        let text = fs::read_to_string(net.join(iface).join("address")).ok()?;
        let mac = text.trim().to_lowercase();
        let usable = mac.len() == 17 && mac != "00:00:00:00:00:00";
        usable.then(|| (mac, default.as_ref() == Some(iface)))
    })
}

/// Returns the interface of the IPv4 default route in `/proc/net/route`.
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

    /// An empty directory standing in for `/`, removed when dropped.
    struct ScratchRoot(PathBuf);

    impl ScratchRoot {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("mujina-system-{}-{}", name, std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn write(&self, path: &str, contents: &str) {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }

        /// Adds a network interface; `device` marks it as backed by
        /// hardware.
        fn interface(&self, name: &str, mac: &str, device: bool) {
            self.write(&format!("sys/class/net/{name}/address"), mac);
            if device {
                fs::create_dir_all(self.0.join(format!("sys/class/net/{name}/device"))).unwrap();
            }
        }
    }

    impl Drop for ScratchRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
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
    fn prefers_the_default_route_interface() {
        let root = ScratchRoot::new("route");
        root.write("proc/sys/kernel/hostname", "antminer\n");
        root.write("proc/net/route", "Iface\tDestination\nwlan0\t00000000\n");
        root.interface("lo", "00:00:00:00:00:00\n", false);
        root.interface("eth0", "02:00:00:00:00:01\n", true);
        root.interface("wlan0", "AA:BB:CC:00:11:22\n", true);

        let (info, on_default_route) = read_from(&root.0);

        assert_eq!(info.hostname.as_deref(), Some("antminer"));
        assert_eq!(info.mac.as_deref(), Some("aa:bb:cc:00:11:22"));
        assert!(on_default_route);
        assert!(!info.version.is_empty());
    }

    #[test]
    fn skips_interfaces_without_a_device() {
        let root = ScratchRoot::new("virtual");
        root.write("proc/net/route", "Iface\tDestination\nbr0\t00000000\n");
        root.interface("br0", "02:42:00:00:00:01\n", false);
        root.interface("docker0", "02:42:00:00:00:02\n", false);
        root.interface("eth0", "a0:b0:45:01:02:03\n", true);

        assert_eq!(
            read_mac(&root.0),
            Some(("a0:b0:45:01:02:03".to_string(), false))
        );
    }

    #[test]
    fn missing_files_leave_fields_empty() {
        let root = ScratchRoot::new("empty");
        let (info, _) = read_from(&root.0);
        assert_eq!(info.hostname, None);
        assert_eq!(info.mac, None);
    }

    #[test]
    fn falls_back_to_etc_hostname() {
        let root = ScratchRoot::new("etc");
        root.write("etc/hostname", "bitaxe\n");
        assert_eq!(read_from(&root.0).0.hostname.as_deref(), Some("bitaxe"));
    }

    #[test]
    fn reads_again_until_the_default_route_is_up() {
        let root = ScratchRoot::new("boot");
        let identity = SystemIdentity::with_root(&root.0);
        root.write("proc/sys/kernel/hostname", "antminer\n");
        root.interface("eth0", "a0:b0:45:01:02:03\n", true);
        root.interface("wlan0", "a0:b0:45:0a:0b:0c\n", true);

        // Before the network is up, the first interface stands in.
        assert_eq!(identity.get().mac.as_deref(), Some("a0:b0:45:01:02:03"));

        root.write("proc/net/route", "Iface\tDestination\nwlan0\t00000000\n");
        assert_eq!(identity.get().mac.as_deref(), Some("a0:b0:45:0a:0b:0c"));

        // Once complete, it no longer changes.
        root.write("proc/net/route", "Iface\tDestination\neth0\t00000000\n");
        assert_eq!(identity.get().mac.as_deref(), Some("a0:b0:45:0a:0b:0c"));
    }
}
