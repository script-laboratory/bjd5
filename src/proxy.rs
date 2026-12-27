//! Explicit HTTP/1 forward proxy. CONNECT carries opaque bytes, not decrypted HTTP.
use super::*;
use axum::body::Body;
use hyper::{
    HeaderMap, Method, Request, Response, StatusCode, Uri, body::Incoming, header,
    server::conn::http1, service::service_fn, upgrade::OnUpgrade,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::{convert::Infallible, sync::LazyLock};
use tokio::sync::mpsc;

type HttpResult<T> = std::result::Result<T, StatusCode>;
type Tunnel = (OnUpgrade, TcpStream);

pub fn prepare(s: &mut Server) -> Result<()> {
    ensure!(
        s.target.is_empty(),
        "フォワードプロキシでは固定の転送先を指定できません"
    );
    ensure!(
        s.allow.iter().all(|net| net.prefix_len() != 0),
        "接続元 ACL に社内の IP 範囲を指定してください（/0 は使用できません）"
    );
    for (ports, default) in [(&mut s.http_ports, 80), (&mut s.connect_ports, 443)] {
        if ports.is_empty() {
            ports.push(default);
        }
        ensure!(!ports.contains(&0), "ポートは 1〜65535 の整数です");
    }
    for domain in s.allow_domains.iter_mut().chain(&mut s.deny_domains) {
        *domain = normalize(domain);
        ensure!(
            valid_domain(domain),
            "ドメイン名を確認してください: {domain}"
        );
    }
    Ok(())
}

fn normalize(host: &str) -> String {
    host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase()
}

fn valid_domain(host: &str) -> bool {
    host.len() <= 253
        && host.contains('.')
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        && host
            .rsplit('.')
            .next()
            .is_some_and(|last| last.bytes().any(|b| b.is_ascii_alphabetic()))
}

fn matches_any(host: &str, domains: &[String]) -> bool {
    domains.iter().any(|domain| {
        host == domain
            || host
                .strip_suffix(domain)
                .is_some_and(|prefix| prefix.ends_with('.'))
    })
}

// Check the actual address passed to connect, including IPv4-mapped IPv6.
fn external(ip: IpAddr) -> bool {
    static EXCLUDED: LazyLock<Vec<ipnet::IpNet>> = LazyLock::new(|| {
        [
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
            "224.0.0.0/3",
            "2001::/23",
            "2001:db8::/32",
            "2002::/16",
            "3fff::/20",
        ]
        .into_iter()
        .map(|net| net.parse().unwrap())
        .collect()
    });
    let ip = ip.to_canonical();
    if let IpAddr::V6(v6) = ip
        && v6.segments()[0] & 0xe000 != 0x2000
    {
        return false;
    }
    !EXCLUDED.iter().any(|net| net.contains(&ip))
}

struct Destination {
    host: String,
    port: u16,
}

impl Destination {
    fn parse(s: &Server, method: &Method, uri: &Uri) -> HttpResult<Self> {
        let tunnel = method == Method::CONNECT;
        let authority = uri.authority().ok_or(StatusCode::BAD_REQUEST)?;
        let raw = authority.host();
        if authority.as_str().contains('@')
            || raw.is_empty()
            || (tunnel && (uri.scheme().is_some() || uri.path_and_query().is_some()))
            || (!tunnel && uri.scheme_str() != Some("http"))
        {
            return Err(StatusCode::BAD_REQUEST);
        }
        let port = if raw == authority.as_str() && !tunnel {
            80
        } else {
            authority
                .port_u16()
                .filter(|p| *p != 0)
                .ok_or(StatusCode::BAD_REQUEST)?
        };
        if s.kind == Kind::ProxyHttp {
            if !format!("{raw}:{port}").eq_ignore_ascii_case(&s.target) {
                return Err(StatusCode::FORBIDDEN);
            }
        } else {
            let ports = if tunnel {
                &s.connect_ports
            } else {
                &s.http_ports
            };
            if !ports.contains(&port) {
                return Err(StatusCode::FORBIDDEN);
            }
        }
        let host = normalize(raw.trim_start_matches('[').trim_end_matches(']'));
        if s.kind == Kind::ForwardProxy {
            if let Ok(ip) = host.parse::<IpAddr>() {
                if !external(ip) {
                    return Err(StatusCode::FORBIDDEN);
                }
            } else if !valid_domain(&host)
                || host.ends_with(".localhost")
                || host.ends_with(".local")
            {
                return Err(StatusCode::FORBIDDEN);
            }
            if matches_any(&host, &s.deny_domains)
                || (!s.allow_domains.is_empty() && !matches_any(&host, &s.allow_domains))
            {
                return Err(StatusCode::FORBIDDEN);
            }
        }
        Ok(Self { host, port })
    }

    async fn open(&self, public_only: bool) -> HttpResult<TcpStream> {
        // Resolve as an absolute DNS name so Windows cannot append a LAN suffix.
        let absolute;
        let host = if public_only && self.host.parse::<IpAddr>().is_err() {
            absolute = format!("{}.", self.host);
            absolute.as_str()
        } else {
            self.host.as_str()
        };
        let addresses = tokio::net::lookup_host((host, self.port))
            .await
            .map_err(|_| StatusCode::BAD_GATEWAY)?
            .filter(|addr| !public_only || external(addr.ip()))
            .collect::<Vec<_>>();
        if addresses.is_empty() {
            return Err(StatusCode::FORBIDDEN);
        }
        TcpStream::connect(addresses.as_slice())
            .await
            .map_err(|_| StatusCode::BAD_GATEWAY)
    }
}

fn strip_hop_headers(headers: &mut HeaderMap) {
    for field in ["connection", "proxy-connection"] {
        let names = headers
            .get_all(field)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .filter_map(|key| key.trim().parse::<header::HeaderName>().ok())
            .collect::<Vec<_>>();
        for name in names {
            headers.remove(name);
        }
    }
    for name in [
        "proxy-authorization",
        "proxy-authenticate",
        "connection",
        "proxy-connection",
        "keep-alive",
        "upgrade",
        "te",
        "trailer",
        "transfer-encoding",
    ] {
        headers.remove(name);
    }
}

fn empty(status: StatusCode) -> Response<Body> {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = status;
    response
}

async fn relay(
    s: &Server,
    mut request: Request<Incoming>,
    tunnels: &mpsc::Sender<Tunnel>,
) -> HttpResult<Response<Body>> {
    let uri = request.uri().clone();
    let destination = Destination::parse(s, request.method(), &uri)?;
    let upstream = timeout(
        Duration::from_secs(15),
        destination.open(s.kind == Kind::ForwardProxy),
    )
    .await
    .map_err(|_| StatusCode::GATEWAY_TIMEOUT)??;
    if request.method() == Method::CONNECT {
        tunnels
            .try_send((hyper::upgrade::on(request), upstream))
            .map_err(|_| StatusCode::BAD_GATEWAY)?;
        return Ok(empty(StatusCode::OK));
    }
    *request.uri_mut() = uri
        .path_and_query()
        .map_or("/", |p| p.as_str())
        .parse()
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    strip_hop_headers(request.headers_mut());
    let authority = uri.authority().ok_or(StatusCode::BAD_REQUEST)?;
    request.headers_mut().insert(
        header::HOST,
        authority
            .as_str()
            .parse()
            .map_err(|_| StatusCode::BAD_REQUEST)?,
    );
    *request.version_mut() = hyper::Version::HTTP_11;
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(upstream))
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    tokio::spawn(connection);
    let mut response = timeout(Duration::from_secs(90), sender.send_request(request))
        .await
        .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    if response.status() == StatusCode::SWITCHING_PROTOCOLS {
        return Err(StatusCode::BAD_GATEWAY);
    }
    strip_hop_headers(response.headers_mut());
    Ok(response.map(Body::new))
}

async fn handle(
    s: &Server,
    peer: SocketAddr,
    request: Request<Incoming>,
    tunnels: &mpsc::Sender<Tunnel>,
) -> Response<Body> {
    let method = request.method().clone();
    let authority = request.uri().authority().cloned();
    let mut response = if s.kind == Kind::ForwardProxy
        && !s.users.is_empty()
        && web::basic_user(s, request.headers(), header::PROXY_AUTHORIZATION).is_none()
    {
        let mut challenge = empty(StatusCode::PROXY_AUTHENTICATION_REQUIRED);
        challenge.headers_mut().insert(
            header::PROXY_AUTHENTICATE,
            header::HeaderValue::from_static(r#"Basic realm="BlackJumboDog""#),
        );
        challenge
    } else {
        relay(s, request, tunnels).await.unwrap_or_else(empty)
    };
    if method == Method::CONNECT && response.status() != StatusCode::OK {
        response.headers_mut().insert(
            header::CONNECTION,
            header::HeaderValue::from_static("close"),
        );
    }
    if s.access_log {
        let record = serde_json::json!({
            "time":time::OffsetDateTime::now_utc().unix_timestamp(),
            "client":peer.ip(),
            "method":method.as_str(),
            "host":authority.as_ref().map(|a|a.host()),
            "port":authority.as_ref().map(|a|a.port_u16().unwrap_or(80)),
            "status":response.status().as_u16(),
        });
        if let Err(e) = append_log(record).await {
            eprintln!("proxy access log: {e}");
        }
    }
    response
}

async fn append_log(record: serde_json::Value) -> std::io::Result<()> {
    static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = LOCK.lock().await;
    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("proxy-access.jsonl")
        .await?;
    file.write_all(format!("{record}\n").as_bytes()).await?;
    file.flush().await
}

pub async fn serve(stream: TcpStream, s: Arc<Server>) -> Result<()> {
    let peer = stream.peer_addr()?;
    // Keep the listener's concurrency permit and session deadline through the tunnel.
    let (send, mut receive) = mpsc::channel(1);
    let service = service_fn(|request| {
        let s = s.clone();
        let send = send.clone();
        async move { Ok::<_, Infallible>(handle(&s, peer, request, &send).await) }
    });
    http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(Duration::from_secs(30))
        .serve_connection(TokioIo::new(stream), service)
        .with_upgrades()
        .await?;
    if let Ok((upgrade, mut upstream)) = receive.try_recv() {
        let mut client = TokioIo::new(upgrade.await?);
        tokio::io::copy_bidirectional(&mut client, &mut upstream).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destination_policy() {
        let mut server: Server = toml::from_str(
            r#"
            kind="forward_proxy"
            listen="127.0.0.1:3128"
            allow_domains=["Example.org"]
            deny_domains=["blocked.example.org"]
            connect_ports=[443,8443]
        "#,
        )
        .unwrap();
        server.prepare().unwrap();
        let check = |method, uri: &str| {
            Destination::parse(&server, &method, &uri.parse().unwrap()).map(|d| d.port)
        };
        assert_eq!(check(Method::GET, "http://example.org/"), Ok(80));
        assert_eq!(check(Method::CONNECT, "www.example.org:8443"), Ok(8443));
        for name in [
            "notexample.org",
            "blocked.example.org",
            "a.BLOCKED.example.org.",
            "8.8.8.8",
        ] {
            assert_eq!(
                check(Method::CONNECT, &format!("{name}:443")),
                Err(StatusCode::FORBIDDEN)
            );
        }
        assert_eq!(
            check(Method::GET, "http://example.org:443/"),
            Err(StatusCode::FORBIDDEN)
        );
        assert_eq!(
            check(Method::CONNECT, "example.org:80"),
            Err(StatusCode::FORBIDDEN)
        );
        assert_eq!(
            check(Method::CONNECT, "example.org"),
            Err(StatusCode::BAD_REQUEST)
        );
        assert_eq!(
            check(Method::GET, "http://example.org:70000/"),
            Err(StatusCode::BAD_REQUEST)
        );
        assert_eq!(check(Method::GET, "/"), Err(StatusCode::BAD_REQUEST));
    }

    #[test]
    fn resolved_addresses() {
        for addr in [
            "127.0.0.1",
            "10.0.0.1",
            "100.64.1.1",
            "172.31.2.1",
            "192.168.1.2",
            "169.254.169.254",
            "::1",
            "::ffff:127.0.0.1",
            "fe80::1",
            "fc00::1",
            "ff02::1",
            "64:ff9b::a00:1",
        ] {
            assert!(!external(addr.parse().unwrap()), "{addr}");
        }
        for addr in ["1.1.1.1", "2606:4700:4700::1111"] {
            assert!(external(addr.parse().unwrap()));
        }
    }

    #[test]
    fn remove_connection_headers() {
        let mut headers = HeaderMap::new();
        headers.insert("connection", "X-Test, Keep-Alive".parse().unwrap());
        for field in [
            "x-test",
            "keep-alive",
            "proxy-authorization",
            "authorization",
        ] {
            headers.insert(field, "test".parse().unwrap());
        }
        strip_hop_headers(&mut headers);
        assert_eq!(headers.len(), 1);
        assert!(headers.contains_key("authorization"));
    }
}
