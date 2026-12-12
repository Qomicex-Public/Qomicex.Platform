// Copyright (C) 2026 Qomicex Launcher Contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! 桌面网络能力：多播锁不需要处理，系统 DNS 读 resolv.conf（Windows 返回空）。

use std::net::IpAddr;

use crate::{MulticastGuard, NetworkCapabilities, NetworkHost};

pub struct DesktopNetworkHost;

impl NetworkHost for DesktopNetworkHost {
    fn acquire_multicast_lock(&self) -> Option<Box<dyn MulticastGuard>> {
        None
    }

    fn system_dns(&self) -> Vec<IpAddr> {
        read_resolv_conf()
    }

    fn capabilities(&self) -> NetworkCapabilities {
        NetworkCapabilities {
            // TUN 属连接器能力，v0 不在这里声明。
            tun: false,
            raw_socket: cfg!(unix),
        }
    }
}

#[cfg(unix)]
fn read_resolv_conf() -> Vec<IpAddr> {
    let Ok(content) = std::fs::read_to_string("/etc/resolv.conf") else {
        return Vec::new();
    };
    content
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            match (parts.next(), parts.next()) {
                (Some("nameserver"), Some(address)) => address.parse().ok(),
                _ => None,
            }
        })
        .collect()
}

#[cfg(not(unix))]
fn read_resolv_conf() -> Vec<IpAddr> {
    Vec::new()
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
