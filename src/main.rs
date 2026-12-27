mod datagram;
mod desktop;
mod dhcp;
mod files;
mod mail;
mod proxy;
mod service;
mod settings;
mod sip;
mod web;

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::{
    collections::HashMap,
    env, fs,
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream, UdpSocket},
    runtime::Runtime,
    sync::Semaphore,
    time::timeout,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    server: Vec<Server>,
}

#[derive(Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Web,
    WebApi,
    Remote,
    DnsTcp,
    Sample,
    TcpTunnel,
    UdpTunnel,
    Dns,
    Dhcp,
    Sip,
    Tftp,
    Ftp,
    Smtp,
    Pop3,
    ProxyHttp,
    ForwardProxy,
    ProxySmtp,
    ProxyPop3,
    ProxyTelnet,
    ProxyFtp,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Server {
    #[serde(default = "default_enabled")]
    enabled: bool,
    kind: Kind,
    listen: SocketAddr,
    #[serde(default)]
    allow: Vec<ipnet::IpNet>,
    #[serde(default)]
    root: PathBuf,
    #[serde(default)]
    target: String,
    #[serde(default)]
    records: HashMap<String, IpAddr>,
    #[serde(default)]
    users: HashMap<String, String>,
    #[serde(default)]
    domain: String,
    #[serde(default)]
    writable: bool,
    network: Option<dhcp::Network>,
    #[serde(default)]
    http_ports: Vec<u16>,
    #[serde(default)]
    connect_ports: Vec<u16>,
    #[serde(default)]
    allow_domains: Vec<String>,
    #[serde(default)]
    deny_domains: Vec<String>,
    #[serde(default)]
    access_log: bool,
    #[serde(skip)]
    registrar: sip::Registrar,
    certificate: Option<PathBuf>,
    password_env: Option<String>,
    #[serde(skip)]
    tls: Option<tokio_native_tls::TlsAcceptor>,
    #[serde(skip)]
    control: Arc<Control>,
    #[serde(skip)]
    services: Arc<Vec<Arc<Control>>>,
}

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

#[derive(Default)]
struct Control {
    name: String,
    paused: AtomicBool,
    accepted: AtomicU64,
}

fn default_enabled() -> bool {
    true
}

impl Server {
    fn udp(&self) -> bool {
        matches!(
            self.kind,
            Kind::Dhcp | Kind::Sip | Kind::Tftp | Kind::UdpTunnel | Kind::Dns
        )
    }

    fn allowed(&self, ip: IpAddr) -> bool {
        let ip = ip.to_canonical();
        if self.allow.is_empty() {
            ip.is_loopback()
        } else {
            self.allow.iter().any(|net| net.contains(&ip))
        }
    }
    fn prepare(&mut self) -> Result<()> {
        use Kind::*;
        if self.kind == ForwardProxy {
            proxy::prepare(self)?;
        } else {
            ensure!(
                self.http_ports.is_empty()
                    && self.connect_ports.is_empty()
                    && self.allow_domains.is_empty()
                    && self.deny_domains.is_empty()
                    && !self.access_log,
                "転送ポリシーはフォワードプロキシ専用です"
            );
        }
        if self.kind == Dhcp {
            ensure!(
                self.listen.is_ipv4(),
                "DHCP の待受 IP は IPv4 を指定してください"
            );
            self.network
                .as_ref()
                .context("DHCP のネットワークを設定してください")?
                .validate()?;
        }
        if let Some(path) = &self.certificate {
            use tokio_native_tls::native_tls::{Identity, TlsAcceptor};
            ensure!(
                matches!(self.kind, Web | WebApi | Remote),
                "certificate only supported for Web and Web API"
            );
            let password = env::var(
                self.password_env
                    .as_ref()
                    .context("証明書のパスワードを格納した環境変数名を指定してください")?,
            )
            .context("証明書のパスワード環境変数が見つかりません")?;
            let identity =
                Identity::from_pkcs12(&fs::read(path).context("証明書を開けません")?, &password)
                    .context("PFX とパスワードを確認してください")?;
            self.tls = Some(TlsAcceptor::new(identity)?.into());
        }
        ensure!(self.listen.port() != 0, "port must be nonzero");
        if matches!(self.kind, Web | Tftp | Ftp | Smtp | Pop3 | WebApi) {
            ensure!(
                !self.root.as_os_str().is_empty(),
                "フォルダーを指定してください"
            );
            self.root = fs::canonicalize(&self.root).context("指定したフォルダーを開けません")?;
            ensure!(self.root.is_dir(), "フォルダーを選択してください");
        }
        if matches!(
            self.kind,
            TcpTunnel | UdpTunnel | ProxySmtp | ProxyPop3 | ProxyTelnet | ProxyFtp | ProxyHttp
        ) {
            ensure!(!self.target.is_empty(), "転送先を指定してください");
        }
        if !self.target.is_empty() {
            let (host, port) = self
                .target
                .rsplit_once(':')
                .context("転送先は ホスト名:ポート の形式で入力してください")?;
            ensure!(
                !host.is_empty() && port.parse::<u16>().is_ok_and(|p| p != 0),
                "転送先のホスト名とポートを確認してください"
            );
        }
        if matches!(self.kind, Dns | DnsTcp) {
            let mut names = HashMap::new();
            for (name, addr) in self.records.drain() {
                let name = name.trim_end_matches('.').to_ascii_lowercase();
                ensure!(
                    names.insert(name, addr).is_none(),
                    "DNS のホスト名が重複しています"
                );
            }
            self.records = names;
        }
        if matches!(self.kind, Ftp | Pop3 | Smtp | WebApi | Remote)
            || (matches!(self.kind, Web | ForwardProxy) && !self.users.is_empty())
        {
            ensure!(!self.users.is_empty(), "ユーザーを追加してください");
            for (user, var) in &mut self.users {
                ensure!(
                    files::component(user) && user.is_ascii() && user == &user.to_ascii_lowercase(),
                    "ユーザー名には小文字の半角英数字などを使用してください"
                );
                if self.kind != Smtp {
                    *var = env::var(&*var).with_context(|| {
                        format!("ユーザー {user} のパスワード環境変数が見つかりません")
                    })?;
                    ensure!(!var.is_empty(), "ユーザー {user} のパスワードが空です");
                }
            }
        }
        if self.kind == Remote && !self.listen.ip().is_loopback() {
            ensure!(
                self.tls.is_some(),
                "リモート管理の外部待受には HTTPS 証明書が必要です"
            );
        }
        if self.kind == Smtp {
            ensure!(!self.domain.is_empty(), "メールドメインを指定してください");
        }
        Ok(())
    }
}

type Client = BufReader<TcpStream>;
const LINE_LIMIT: u64 = 8193;
async fn line(reader: &mut Client, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    timeout(
        Duration::from_secs(60),
        reader.take(limit).read_until(b'\n', &mut bytes),
    )
    .await??;
    ensure!(bytes.pop() == Some(b'\n'), "incomplete or oversized line");
    if bytes.last() == Some(&b'\r') {
        bytes.pop();
    }
    Ok(bytes)
}
async fn command(reader: &mut Client, limit: u64) -> Result<(String, String)> {
    let text = String::from_utf8(line(reader, limit).await?)?;
    let (verb, arg) = text.split_once(' ').unwrap_or((&text, ""));
    Ok((verb.to_ascii_uppercase(), arg.to_owned()))
}
async fn reply(client: &mut Client, text: &str) -> Result<()> {
    client.write_all(format!("{text}\r\n").as_bytes()).await?;
    Ok(())
}

async fn session(mut stream: TcpStream, s: Arc<Server>) -> Result<()> {
    use Kind::*;
    match s.kind {
        DnsTcp => loop {
            let len = stream.read_u16().await?;
            let mut packet = vec![0; usize::from(len)];
            stream.read_exact(&mut packet).await?;
            let answer = datagram::dns(&packet, &s).await?;
            stream.write_u16(answer.len().try_into()?).await?;
            stream.write_all(&answer).await?;
        },
        Web | WebApi | Remote => web::serve(stream, s).await?,
        ProxyHttp | ForwardProxy => proxy::serve(stream, s).await?,
        Ftp => files::ftp(BufReader::new(stream), &s).await?,
        Smtp => mail::smtp(BufReader::new(stream), &s).await?,
        Pop3 => mail::pop(BufReader::new(stream), &s).await?,
        Sample => {
            let mut client = BufReader::new(stream);
            let bytes = line(&mut client, LINE_LIMIT).await?;
            client.write_all(&bytes).await?;
            client.write_all(b"\r\n").await?;
        }
        TcpTunnel | ProxySmtp | ProxyPop3 | ProxyTelnet | ProxyFtp => {
            let mut remote = TcpStream::connect(&s.target).await?;
            tokio::io::copy_bidirectional(&mut stream, &mut remote).await?;
        }
        _ => unreachable!(),
    }
    Ok(())
}

enum Socket {
    Tcp(TcpListener),
    Udp(Arc<UdpSocket>),
}
async fn listen(socket: Socket, server: Arc<Server>) {
    let slots = Arc::new(Semaphore::new(128));
    let mut buf = [0; 65535];
    loop {
        let permit = slots.clone().acquire_owned().await.unwrap();
        let s = server.clone();
        match &socket {
            Socket::Tcp(tcp) => match tcp.accept().await {
                Ok((stream, addr)) => {
                    if !s.allowed(addr.ip()) || s.control.paused.load(Ordering::Relaxed) {
                        continue;
                    }
                    s.control.accepted.fetch_add(1, Ordering::Relaxed);
                    tokio::spawn(async move {
                        let _permit = permit;
                        if let Ok(Err(e)) =
                            timeout(Duration::from_secs(1800), session(stream, s)).await
                        {
                            eprintln!("{addr} {e}")
                        }
                    });
                    continue;
                }
                Err(e) => eprintln!("accept: {e}"),
            },
            Socket::Udp(udp) => match udp.recv_from(&mut buf).await {
                Ok((n, addr)) => {
                    if !s.allowed(addr.ip()) || s.control.paused.load(Ordering::Relaxed) {
                        continue;
                    }
                    let udp = udp.clone();
                    let packet = buf[..n].to_owned();
                    s.control.accepted.fetch_add(1, Ordering::Relaxed);
                    tokio::spawn(async move {
                        let _permit = permit;
                        if let Ok(Err(e)) = timeout(
                            Duration::from_secs(300),
                            datagram::handle(&udp, addr, packet, &s),
                        )
                        .await
                        {
                            eprintln!("{addr} {e}")
                        }
                    });
                    continue;
                }
                Err(e) => eprintln!("recv: {e}"),
            },
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

fn config() -> Result<Config> {
    prepared(&fs::read_to_string("bjd.toml")?)
}

fn prepared(source: &str) -> Result<Config> {
    let mut cfg: Config = toml::from_str(source.trim_start_matches('\u{feff}'))?;
    ensure!(!cfg.server.is_empty(), "サーバーを追加してください");
    cfg.server.retain(|server| server.enabled);
    let mut addresses = std::collections::HashSet::new();
    let mut services = vec![];
    for s in &mut cfg.server {
        ensure!(
            addresses.insert((s.udp(), s.listen)),
            "待受先が重複しています: {}",
            s.listen
        );
        s.prepare()
            .with_context(|| format!("{:?} {}", s.kind, s.listen))?;
        if s.kind != Kind::Remote {
            s.control = Arc::new(Control {
                name: format!("{:?} {}", s.kind, s.listen),
                ..Control::default()
            });
            services.push(s.control.clone());
        }
    }
    let services = Arc::new(services);
    for s in &mut cfg.server {
        s.services = services.clone();
    }
    Ok(cfg)
}

fn start() -> Result<(Runtime, String)> {
    launch(config()?)
}

fn launch(cfg: Config) -> Result<(Runtime, String)> {
    let runtime = Runtime::new()?;
    let mut listeners = Vec::new();
    let mut status = String::new();
    for s in cfg.server {
        let socket = if s.udp() {
            runtime
                .block_on(UdpSocket::bind(s.listen))
                .map(|socket| Socket::Udp(Arc::new(socket)))
        } else {
            runtime
                .block_on(TcpListener::bind(s.listen))
                .map(Socket::Tcp)
        }
        .with_context(|| format!("{:?} {} で待受を開始できません", s.kind, s.listen))?;
        status.push_str(&format!("{:?}   {}\r\n", s.kind, s.listen));
        listeners.push((socket, Arc::new(s)));
    }
    for (socket, server) in listeners {
        runtime.spawn(listen(socket, server));
    }
    Ok((runtime, status))
}

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let mode = args.next().unwrap_or_default();
    let dir = match args.next() {
        Some(p) => PathBuf::from(p),
        None => env::current_exe()?.parent().unwrap().to_owned(),
    };
    env::set_current_dir(dir)?;
    match mode.to_str() {
        Some("--service") => service::dispatch(),
        Some("--check") => {
            config()?;
            println!("OK");
            Ok(())
        }
        Some("--console") => {
            let (runtime, status) = start()?;
            println!("{status}");
            runtime.block_on(tokio::signal::ctrl_c())?;
            Ok(())
        }
        Some("") | Some("--gui") => desktop::run(),
        _ => bail!("bjd [--gui|--console|--check|--service] [config directory]"),
    }
}
