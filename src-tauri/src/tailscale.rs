use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Connection {
    Lan,
    Tailscale,
    TailscaleDirect,
    TailscaleRelay,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Status {
    Disabled,
    Checking,
    NotInstalled,
    Disconnected,
    PortUnavailable,
    Connected { ip: Ipv4Addr, ipv6: Option<Ipv6Addr> },
}

#[derive(Default)]
pub struct Network {
    pub local_ips: Vec<Ipv4Addr>,
    pub local_ipv6: Option<Ipv6Addr>,
    pub peers: BTreeMap<Ipv4Addr, Connection>,
}

impl Network {
    pub fn admits(&self, source: IpAddr, destination: IpAddr) -> bool {
        match (source, destination) {
            (IpAddr::V4(source), IpAddr::V4(destination)) => {
                self.local_ips.contains(&destination) && self.peers.contains_key(&source)
            }
            _ => false,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct CliStatus {
    backend_state: String,
    #[serde(rename = "TUN")]
    tun: bool,
    #[serde(rename = "TailscaleIPs")]
    tailscale_ips: Option<Vec<IpAddr>>,
    peer: Option<HashMap<String, CliPeer>>,
}

impl CliStatus {
    fn connection_to(&self, ip: Ipv4Addr) -> Option<Connection> {
        self.peer.as_ref()?.values().find(|peer| {
            peer.tailscale_ips.as_ref().is_some_and(|ips| ips.contains(&IpAddr::V4(ip)))
        }).map(CliPeer::connection)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct CliPeer {
    #[serde(rename = "OS")]
    os: String,
    #[serde(rename = "TailscaleIPs")]
    tailscale_ips: Option<Vec<IpAddr>>,
    #[serde(default)]
    active: bool,
    #[serde(default)]
    cur_addr: String,
    #[serde(default)]
    relay: String,
    #[serde(default)]
    peer_relay: String,
}

impl CliPeer {
    fn connection(&self) -> Connection {
        if !self.active {
            Connection::Tailscale
        } else if !self.cur_addr.is_empty() {
            Connection::TailscaleDirect
        } else if !self.peer_relay.is_empty() || !self.relay.is_empty() {
            Connection::TailscaleRelay
        } else {
            Connection::Tailscale
        }
    }
}

pub fn is_shared_ipv4(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V4(ip) if (u32::from(ip) & 0xffc0_0000) == 0x6440_0000)
}

fn v4_addresses(ips: Option<Vec<IpAddr>>) -> impl Iterator<Item = Ipv4Addr> {
    ips.into_iter().flatten().filter_map(|ip| match ip {
        IpAddr::V4(v4) if is_shared_ipv4(ip) => Some(v4),
        _ => None,
    })
}

fn parse_network(data: CliStatus) -> Option<Network> {
    let local_addrs = data.tailscale_ips.unwrap_or_default();
    let local_ipv6 = local_addrs.iter().find_map(|ip| match ip {
        IpAddr::V6(ip) if ip.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0] => Some(*ip),
        _ => None,
    });
    let local_ips: Vec<_> = v4_addresses(Some(local_addrs)).collect();
    if local_ips.is_empty() {
        return None;
    }
    let peers = data
        .peer
        .unwrap_or_default()
        .into_values()
        .filter(|peer| peer.os == "windows")
        .flat_map(|peer| {
            let connection = peer.connection();
            v4_addresses(peer.tailscale_ips).map(move |ip| (ip, connection))
        })
        .collect();
    Some(Network { local_ips, local_ipv6, peers })
}

async fn read_status() -> Result<CliStatus, Status> {
    let exe = std::env::var_os("ProgramFiles")
        .map(PathBuf::from)
        .map(|path| path.join("Tailscale").join("tailscale.exe"))
        .filter(|path| path.is_file())
        .ok_or(Status::NotInstalled)?;
    let mut command = tokio::process::Command::new(exe);
    command.args(["status", "--json"]).kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    let output = tokio::time::timeout(Duration::from_secs(3), command.output())
        .await
        .map_err(|_| Status::Disconnected)?
        .map_err(|_| Status::Disconnected)?;
    let status: CliStatus = serde_json::from_slice(&output.stdout).map_err(|_| Status::Disconnected)?;
    if status.backend_state != "Running" || !status.tun {
        return Err(Status::Disconnected);
    }
    Ok(status)
}

pub async fn read_network() -> Result<Network, Status> {
    parse_network(read_status().await?).ok_or(Status::Disconnected)
}

pub async fn stream_connection(host: &str, managed_peer: bool) -> Connection {
    let Ok(ip) = host.parse::<Ipv4Addr>() else { return Connection::Lan };
    if !is_shared_ipv4(ip.into()) {
        return Connection::Lan;
    }
    // The local CLI snapshot adds no traffic to the stream's network path.
    let result = tokio::time::timeout(Duration::from_millis(150), read_status()).await;
    result.ok().and_then(Result::ok)
        .and_then(|status| status.connection_to(ip))
        .unwrap_or(if managed_peer { Connection::Tailscale } else { Connection::Lan })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_only_assigned_windows_peers_on_the_local_tunnel() {
        let status: CliStatus = serde_json::from_slice(br#"{
            "BackendState":"Running", "TUN":true, "TailscaleIPs":["100.64.0.1","fd7a:115c:a1e0::1"],
            "Peer": {
                "a":{"OS":"windows","TailscaleIPs":["100.64.0.2","192.168.1.5"],"Active":true,"CurAddr":"203.0.113.9:41641","Relay":"sea"},
                "b":{"OS":"windows","TailscaleIPs":["100.64.0.3"],"Active":true,"Relay":"sea"},
                "c":{"OS":"linux","TailscaleIPs":["100.64.0.4"],"Active":true,"Relay":"sea"}
            }
        }"#).unwrap();
        assert_eq!(status.connection_to(Ipv4Addr::new(100, 64, 0, 4)), Some(Connection::TailscaleRelay));
        assert_eq!(status.connection_to(Ipv4Addr::new(100, 64, 0, 5)), None);
        let network = parse_network(status).unwrap();
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        assert_eq!(network.local_ipv6, Some("fd7a:115c:a1e0::1".parse().unwrap()));
        assert!(network.admits(ip("100.64.0.2"), ip("100.64.0.1")));
        assert!(!network.admits(ip("100.64.0.2"), ip("192.168.1.10")));
        assert!(!network.admits(ip("100.64.0.5"), ip("100.64.0.1")));
        assert!(!network.admits(ip("192.168.1.5"), ip("100.64.0.1")));
        assert_eq!(network.peers.len(), 2);
        assert_eq!(
            network.peers[&Ipv4Addr::new(100, 64, 0, 2)],
            Connection::TailscaleDirect
        );
        assert_eq!(
            network.peers[&Ipv4Addr::new(100, 64, 0, 3)],
            Connection::TailscaleRelay
        );
    }
}
