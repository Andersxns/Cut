//! DNS over HTTPS (RFC 8484, wire format) for Cut's direct connections, so the
//! local network and ISP can't see which engines Cut is talking to.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};

const MIN_TTL: u32 = 30;
const MAX_TTL: u32 = 3600;

#[derive(Debug, PartialEq, Eq, Clone)]
pub struct Record {
    pub address: IpAddr,
    pub ttl: u32,
}

pub fn encode_query(name: &str, record_type: u8) -> Result<Vec<u8>, String> {
    let mut out = vec![0x00, 0x00, 0x01, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];
    for label in name.trim_end_matches('.').split('.') {
        if label.is_empty() || label.len() > 63 || !label.is_ascii() {
            return Err(format!("invalid DNS name: {name}"));
        }
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.extend_from_slice(&[0x00, 0x00, record_type, 0x00, 0x01]);
    Ok(out)
}

pub fn decode_response(buf: &[u8]) -> Result<Vec<Record>, String> {
    let short = || "truncated DNS response".to_string();
    if buf.len() < 12 {
        return Err(short());
    }
    let rcode = buf[3] & 0x0f;
    if rcode == 3 {
        return Ok(vec![]);
    }
    if rcode != 0 {
        return Err(format!("DNS error code {rcode}"));
    }
    let u16_at = |at: usize| -> Result<u16, String> { buf.get(at..at + 2).map(|b| u16::from_be_bytes([b[0], b[1]])).ok_or_else(short) };
    let mut offset = 12usize;
    let skip_name = |offset: &mut usize| -> Result<(), String> {
        loop {
            let length = *buf.get(*offset).ok_or_else(short)?;
            if length == 0 {
                *offset += 1;
                return Ok(());
            }
            if length & 0xc0 == 0xc0 {
                *offset += 2;
                return Ok(());
            }
            *offset += length as usize + 1;
        }
    };
    let questions = u16_at(4)?;
    let answers = u16_at(6)?;
    for _ in 0..questions {
        skip_name(&mut offset)?;
        offset += 4;
    }
    let mut records = Vec::new();
    for _ in 0..answers {
        skip_name(&mut offset)?;
        let kind = u16_at(offset)?;
        let ttl = buf.get(offset + 4..offset + 8).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]])).ok_or_else(short)?;
        let length = u16_at(offset + 8)? as usize;
        offset += 10;
        let data = buf.get(offset..offset + length).ok_or_else(short)?;
        if kind == 1 && length == 4 {
            records.push(Record { address: IpAddr::V4(Ipv4Addr::new(data[0], data[1], data[2], data[3])), ttl });
        }
        if kind == 28 && length == 16 {
            let octets: [u8; 16] = data.try_into().unwrap();
            records.push(Record { address: IpAddr::V6(Ipv6Addr::from(octets)), ttl });
        }
        offset += length;
    }
    Ok(records)
}

static RESOLVER_CLIENT: LazyLock<reqwest::Client> =
    LazyLock::new(|| reqwest::Client::builder().no_proxy().pool_idle_timeout(Duration::from_secs(30)).build().expect("DNS client"));

/// Addresses by "endpoint name", with when they expire.
type Cache = HashMap<String, (Vec<IpAddr>, Instant)>;

static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(Default::default);

async fn query(endpoint: &str, name: &str, record_type: u8) -> Result<Vec<Record>, String> {
    let message = encode_query(name, record_type)?;
    let url = format!("{endpoint}?dns={}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(message));
    let response =
        RESOLVER_CLIENT.get(url).header("accept", "application/dns-message").timeout(Duration::from_secs(4)).send().await.map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("DoH server returned HTTP {}", response.status().as_u16()));
    }
    decode_response(&response.bytes().await.map_err(|e| e.to_string())?)
}

pub async fn resolve_over_https(endpoint: &str, name: &str) -> Result<Vec<IpAddr>, String> {
    let key = format!("{endpoint} {name}");
    if let Some((addrs, expires)) = CACHE.lock().unwrap().get(&key)
        && *expires > Instant::now()
    {
        return Ok(addrs.clone());
    }
    let (v4, v6) = tokio::join!(query(endpoint, name, 1), query(endpoint, name, 28));
    let mut records = Vec::new();
    let mut failure = None;
    for result in [v4, v6] {
        match result {
            Ok(list) => records.extend(list),
            Err(err) => failure = Some(err),
        }
    }
    if records.is_empty() {
        return Err(failure.unwrap_or_else(|| format!("no DNS records for {name}")));
    }
    let ttl = records.iter().map(|r| r.ttl).min().unwrap_or(MIN_TTL).clamp(MIN_TTL, MAX_TTL);
    // IPv4 first, as Node's resolver orders them.
    let mut addrs: Vec<IpAddr> = records.iter().filter(|r| r.address.is_ipv4()).map(|r| r.address).collect();
    addrs.extend(records.iter().filter(|r| r.address.is_ipv6()).map(|r| r.address));
    let mut cache = CACHE.lock().unwrap();
    if cache.len() > 2000 {
        cache.clear();
    }
    cache.insert(key, (addrs.clone(), Instant::now() + Duration::from_secs(ttl as u64)));
    Ok(addrs)
}

/// reqwest resolver. `strict` never falls back to the operating system's resolver.
pub struct DohResolver {
    pub endpoint: String,
    pub strict: bool,
}

impl Resolve for DohResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let endpoint = self.endpoint.clone();
        let strict = self.strict;
        Box::pin(async move {
            let host = name.as_str().to_string();
            if let Ok(ip) = host.parse::<IpAddr>() {
                return Ok(Box::new(std::iter::once(SocketAddr::new(ip, 0))) as Addrs);
            }
            match resolve_over_https(&endpoint, &host).await {
                Ok(addrs) => Ok(Box::new(addrs.into_iter().map(|ip| SocketAddr::new(ip, 0))) as Addrs),
                Err(err) if strict => Err(format!("DNS over HTTPS failed for {host}: {err}").into()),
                Err(_) => {
                    let found: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
                    Ok(Box::new(found.into_iter()) as Addrs)
                }
            }
        })
    }
}

pub fn resolver(endpoint: String, strict: bool) -> Arc<DohResolver> {
    Arc::new(DohResolver { endpoint, strict })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_encode_and_decode() {
        let query = encode_query("example.com", 1).unwrap();
        assert_eq!(u16::from_be_bytes([query[4], query[5]]), 1, "one question");
        assert_eq!(&query[12..20], &[7, b'e', b'x', b'a', b'm', b'p', b'l', b'e']);
        // Response: the question echoed, then one A record using a name pointer.
        let answer = [0xc0, 0x0c, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x0e, 0x10, 0x00, 0x04, 93, 184, 215, 14];
        let header = [0x00, 0x00, 0x81, 0x80, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00];
        let response = [&header[..], &query[12..], &answer[..]].concat();
        assert_eq!(decode_response(&response).unwrap(), vec![Record { address: "93.184.215.14".parse().unwrap(), ttl: 3600 }]);
        let mut nxdomain = header;
        nxdomain[3] = 0x83;
        let empty = [&nxdomain[..6], &[0, 0, 0, 0, 0, 0], &query[12..]].concat();
        assert_eq!(decode_response(&empty).unwrap(), vec![]);
    }
}
