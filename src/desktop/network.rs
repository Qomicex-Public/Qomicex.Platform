// Copyright (C) 2026 Qomicex Launcher Contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! 桌面网络能力：多播锁不需要处理，系统 DNS 按平台枚举。

use std::net::IpAddr;

use crate::{MulticastGuard, NetworkCapabilities, NetworkHost};

pub struct DesktopNetworkHost;

impl NetworkHost for DesktopNetworkHost {
    fn acquire_multicast_lock(&self) -> Option<Box<dyn MulticastGuard>> {
        None
    }

    fn system_dns(&self) -> Vec<IpAddr> {
        system_dns_impl()
    }

    fn capabilities(&self) -> NetworkCapabilities {
        NetworkCapabilities {
            // TUN 属连接器能力，v0 不在这里声明。
            tun: false,
            raw_socket: cfg!(unix),
        }
    }
}

#[cfg(not(windows))]
fn system_dns_impl() -> Vec<IpAddr> {
    let Ok(content) = std::fs::read_to_string("/etc/resolv.conf") else {
        return Vec::new();
    };
    content
        .lines()
        .filter_map(|line| {
            let mut parts = line.trim().split_whitespace();
            match (parts.next(), parts.next()) {
                (Some("nameserver"), Some(address)) => address.parse().ok(),
                _ => None,
            }
        })
        .collect()
}

#[cfg(windows)]
fn system_dns_impl() -> Vec<IpAddr> {
    // 优先读注册表（.NET DnsAddresses 的底层数据源），失败回退 ipconfig 解析。
    let registry = windows_dns_from_registry();
    if !registry.is_empty() {
        return registry;
    }
    ipconfig_dns()
}

#[cfg(windows)]
fn windows_dns_from_registry() -> Vec<IpAddr> {
    use winreg::RegKey;
    use winreg::enums::HKEY_LOCAL_MACHINE;

    let mut addresses: Vec<IpAddr> = Vec::new();
    let Ok(interfaces) = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(r"SYSTEM\CurrentControlSet\Services\Tcpip\Parameters\Interfaces")
    else {
        return addresses;
    };
    for name in interfaces
        .enum_keys()
        .map_while(Result::ok)
        .collect::<Vec<_>>()
    {
        let Ok(interface) = interfaces.open_subkey(&name) else {
            continue;
        };
        for value_name in ["NameServer", "DhcpNameServer"] {
            let Ok(text) = interface.get_value::<String, _>(value_name) else {
                continue;
            };
            for token in text.split(|c: char| c == ',' || c.is_whitespace()) {
                if let Ok(ip) = token.trim().parse::<IpAddr>()
                    && !addresses.contains(&ip)
                {
                    addresses.push(ip);
                }
            }
        }
    }
    addresses
}

#[cfg(windows)]
fn ipconfig_dns() -> Vec<IpAddr> {
    let Ok(output) = std::process::Command::new("ipconfig").arg("/all").output() else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let mut addresses: Vec<IpAddr> = Vec::new();
    for line in text.lines() {
        let mut candidates: Vec<String> = Vec::new();
        if line.contains("DNS") {
            if let Some(separator) = line.rfind(": ") {
                let rest = line[separator + 2..].replace(',', " ");
                candidates.extend(rest.split_whitespace().map(str::to_string));
            }
        } else {
            let rest = line.replace(',', " ");
            let tokens: Vec<&str> = rest.split_whitespace().collect();
            if tokens.len() == 1 {
                candidates.push(tokens[0].to_string());
            }
        }
        for token in &candidates {
            if let Ok(ip) = token.parse::<IpAddr>()
                && !addresses.contains(&ip)
            {
                addresses.push(ip);
            }
        }
    }
    addresses
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capabilities_are_explicit() {
        let capabilities = DesktopNetworkHost.capabilities();
        assert!(!capabilities.tun);
    }
}
