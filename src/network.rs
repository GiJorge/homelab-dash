use crate::state::{DnsCacheEntry, SharedState};
use reqwest::{Client, StatusCode};
use std::{
    fs,
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::OnceLock,
    time::{Duration, Instant},
};
use tokio::{net::TcpStream, time::timeout};

static HTTP_CLIENT: OnceLock<Client> = OnceLock::new();

fn http_client() -> &'static Client {
    HTTP_CLIENT.get_or_init(|| {
        Client::builder()
            .timeout(Duration::from_millis(1500))
            .connect_timeout(Duration::from_millis(1200))
            .danger_accept_invalid_certs(true)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("failed to build HTTP probe client")
    })
}


pub async fn check_liveness_with_metrics(
    state: &SharedState,
    raw_url: &str,
) -> (&'static str, Option<u64>, String, Option<String>) {
    let start = Instant::now();
    let (status, detail, resolved_ip) = check_liveness(state, raw_url).await;
    let elapsed_ms = start.elapsed().as_millis() as u64;

    if status == "online" {
        ("online", Some(elapsed_ms), detail, resolved_ip)
    } else {
        ("offline", None, detail, resolved_ip)
    }
}

pub async fn check_liveness(
    state: &SharedState,
    raw_url: &str,
) -> (&'static str, String, Option<String>) {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return ("offline", "Empty URL".to_string(), None);
    }

    let has_explicit_scheme = trimmed.starts_with("http://") || trimmed.starts_with("https://");
    let scheme = if trimmed.starts_with("https://") {
        "https"
    } else {
        "http"
    };
    let default_port: u16 = if scheme == "https" { 443 } else { 80 };

    let with_scheme = if has_explicit_scheme {
        trimmed.to_string()
    } else {
        format!("http://{}", trimmed)
    };

    let without_scheme = with_scheme
        .strip_prefix("https://")
        .or_else(|| with_scheme.strip_prefix("http://"))
        .unwrap_or(&with_scheme);

    let authority = without_scheme
        .split('/')
        .next()
        .unwrap_or("")
        .split('?')
        .next()
        .unwrap_or("")
        .split('#')
        .next()
        .unwrap_or("");

    if authority.is_empty() {
        return ("offline", "Invalid Host".to_string(), None);
    }

    let (host, port, has_explicit_port) = parse_host_port(authority, default_port);
    let is_ip = host.parse::<IpAddr>().is_ok();

    if is_ip && !has_explicit_scheme && !has_explicit_port {
        let ip = host.parse::<IpAddr>().unwrap();
        let ip_str = Some(ip.to_string());
        let addr = SocketAddr::new(ip, port);
        return if tcp_connect_addr(addr).await {
            ("online", "TCP OK".to_string(), ip_str)
        } else {
            ("offline", "TCP Connection Failed".to_string(), ip_str)
        };
    }

    let ips: Vec<IpAddr> = if let Ok(ip) = host.parse::<IpAddr>() {
        vec![ip]
    } else {
        match resolve_ips(state, &host, port).await {
            Some(list) if !list.is_empty() => list,
            _ => return ("offline", "DNS Resolution Failed".to_string(), None),
        }
    };

    let active_ip: Option<IpAddr> = {
        let mut found = None;
        for ip in &ips {
            if tcp_connect_addr(SocketAddr::new(*ip, port)).await {
                found = Some(*ip);
                break;
            }
        }
        found
    };

    let ip_str = active_ip
        .or_else(|| ips.first().copied())
        .map(|ip| ip.to_string());

    if active_ip.is_none() {
        if !is_ip {
            invalidate_dns_cache(state, &host);
        }
        return ("offline", "TCP Connection Failed".to_string(), ip_str);
    }

    if !is_ip || has_explicit_scheme {
        let probe_url = build_probe_url(scheme, &host, port, without_scheme);
        match http_status_check(&probe_url).await {
            Ok(code) if is_healthy_status(code) => {
                ("online", format!("HTTP {}", code.as_u16()), ip_str)
            }
            Ok(code) => {
                if !is_ip && code.is_server_error() {
                    invalidate_dns_cache(state, &host);
                }
                ("offline", format!("HTTP {}", code.as_u16()), ip_str)
            }
            Err(reason) => {
                if !is_ip {
                    invalidate_dns_cache(state, &host);
                }
                ("offline", reason, ip_str)
            }
        }
    } else {
        ("online", "TCP OK".to_string(), ip_str)
    }
}


fn build_probe_url(scheme: &str, host: &str, port: u16, without_scheme: &str) -> String {
    let path_and_query = match without_scheme.find('/') {
        Some(idx) => &without_scheme[idx..],
        None => "/",
    };

    let formatted_host = if host.contains(':') {
        format!("[{}]", host)
    } else {
        host.to_string()
    };

    let is_standard_port = (scheme == "http" && port == 80) || (scheme == "https" && port == 443);
    if is_standard_port {
        format!("{}://{}{}", scheme, formatted_host, path_and_query)
    } else {
        format!(
            "{}://{}:{}{}",
            scheme, formatted_host, port, path_and_query
        )
    }
}

async fn http_status_check(url: &str) -> Result<StatusCode, String> {
    let client = http_client();

    let head_resp = client.head(url).send().await;
    match head_resp {
        Ok(resp) => {
            let status = resp.status();
            if status == StatusCode::METHOD_NOT_ALLOWED || status == StatusCode::NOT_IMPLEMENTED {
                let get_resp = client
                    .get(url)
                    .send()
                    .await
                    .map_err(|e| format!("HTTP GET Error: {}", e))?;
                Ok(get_resp.status())
            } else {
                Ok(status)
            }
        }
        Err(head_err) => match client.get(url).send().await {
            Ok(get_resp) => Ok(get_resp.status()),
            Err(_) => Err(format!("HTTP Probe Failed: {}", head_err)),
        },
    }
}

fn is_healthy_status(code: StatusCode) -> bool {
    code.is_success()
        || code.is_redirection()
        || code == StatusCode::UNAUTHORIZED
        || code == StatusCode::FORBIDDEN
        || code == StatusCode::NOT_FOUND
}

fn invalidate_dns_cache(state: &SharedState, host: &str) {
    if let Ok(mut cache) = state.dns_cache.write() {
        cache.remove(host);
    }
}

fn parse_host_port(authority: &str, default_port: u16) -> (String, u16, bool) {
    if authority.starts_with('[') {
        if let Some(end_bracket) = authority.find(']') {
            let host = authority[1..end_bracket].to_string();
            let rest = &authority[end_bracket + 1..];
            if let Some(port_str) = rest.strip_prefix(':') {
                if let Ok(p) = port_str.parse::<u16>() {
                    return (host, p, true);
                }
            }
            return (host, default_port, false);
        }
    }

    if let Some((h, p_str)) = authority.rsplit_once(':') {
        if !h.contains(':') {
            if let Ok(p) = p_str.parse::<u16>() {
                return (h.to_string(), p, true);
            }
        }
    }

    (authority.to_string(), default_port, false)
}

async fn resolve_ips(state: &SharedState, host: &str, port: u16) -> Option<Vec<IpAddr>> {
    if let Some(local_ip) = parse_hosts_files(host) {
        return Some(vec![local_ip]);
    }

    if let Ok(cache) = state.dns_cache.read() {
        if let Some(entry) = cache.get(host) {
            if Instant::now() < entry.expires_at && !entry.ips.is_empty() {
                return Some(entry.ips.clone());
            }
        }
    }

    let lookup_target = format!("{}:{}", host, port);
    let addrs: Vec<SocketAddr> =
        timeout(Duration::from_secs(2), tokio::net::lookup_host(&lookup_target))
            .await
            .ok()?
            .ok()?
            .collect();

    let ips: Vec<IpAddr> = addrs.into_iter().map(|a| a.ip()).collect();
    if ips.is_empty() {
        return None;
    }

    if let Ok(mut cache) = state.dns_cache.write() {
        cache.insert(
            host.to_string(),
            DnsCacheEntry {
                ips: ips.clone(),
                expires_at: Instant::now() + Duration::from_secs(15),
            },
        );
    }

    Some(ips)
}

fn parse_hosts_files(search_host: &str) -> Option<IpAddr> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(prefix) = std::env::var("PREFIX") {
        candidates.push(PathBuf::from(prefix).join("etc/hosts"));
    }
    candidates.push(PathBuf::from("/data/data/com.termux/files/usr/etc/hosts"));
    candidates.push(PathBuf::from("/etc/hosts"));

    let target_lower = search_host.to_lowercase();
    for path in candidates {
        if let Ok(content) = fs::read_to_string(path) {
            for line in content.lines() {
                let line = line.split('#').next().unwrap_or("").trim();
                if line.is_empty() {
                    continue;
                }
                let mut parts = line.split_whitespace();
                if let Some(ip_str) = parts.next() {
                    if let Ok(ip) = ip_str.parse::<IpAddr>() {
                        for alias in parts {
                            if alias.to_lowercase() == target_lower {
                                return Some(ip);
                            }
                        }
                    }
                }
            }
        }
    }
    None
}

async fn tcp_connect_addr(addr: SocketAddr) -> bool {
    timeout(Duration::from_millis(1200), TcpStream::connect(addr))
        .await
        .map(|res| res.is_ok())
        .unwrap_or(false)
}