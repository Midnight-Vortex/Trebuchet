//! Network helpers of the server settings ("Network Configuration"): local adapters, port test, connection info.
//!
//! Port of `TrebuchetLib/Services/NetworkTools.cs`, the port list of `SettingFields/NetworkInfoField.OnTestPorts` and
//! `Utils.BuildConnectionInfo`.

use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, UdpSocket};

use netdev::interface::types::InterfaceType;

/// Message of a free port (the GUI shows its own translation).
pub const PORT_FREE: &str = "Free";

/// Message of a port number outside 1–65535.
pub const PORT_INVALID: &str = "Invalid port";

/// A local IPv4 address of a network adapter (C# `NetworkAdapterInfo`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkAdapterInfo {
    /// Adapter description (Windows) or interface name.
    pub name: String,
    /// IPv4 address.
    pub address: String,
    /// MAC address as `AA-BB-CC-DD-EE-FF`, empty when the adapter has none.
    pub mac_address: String,
}

impl std::fmt::Display for NetworkAdapterInfo {
    /// `address — name`, as listed in the GUI.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} — {}", self.address, self.name)
    }
}

/// The IPv4 addresses of the adapters that are up, without loopback and tunnel adapters (C# `GetLocalAdapters`).
pub fn local_adapters() -> Vec<NetworkAdapterInfo> {
    let mut result = Vec::new();
    for interface in netdev::get_interfaces() {
        if !interface.is_oper_up()
            || interface.is_loopback()
            || matches!(interface.if_type, InterfaceType::Loopback | InterfaceType::Tunnel)
        {
            continue;
        }
        let name = interface.description.clone().filter(|d| !d.is_empty()).unwrap_or_else(|| interface.name.clone());
        let mac = interface.mac_addr.map(|mac| format_mac(&mac.octets())).unwrap_or_default();
        for address in interface.ipv4_addrs() {
            result.push(NetworkAdapterInfo {
                name: name.clone(),
                address: address.to_string(),
                mac_address: mac.clone(),
            });
        }
    }
    result
}

/// `AA-BB-CC-DD-EE-FF` (C# `FormatMac`); empty for no address or an all-zero one.
fn format_mac(bytes: &[u8]) -> String {
    if bytes.iter().all(|&b| b == 0) {
        return String::new();
    }
    bytes.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join("-")
}

/// Protocol of a port test.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PortProtocol {
    /// UDP.
    Udp,
    /// TCP.
    Tcp,
}

/// Result of a port test (C# `PortTestResult` without the label).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortTestResult {
    /// Tested port.
    pub port: i32,
    /// Tested protocol.
    pub protocol: PortProtocol,
    /// The port could be bound.
    pub available: bool,
    /// [`PORT_FREE`], [`PORT_INVALID`], or the socket error as `Name: message`.
    pub message: String,
}

/// Whether a port can be bound locally (C# `TestPort`). A port used by a running server is reported as in use.
/// Reachability from the internet still depends on port forwarding and firewall rules. `bind_address` is the
/// MultiHome address when it is on; an empty or unreadable one means every address.
pub fn test_port(port: i32, protocol: PortProtocol, bind_address: Option<&str>) -> PortTestResult {
    let result = |available: bool, message: String| PortTestResult { port, protocol, available, message };
    let Ok(port_number) = u16::try_from(port) else {
        return result(false, PORT_INVALID.to_owned());
    };
    if port_number == 0 {
        return result(false, PORT_INVALID.to_owned());
    }
    let address = bind_address
        .map(str::trim)
        .and_then(|text| text.parse::<IpAddr>().ok())
        .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    let endpoint = SocketAddr::new(address, port_number);
    let bound = match protocol {
        PortProtocol::Udp => UdpSocket::bind(endpoint).map(drop),
        PortProtocol::Tcp => TcpListener::bind(endpoint).map(drop),
    };
    match bound {
        Ok(()) => result(true, PORT_FREE.to_owned()),
        Err(error) => result(false, format!("{}: {error}", socket_error_name(&error))),
    }
}

/// The .NET `SocketError` name of common bind errors (the C# message shows it like DSL 1.9.3).
fn socket_error_name(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::AddrInUse => "AddressAlreadyInUse".to_owned(),
        io::ErrorKind::AddrNotAvailable => "AddressNotAvailable".to_owned(),
        io::ErrorKind::PermissionDenied => "AccessDenied".to_owned(),
        io::ErrorKind::InvalidInput => "InvalidArgument".to_owned(),
        kind => format!("{kind:?}"),
    }
}

/// Which server port a test is for (the GUI shows the setting name).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ServerPortKind {
    /// Game client port (UDP).
    GameClient,
    /// Raw UDP port: game port + 1.
    RawUdp,
    /// Source query port (UDP).
    SourceQuery,
    /// RCon port (TCP), only when RCon is on.
    RCon,
}

/// One port test of a server save.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerPortTest {
    /// The tested server port.
    pub kind: ServerPortKind,
    /// The result.
    pub result: PortTestResult,
}

/// The ports of a save to test (C# `NetworkInfoField.OnTestPorts`): game (UDP), raw = game + 1 (UDP), query (UDP) and,
/// with RCon on, RCon (TCP).
pub fn server_ports(
    game_port: i32,
    query_port: i32,
    rcon_port: i32,
    rcon_enabled: bool,
) -> Vec<(ServerPortKind, i32, PortProtocol)> {
    let mut ports = vec![
        (ServerPortKind::GameClient, game_port, PortProtocol::Udp),
        (ServerPortKind::RawUdp, game_port.saturating_add(1), PortProtocol::Udp),
        (ServerPortKind::SourceQuery, query_port, PortProtocol::Udp),
    ];
    if rcon_enabled {
        ports.push((ServerPortKind::RCon, rcon_port, PortProtocol::Tcp));
    }
    ports
}

/// Tests the ports of a save; `bind_address` is the MultiHome address when MultiHome is on.
pub fn test_server_ports(
    game_port: i32,
    query_port: i32,
    rcon_port: i32,
    rcon_enabled: bool,
    bind_address: Option<&str>,
) -> Vec<ServerPortTest> {
    server_ports(game_port, query_port, rcon_port, rcon_enabled)
        .into_iter()
        .map(|(kind, port, protocol)| ServerPortTest { kind, result: test_port(port, protocol, bind_address) })
        .collect()
}

/// The values of the "Copy connection info" text, already expanded like the C# macros (`{servername}`, `{ip}`,
/// `{game_port}`, `{steam_port}`, `{server_revision}`, `{engine_version}`, `{branch_name}`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ConnectionInfo {
    /// Server name.
    pub name: String,
    /// Connect address (external IP, else MultiHome, else 127.0.0.1).
    pub ip: String,
    /// Game client port.
    pub game_port: i32,
    /// Source query port.
    pub query_port: i32,
    /// Server password; the line is left out when empty.
    pub password: String,
    /// Server build id.
    pub server_revision: String,
    /// `UE4` or `UE5`.
    pub engine_version: String,
    /// Edition display name.
    pub branch_name: String,
}

/// The "Copy connection info" text (C# `Utils.BuildConnectionInfo`), lines joined with the platform line break.
pub fn connection_info_text(info: &ConnectionInfo) -> String {
    let mut lines = vec![
        format!("Name: {}", info.name),
        format!("IP: {}:{}", info.ip, info.game_port),
        format!("Query: {}:{}", info.ip, info.query_port),
    ];
    if !info.password.is_empty() {
        lines.push(format!("Password: {}", info.password));
    }
    lines.push(format!("Version: {} ({}, {})", info.server_revision, info.engine_version, info.branch_name));
    lines.join(if cfg!(windows) { "\r\n" } else { "\n" })
}

#[cfg(test)]
mod tests {
    use super::*;

    // ConsoleHotkeyChecks (ServerStabilityChecks): the port test.
    #[test]
    fn port_test() {
        let holder = UdpSocket::bind("0.0.0.0:0").unwrap();
        let used = i32::from(holder.local_addr().unwrap().port());
        let result = test_port(used, PortProtocol::Udp, None);
        assert!(!result.available && !result.message.is_empty(), "Used UDP port is reported with the socket error");
        assert!(result.message.starts_with("AddressAlreadyInUse: "), "{}", result.message);

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let free = i32::from(listener.local_addr().unwrap().port());
        drop(listener);
        let result = test_port(free, PortProtocol::Tcp, None);
        assert!(result.available && result.message == PORT_FREE, "Free TCP port is reported as available");
        assert!(test_port(free, PortProtocol::Tcp, Some(" 127.0.0.1 ")).available, "MultiHome address is used");
        assert!(test_port(free, PortProtocol::Tcp, Some("not an ip")).available, "Unreadable address binds to any");

        for invalid in [0, -1, 65_536, 270_150] {
            let result = test_port(invalid, PortProtocol::Tcp, None);
            assert!(!result.available && result.message == PORT_INVALID, "Invalid port is rejected");
        }
    }

    #[test]
    fn server_port_list() {
        let ports = server_ports(7777, 27015, 25575, false);
        assert_eq!(
            ports,
            [
                (ServerPortKind::GameClient, 7777, PortProtocol::Udp),
                (ServerPortKind::RawUdp, 7778, PortProtocol::Udp),
                (ServerPortKind::SourceQuery, 27015, PortProtocol::Udp),
            ]
        );
        assert_eq!(server_ports(7777, 27015, 25575, true)[3], (ServerPortKind::RCon, 25575, PortProtocol::Tcp));
        let results = test_server_ports(65_535, 0, 99_999, true, None);
        assert_eq!(results.len(), 4);
        assert_eq!(results[1].result.message, PORT_INVALID, "Game port 65535 gives raw port 65536");
        assert!(!results[2].result.available && !results[3].result.available);
    }

    #[test]
    fn connection_info() {
        let mut info = ConnectionInfo {
            name: "My Server".into(),
            ip: "1.2.3.4".into(),
            game_port: 7777,
            query_port: 27015,
            password: "pw".into(),
            server_revision: "123456".into(),
            engine_version: "UE5".into(),
            branch_name: "Enhanced".into(),
        };
        let newline = if cfg!(windows) { "\r\n" } else { "\n" };
        let expected = [
            "Name: My Server",
            "IP: 1.2.3.4:7777",
            "Query: 1.2.3.4:27015",
            "Password: pw",
            "Version: 123456 (UE5, Enhanced)",
        ];
        assert_eq!(connection_info_text(&info), expected.join(newline));
        info.password.clear();
        assert!(!connection_info_text(&info).contains("Password"));
    }

    #[test]
    fn adapters() {
        assert_eq!(format_mac(&[0x00, 0x1A, 0x2B, 0x3C, 0x4D, 0x5E]), "00-1A-2B-3C-4D-5E");
        assert_eq!(format_mac(&[0; 6]), "");
        // Whatever this machine has: never loopback, always IPv4.
        for adapter in local_adapters() {
            let address: Ipv4Addr = adapter.address.parse().unwrap();
            assert!(!address.is_loopback());
            assert!(adapter.to_string().starts_with(&adapter.address));
        }
        let display =
            NetworkAdapterInfo { name: "eth0".into(), address: "10.0.0.2".into(), mac_address: String::new() };
        assert_eq!(display.to_string(), "10.0.0.2 — eth0");
    }
}
