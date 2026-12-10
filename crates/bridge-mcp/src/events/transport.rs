use super::{EventConfig, Failure};
use base64::{Engine, engine::general_purpose::STANDARD};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::{
    future::Future,
    net::{IpAddr, SocketAddr},
    pin::Pin,
    time::Duration,
};

pub(crate) struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
}
pub(crate) trait Transport: Send + Sync {
    fn post<'a>(
        &'a self,
        url: &'a str,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    ) -> Pin<Box<dyn Future<Output = Result<Reply, Failure>> + Send + 'a>>;
}
pub(crate) struct PublicHttps {
    pub config: EventConfig,
}
impl PublicHttps {
    pub fn url(&self, value: &str) -> Result<reqwest::Url, Failure> {
        let url = reqwest::Url::parse(value).map_err(|_| Failure)?;
        if value.len() > 2048
            || url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
            || url.port_or_known_default() != Some(443)
            || !url
                .host_str()
                .is_some_and(|h| self.config.allowed_callback_hosts.iter().any(|a| a == h))
        {
            return Err(Failure);
        }
        Ok(url)
    }
}
pub(crate) fn public_ip(ip: IpAddr) -> bool {
    let ip = match ip {
        IpAddr::V6(v) => v.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
        _ => ip,
    };
    let blocked = [
        "0.0.0.0/8",
        "10.0.0.0/8",
        "100.64.0.0/10",
        "127.0.0.0/8",
        "169.254.0.0/16",
        "172.16.0.0/12",
        "192.0.0.0/24",
        "192.0.2.0/24",
        "192.88.99.0/24",
        "192.168.0.0/16",
        "198.18.0.0/15",
        "198.51.100.0/24",
        "203.0.113.0/24",
        "224.0.0.0/4",
        "240.0.0.0/4",
        "2001::/23",
        "2001:db8::/32",
        "2002::/16",
        "3fff::/20",
    ];
    if ip.is_ipv6()
        && !"2000::/3"
            .parse::<ipnet::IpNet>()
            .expect("static network")
            .contains(&ip)
    {
        return false;
    }
    !blocked.iter().any(|net| {
        net.parse::<ipnet::IpNet>()
            .expect("static network")
            .contains(&ip)
    })
}
impl Transport for PublicHttps {
    fn post<'a>(
        &'a self,
        url: &'a str,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    ) -> Pin<Box<dyn Future<Output = Result<Reply, Failure>> + Send + 'a>> {
        Box::pin(async move {
            tokio::time::timeout(Duration::from_secs(10), async {
                let url = self.url(url)?;
                let host = url.host_str().ok_or(Failure)?;
                let addresses: Vec<SocketAddr> = tokio::net::lookup_host((host, 443))
                    .await
                    .map_err(|_| Failure)?
                    .collect();
                if addresses.is_empty()
                    || addresses.len() > 32
                    || addresses.iter().any(|a| !public_ip(a.ip()))
                {
                    return Err(Failure);
                }
                // Pin validated addresses. A fresh client avoids cached DNS, proxies and redirects.
                let client = reqwest::Client::builder()
                    .no_proxy()
                    .redirect(reqwest::redirect::Policy::none())
                    .resolve_to_addrs(host, &addresses)
                    .timeout(Duration::from_secs(10))
                    .build()
                    .map_err(|_| Failure)?;
                let mut request = client
                    .post(url)
                    .header("Content-Type", "application/json")
                    .body(body);
                for (name, value) in headers {
                    request = request.header(name, value);
                }
                let mut response = request.send().await.map_err(|_| Failure)?;
                let status = response.status().as_u16();
                let mut body = Vec::new();
                while let Some(chunk) = response.chunk().await.map_err(|_| Failure)? {
                    if body.len() + chunk.len() > 4096 {
                        return Err(Failure);
                    }
                    body.extend_from_slice(&chunk);
                }
                Ok(Reply { status, body })
            })
            .await
            .map_err(|_| Failure)?
        })
    }
}
pub(crate) fn key(secret: &str) -> Result<Vec<u8>, Failure> {
    let bytes = STANDARD
        .decode(secret.strip_prefix("whsec_").ok_or(Failure)?)
        .map_err(|_| Failure)?;
    if !(24..=64).contains(&bytes.len()) {
        return Err(Failure);
    }
    Ok(bytes)
}
pub(crate) fn signature(
    secret: &str,
    id: &str,
    timestamp: i64,
    body: &[u8],
) -> Result<String, Failure> {
    let mut mac = Hmac::<Sha256>::new_from_slice(&key(secret)?).map_err(|_| Failure)?;
    mac.update(format!("{id}.{timestamp}.").as_bytes());
    mac.update(body);
    Ok(format!(
        "v1,{}",
        STANDARD.encode(mac.finalize().into_bytes())
    ))
}
pub(crate) fn headers(
    secret: &str,
    old: Option<&str>,
    id: &str,
    subscription: &str,
    now: i64,
    body: &[u8],
) -> Result<Vec<(String, String)>, Failure> {
    let timestamp = now / 1000;
    let mut sig = signature(secret, id, timestamp, body)?;
    if let Some(old) = old {
        sig.push(' ');
        sig.push_str(&signature(old, id, timestamp, body)?);
    }
    Ok(vec![
        ("webhook-id".into(), id.into()),
        ("webhook-timestamp".into(), timestamp.to_string()),
        ("webhook-signature".into(), sig),
        ("X-MCP-Subscription-Id".into(), subscription.into()),
    ])
}
