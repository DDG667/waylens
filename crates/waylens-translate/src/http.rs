use anyhow::{Context, Result};
use reqwest::{Client, Proxy};
use std::time::Duration;
use waylens_core::{NetworkConfig, ProxyMode};

/// Build a `reqwest::Client` honoring WayLens proxy configuration.
pub fn build_http_client(network: &NetworkConfig) -> Result<Client> {
    let timeout = Duration::from_secs(network.request_timeout_secs.max(5));
    let mut builder = Client::builder()
        .timeout(timeout)
        .connect_timeout(Duration::from_secs(15))
        .user_agent("waylens/0.1");

    match network.proxy_mode {
        ProxyMode::System => {
            // reqwest reads HTTP_PROXY / HTTPS_PROXY / ALL_PROXY from environment by default.
        }
        ProxyMode::Direct => {
            builder = builder.no_proxy();
        }
        ProxyMode::Custom => {
            if let Some(url) = &network.proxy_url {
                let trimmed = url.trim();
                if !trimmed.is_empty() {
                    let proxy = Proxy::all(trimmed)
                        .with_context(|| format!("invalid proxy URL '{trimmed}'"))?;
                    builder = builder.proxy(proxy);
                }
            }
        }
    }

    builder.build().context("failed to build HTTP client")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_clients_for_all_proxy_modes() {
        for (mode, url) in [
            (ProxyMode::System, None),
            (ProxyMode::Direct, None),
            (ProxyMode::Custom, Some("socks5://127.0.0.1:1080".into())),
            (ProxyMode::Custom, Some("http://127.0.0.1:7890".into())),
        ] {
            let cfg = NetworkConfig {
                proxy_mode: mode,
                proxy_url: url,
                ..Default::default()
            };
            assert!(build_http_client(&cfg).is_ok());
        }
    }
}
