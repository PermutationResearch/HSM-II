use std::{env, io};

pub fn parse_port_env(name: &str) -> Option<u16> {
    env::var(name)
        .ok()
        .and_then(|value| value.parse::<u16>().ok())
}

pub fn build_host_candidates(env_host: Option<String>) -> Vec<String> {
    let mut hosts = Vec::new();
    if let Some(host) = env_host.filter(|h| !h.is_empty()) {
        hosts.push(host);
    }
    for fallback in ["127.0.0.1", "0.0.0.0"] {
        if !hosts.iter().any(|existing| existing == fallback) {
            hosts.push(fallback.to_string());
        }
    }
    hosts
}

pub fn build_port_candidates(
    env_port: Option<u16>,
    fallback_port: Option<u16>,
    default_port: u16,
) -> Vec<u16> {
    let mut ports = Vec::new();
    if let Some(port) = env_port {
        ports.push(port);
    }
    if let Some(port) = fallback_port {
        if !ports.contains(&port) {
            ports.push(port);
        }
    }
    if !ports.contains(&default_port) {
        ports.push(default_port);
    }
    if !ports.contains(&0) {
        ports.push(0);
    }
    ports
}

pub async fn bind_with_retry(
    label: &str,
    hosts: &[String],
    ports: &[u16],
) -> Option<tokio::net::TcpListener> {
    for host in hosts {
        for port in ports {
            let addr = format!("{}:{}", host, port);
            match tokio::net::TcpListener::bind(&addr).await {
                Ok(listener) => {
                    let bound = listener
                        .local_addr()
                        .map(|a| a.to_string())
                        .unwrap_or_else(|_| addr.clone());
                    eprintln!("[HSM-II] {} bound to {}", label, bound);
                    return Some(listener);
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::PermissionDenied | io::ErrorKind::AddrInUse
                    ) =>
                {
                    eprintln!(
                        "[HSM-II] {} cannot bind {}: {} (trying next address)",
                        label, addr, e
                    );
                    continue;
                }
                Err(e) => {
                    eprintln!("[HSM-II] {} fatal bind error {}: {}", label, addr, e);
                    return None;
                }
            }
        }
    }
    eprintln!(
        "[HSM-II] {} could not bind to any host/port combination",
        label
    );
    None
}
