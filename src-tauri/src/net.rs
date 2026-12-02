//! Networking helpers that make connecting work without the user knowing
//! anything about networks: which local addresses to gather connection
//! candidates from, automatic router port opening (UPnP) and the Windows
//! Firewall rule. Pairing itself goes through `relay.rs`.

use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use igd_next::aio::tokio::search_gateway;
use igd_next::{PortMappingProtocol, SearchOptions};
use serde::Serialize;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// Fixed UDP ports for the media of each viewer slot. Fixed (instead of
/// random) so they can be opened on the router with UPnP: then the
/// broadcaster is directly reachable from the internet even when the
/// viewer's own network is strict.
pub const MEDIA_PORT_BASE: u16 = 9900;
pub const MEDIA_PORT_COUNT: u16 = 10;

/// A globally routable IPv6 address (2000::/3). Many home connections in
/// Brazil have native IPv6: two such PCs reach each other directly, with no
/// NAT in the way — often the easiest path between two different houses.
fn is_global_ipv6(ip: &Ipv6Addr) -> bool {
    (ip.segments()[0] & 0xe000) == 0x2000
}

/// Local addresses worth gathering ICE candidates from: every real IPv4
/// interface except link-local (169.254.x.x, what Windows gives an adapter
/// without DHCP) and loopback, plus global IPv6 addresses. Binding the
/// wildcard instead can hang candidate gathering forever on machines with
/// dead virtual adapters (VPN clients, Hyper-V, WSL, Docker).
pub fn usable_local_ips() -> Vec<IpAddr> {
    let mut v4: Vec<IpAddr> = Vec::new();
    let mut v6: Vec<IpAddr> = Vec::new();
    for (_, ip) in local_ip_address::list_afinet_netifas().unwrap_or_default() {
        match ip {
            IpAddr::V4(a) if !a.is_link_local() && !a.is_loopback() && !a.is_unspecified() => v4.push(ip),
            IpAddr::V6(a) if is_global_ipv6(&a) => v6.push(ip),
            _ => {}
        }
    }
    v4.sort();
    v4.dedup();
    v6.sort();
    v6.dedup();
    // Windows keeps a permanent and several temporary (privacy) IPv6
    // addresses per adapter; a few are plenty.
    v6.truncate(3);
    v4.extend(v6);
    v4
}

/// The ICE bind list for a peer connection: every usable interface on
/// `port` (0 = random).
pub fn ice_udp_addrs(port: u16) -> Vec<String> {
    let ips = usable_local_ips();
    if ips.is_empty() {
        return vec![format!("0.0.0.0:{port}")];
    }
    ips.into_iter().map(|ip| SocketAddr::new(ip, port).to_string()).collect()
}

/// The interface the OS would use to reach `target` (no packet is sent:
/// "connecting" a UDP socket only picks a route).
fn local_ip_towards(target: IpAddr) -> Option<IpAddr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect((target, 9)).ok()?;
    socket.local_addr().ok().map(|a| a.ip())
}

/// Result of trying to open the ports on the router.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum InternetAccess {
    /// Media ports opened; viewers can reach this PC at this public address.
    Open { external_ip: String },
    /// The router answered but its "public" address is itself private or
    /// shared (CGNAT, common with mobile and some fiber ISPs): opening
    /// ports there can't make this PC reachable from the internet.
    Cgnat { external_ip: String },
    /// No UPnP router found (disabled in the router, or a corporate/
    /// university network).
    Unavailable { reason: String },
}

fn is_shared_or_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_private() || v4.is_loopback() || v4.is_link_local() || (o[0] == 100 && (64..128).contains(&o[1]))
        }
        IpAddr::V6(_) => false,
    }
}

/// Router port mappings this broadcast created, removed again by
/// [`PortMappings::remove`].
pub struct PortMappings {
    gateway: Option<igd_next::aio::Gateway<igd_next::aio::tokio::Tokio>>,
    mapped: Vec<(PortMappingProtocol, u16)>,
}

impl PortMappings {
    pub async fn remove(self) {
        let Some(gateway) = self.gateway else { return };
        for (protocol, port) in self.mapped {
            let _ = gateway.remove_port(protocol, port).await;
        }
    }
}

/// Asks the router (UPnP) to forward the media UDP ports to this PC. Best
/// effort and quick: gives up after a few seconds and simply reports why.
/// Connections usually work without it (STUN "hole punching"); it rescues
/// the cases where the viewer's network is strict.
pub async fn open_router_ports() -> (InternetAccess, PortMappings) {
    let none = |reason: String| (InternetAccess::Unavailable { reason }, PortMappings { gateway: None, mapped: vec![] });
    let options = SearchOptions { timeout: Some(Duration::from_secs(4)), ..Default::default() };
    let gateway = match search_gateway(options).await {
        Ok(g) => g,
        Err(e) => return none(format!("roteador sem UPnP ({e})")),
    };
    let external_ip = match gateway.get_external_ip().await {
        Ok(ip) => ip,
        Err(e) => return none(format!("o roteador não informou o IP externo ({e})")),
    };
    let Some(local_ip) = local_ip_towards(gateway.addr.ip()) else {
        return none("não foi possível descobrir o IP local".into());
    };

    let mut mapped = Vec::new();
    let lease = 4 * 3600;
    for port in MEDIA_PORT_BASE..MEDIA_PORT_BASE + MEDIA_PORT_COUNT {
        let udp = SocketAddr::new(local_ip, port);
        if gateway.add_port(PortMappingProtocol::UDP, port, udp, lease, "screen_streaming").await.is_ok() {
            mapped.push((PortMappingProtocol::UDP, port));
        }
    }
    let opened = !mapped.is_empty();
    let mappings = PortMappings { gateway: Some(gateway), mapped };

    let access = if is_shared_or_private(external_ip) {
        InternetAccess::Cgnat { external_ip: external_ip.to_string() }
    } else if !opened {
        InternetAccess::Unavailable { reason: "o roteador recusou abrir a porta".into() }
    } else {
        InternetAccess::Open { external_ip: external_ip.to_string() }
    };
    (access, mappings)
}

/// Name of the Windows Firewall rule the app (or its installer) creates.
pub const FIREWALL_RULE_NAME: &str = "Screen Streaming";

fn netsh(args: &[&str]) -> Option<std::process::Output> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("netsh").args(args).creation_flags(CREATE_NO_WINDOW).output().ok()
}

/// Whether an inbound "allow" rule for this app exists. Reading rules
/// doesn't need administrator rights.
pub fn firewall_rule_exists() -> bool {
    let name = format!("name={FIREWALL_RULE_NAME}");
    netsh(&["advfirewall", "firewall", "show", "rule", &name]).is_some_and(|o| o.status.success())
}

/// Creates the inbound allow rule for this exe, asking Windows for
/// administrator permission (the normal UAC prompt). Without it, Windows
/// Firewall silently drops viewers' connections on networks marked
/// "Public" — one of the most common "it doesn't connect" causes.
pub fn add_firewall_rule_elevated() -> Result<(), BoxError> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

    let exe = std::env::current_exe()?;
    let exe = exe.to_string_lossy();
    let args = format!(
        "advfirewall firewall add rule name=\"{FIREWALL_RULE_NAME}\" dir=in action=allow program=\"{exe}\" enable=yes profile=any"
    );
    let result = unsafe {
        ShellExecuteW(
            None,
            &HSTRING::from("runas"),
            &HSTRING::from("netsh"),
            &HSTRING::from(args),
            PCWSTR::null(),
            SW_HIDE,
        )
    };
    // ShellExecute returns a value > 32 on success.
    if result.0 as isize <= 32 {
        return Err("permissão de administrador negada".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_cgnat_and_private_external_addresses() {
        assert!(is_shared_or_private("100.72.1.2".parse().unwrap()));
        assert!(is_shared_or_private("192.168.0.1".parse().unwrap()));
        assert!(!is_shared_or_private("177.10.20.30".parse().unwrap()));
    }

    #[test]
    fn only_global_ipv6_is_used() {
        assert!(is_global_ipv6(&"2804:14c:1::5".parse().unwrap()));
        assert!(!is_global_ipv6(&"fe80::1".parse().unwrap()));
        assert!(!is_global_ipv6(&"fd00::1".parse().unwrap()));
        assert!(!is_global_ipv6(&"::1".parse().unwrap()));
    }
}
