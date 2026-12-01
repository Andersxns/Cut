//! Searches over Tor: a tiny SOCKS5 server (RFC 1928/1929) stands in for Tor
//! and records what Cut asks it for.

use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[derive(Debug, Clone, PartialEq)]
struct Seen {
    host: String,
    port: u16,
    atyp: u8,
    user: String,
}

async fn handle(mut client: TcpStream, seen: Arc<Mutex<Vec<Seen>>>) -> std::io::Result<()> {
    let mut head = [0u8; 2];
    client.read_exact(&mut head).await?;
    let mut methods = vec![0u8; head[1] as usize];
    client.read_exact(&mut methods).await?;
    let auth = methods.contains(&0x02);
    client.write_all(&[5, if auth { 0x02 } else { 0x00 }]).await?;
    let mut user = String::new();
    if auth {
        let mut v = [0u8; 2];
        client.read_exact(&mut v).await?;
        let mut name = vec![0u8; v[1] as usize];
        client.read_exact(&mut name).await?;
        let mut plen = [0u8; 1];
        client.read_exact(&mut plen).await?;
        let mut pass = vec![0u8; plen[0] as usize];
        client.read_exact(&mut pass).await?;
        user = String::from_utf8_lossy(&name).into_owned();
        client.write_all(&[1, 0]).await?;
    }
    let mut request = [0u8; 4];
    client.read_exact(&mut request).await?;
    let atyp = request[3];
    let host = match atyp {
        3 => {
            let mut len = [0u8; 1];
            client.read_exact(&mut len).await?;
            let mut name = vec![0u8; len[0] as usize];
            client.read_exact(&mut name).await?;
            String::from_utf8_lossy(&name).into_owned()
        }
        _ => {
            let mut ip = [0u8; 4];
            client.read_exact(&mut ip).await?;
            ip.iter().map(|b| b.to_string()).collect::<Vec<_>>().join(".")
        }
    };
    let mut port = [0u8; 2];
    client.read_exact(&mut port).await?;
    let port = u16::from_be_bytes(port);
    seen.lock().unwrap().push(Seen { host: host.clone(), port, atyp, user });
    // "test.invalid" stands for the test's own web server.
    let target = if host == "test.invalid" { format!("127.0.0.1:{port}") } else { format!("{host}:{port}") };
    let mut upstream = TcpStream::connect(target).await?;
    client.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
    tokio::io::copy_bidirectional(&mut client, &mut upstream).await?;
    Ok(())
}

async fn socks_server() -> (u16, Arc<Mutex<Vec<Seen>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let record = seen.clone();
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            tokio::spawn(handle(client, record.clone()));
        }
    });
    (port, seen)
}

async fn web_server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]);
                let path = request.split_whitespace().nth(1).unwrap_or("/").to_string();
                let body = format!("hello from {path}");
                let _ = socket.write_all(format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).as_bytes()).await;
            });
        }
    });
    port
}

#[tokio::test]
async fn searches_go_through_tor_with_a_circuit_each() {
    let (socks_port, seen) = socks_server().await;
    let web_port = web_server().await;
    // As Cut Browser starts a Tor window's Cut Search. Set before the
    // settings are first read.
    unsafe {
        std::env::set_var("CUT_TOR", format!("127.0.0.1:{socks_port}"));
        std::env::set_var("CUT_NETWORK_FIXED", "1");
        std::env::set_var("CUT_DATA_DIR", std::env::temp_dir().join("cut-tor-test"));
    }
    use cut_search::net::client::{Fetch, Upstream};
    use cut_search::net::settings::get_network_settings;

    let settings = get_network_settings();
    assert_eq!(settings.mode, "tor");
    assert_eq!(settings.bypass, "", "a fixed Tor connection sends everything to Tor");

    let url = format!("http://test.invalid:{web_port}/through-tor");
    let first = Upstream::isolated(true, false);
    let second = Upstream::isolated(true, false);
    assert_eq!(first.text(&url, Fetch::get(5000)).await.unwrap(), "hello from /through-tor");
    assert_eq!(second.text(&url, Fetch::get(5000)).await.unwrap(), "hello from /through-tor");

    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2);
    for s in &seen {
        assert_eq!(s.host, "test.invalid", "host names are resolved by Tor, not locally");
        assert_eq!(s.atyp, 3);
        assert_eq!(s.port, web_port);
        assert!(s.user.starts_with("cut-"), "{}", s.user);
    }
    assert_ne!(seen[0].user, seen[1].user, "each search gets its own SOCKS identity, so its own circuit");
}
