//! Editable settings never contain the runtime's resolved passwords.
use super::*;
use std::{io::Write, path::Path};
use toml::{Table, Value};

pub const TYPES: &[(&str, &str, u16)] = &[
    ("web", "Web サーバー", 8080),
    ("dns", "DNS / UDP", 53),
    ("dns_tcp", "DNS / TCP", 53),
    ("ftp", "FTP サーバー", 21),
    ("tftp", "TFTP サーバー", 69),
    ("smtp", "メール / SMTP", 25),
    ("pop3", "メール / POP3", 110),
    ("web_api", "メール / Web API", 5050),
    ("remote", "リモート管理", 8443),
    ("dhcp", "DHCP / 固定割り当て", 67),
    ("sip", "SIP 登録", 5060),
    ("forward_proxy", "フォワードプロキシ", 3128),
    ("proxy_http", "HTTP プロキシ（固定）", 8081),
    ("proxy_ftp", "FTP プロキシ", 8021),
    ("proxy_smtp", "SMTP プロキシ", 8025),
    ("proxy_pop3", "POP3 プロキシ", 8110),
    ("proxy_telnet", "Telnet プロキシ", 8023),
    ("tcp_tunnel", "TCP 転送", 9000),
    ("udp_tunnel", "UDP 転送", 9000),
    ("sample", "サンプル", 9990),
];

pub type Field = (&'static str, &'static str);
#[derive(Clone, PartialEq)]
pub struct Draft {
    pub kind: &'static str,
    pub title: &'static str,
    pub enabled: bool,
    pub ip: String,
    pub port: String,
    pub allow: String,
    pub fields: Vec<(Field, String)>,
    pub entries: String,
    pub option_checked: bool,
    original: Table,
}

fn option_key(kind: &str) -> &'static str {
    if kind == "forward_proxy" {
        "access_log"
    } else {
        "writable"
    }
}

fn fields(kind: &str) -> Vec<Field> {
    let mut rows = Vec::new();
    match kind {
        "web" | "ftp" | "tftp" => rows.push(("root", "公開フォルダー")),
        "smtp" | "pop3" | "web_api" => rows.push(("root", "メールフォルダー")),
        "dns" | "dns_tcp" => rows.push(("target", "上位 DNS（任意）")),
        "forward_proxy" => rows.extend([
            ("http_ports", "HTTP ポート（, 区切り）"),
            ("connect_ports", "CONNECT ポート"),
            ("allow_domains", "許可ドメイン（任意）"),
            ("deny_domains", "拒否ドメイン（優先）"),
        ]),
        "dhcp" => rows.extend([
            ("address", "サーバー IPv4"),
            ("mask", "サブネットマスク"),
            ("router", "ゲートウェイ"),
            ("dns", "DNS サーバー"),
        ]),
        "remote" | "sip" | "sample" => (),
        _ => rows.push(("target", "転送先 host:port")),
    }
    if kind == "smtp" {
        rows.push(("domain", "メールドメイン"));
    }
    if matches!(kind, "web" | "web_api" | "remote") {
        rows.extend([
            ("certificate", "証明書 PFX（任意）"),
            ("password_env", "証明書の環境変数名"),
        ]);
    }
    rows
}

fn entry_key(kind: &str) -> Option<&'static str> {
    match kind {
        "web" | "ftp" | "smtp" | "pop3" | "web_api" | "remote" | "forward_proxy" => Some("users"),
        "dns" | "dns_tcp" => Some("records"),
        "dhcp" => Some("reservations"),
        _ => None,
    }
}

impl Draft {
    pub fn entry_label(&self) -> Option<&'static str> {
        match self.kind {
            "dns" | "dns_tcp" => Some("DNS レコード　例　bjd.test = 127.0.0.1"),
            "dhcp" => Some("固定割り当て　例　00:11:22:33:44:55 = 192.168.1.10"),
            "forward_proxy" => Some("プロキシ認証（任意）　ユーザー名 = パスワードの環境変数名"),
            "smtp" => Some("受信ユーザー　例　user1 = BJD_MAIL　（名前のみ使用）"),
            _ => entry_key(self.kind)
                .map(|_| "ユーザー名 = パスワードの環境変数名　例　user1 = BJD_PASSWORD"),
        }
    }
    pub fn write_label(&self) -> Option<&'static str> {
        match self.kind {
            "forward_proxy" => Some("アクセスログを記録"),
            "ftp" => Some("アップロードを許可"),
            "web_api" => Some("削除と SMTP 操作を許可"),
            "remote" => Some("一時停止・再開を許可"),
            _ => None,
        }
    }
    pub fn new(index: usize) -> Self {
        let (kind, title, port) = TYPES[index];
        let mut original = Table::new();
        original.insert("kind".into(), kind.into());
        let mut draft = Self::from_table(
            original,
            kind,
            title,
            SocketAddr::from(([127, 0, 0, 1], port)),
        );
        for ((key, _), value) in &mut draft.fields {
            *value = match *key {
                "root" if kind == "web" => "www",
                "mask" => "255.255.255.0",
                _ => "",
            }
            .into();
        }
        draft
    }
    fn from_table(
        original: Table,
        kind: &'static str,
        title: &'static str,
        listen: SocketAddr,
    ) -> Self {
        let source = if kind == "dhcp" {
            original.get("network").and_then(Value::as_table)
        } else {
            Some(&original)
        };
        let fields = fields(kind)
            .into_iter()
            .map(|field| {
                if kind == "forward_proxy" {
                    let values = original.get(field.0).and_then(Value::as_array);
                    let text = values
                        .into_iter()
                        .flatten()
                        .map(|v| match v {
                            Value::String(s) => s.clone(),
                            other => other.to_string(),
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    let default = match field.0 {
                        "http_ports" => "80",
                        "connect_ports" => "443",
                        _ => "",
                    };
                    return (
                        field,
                        if text.is_empty() {
                            default.to_owned()
                        } else {
                            text
                        },
                    );
                }
                let text = source
                    .and_then(|t| t.get(field.0))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                (field, text.to_owned())
            })
            .collect();
        let entries = entry_key(kind)
            .and_then(|key| source?.get(key)?.as_table())
            .into_iter()
            .flatten()
            .map(|(k, v)| format!("{} = {}", k, v.as_str().unwrap_or_default()))
            .collect::<Vec<_>>()
            .join("\n");
        let allow = original
            .get("allow")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("\n");
        Self {
            kind,
            title,
            ip: listen.ip().to_string(),
            port: listen.port().to_string(),
            fields,
            entries,
            allow,
            enabled: original
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            option_checked: original
                .get(option_key(kind))
                .and_then(Value::as_bool)
                .unwrap_or(false),
            original,
        }
    }

    fn table(&self) -> Result<Table> {
        let mut table = self.original.clone();
        let ip = self
            .ip
            .trim()
            .parse()
            .context("待受 IP アドレスを確認してください")?;
        let port = self
            .port
            .trim()
            .parse()
            .context("ポートは 1〜65535 の整数です")?;
        ensure!(port != 0, "ポートは 1〜65535 の整数です");
        table.insert(
            "listen".into(),
            SocketAddr::new(ip, port).to_string().into(),
        );
        table.insert("enabled".into(), self.enabled.into());
        let mut allow = Vec::new();
        for line in self.allow.lines().map(str::trim).filter(|s| !s.is_empty()) {
            let net = match line.parse::<IpAddr>() {
                Ok(address) => ipnet::IpNet::from(address),
                Err(_) => line
                    .parse()
                    .with_context(|| format!("ACL の IP または CIDR が不正です: {line}"))?,
            };
            allow.push(Value::from(net.to_string()));
        }
        table.insert("allow".into(), Value::Array(allow));
        if self.write_label().is_some() {
            table.insert(option_key(self.kind).into(), self.option_checked.into());
        }
        let target = if self.kind == "dhcp" {
            table
                .entry("network")
                .or_insert_with(|| Value::Table(Table::new()))
                .as_table_mut()
                .context("DHCP 設定が不正です")?
        } else {
            &mut table
        };
        for ((key, label), value) in &self.fields {
            let value = value.trim();
            if self.kind == "forward_proxy" {
                let mut values = Vec::new();
                if !value.is_empty() {
                    for item in value.split(',').map(str::trim) {
                        ensure!(!item.is_empty(), "{label}に空の項目があります");
                        values.push(if key.ends_with("_ports") {
                            Value::from(item.parse::<u16>().map(i64::from).with_context(|| {
                                format!("{label}はカンマ区切りのポート番号です")
                            })?)
                        } else {
                            Value::from(item)
                        });
                    }
                }
                target.insert((*key).into(), Value::Array(values));
                continue;
            }
            if self.kind == "dhcp" && !value.is_empty() {
                value
                    .parse::<std::net::Ipv4Addr>()
                    .with_context(|| format!("{label}に IPv4 を入力してください"))?;
            }
            if value.is_empty() {
                ensure!(
                    !matches!(*key, "address" | "mask"),
                    "{label}を入力してください"
                );
                target.remove(*key);
            } else {
                target.insert((*key).into(), value.into());
            }
        }
        if let Some(key) = entry_key(self.kind) {
            let mut pairs = Table::new();
            for (i, line) in self.entries.lines().enumerate() {
                if line.trim().is_empty() {
                    continue;
                }
                let (name, value) = line.split_once('=').with_context(|| {
                    format!("{} 行目は「名前 = 値」の形式で入力してください", i + 1)
                })?;
                let (name, value) = (name.trim(), value.trim());
                ensure!(
                    !name.is_empty() && (!value.is_empty() || self.kind == "smtp"),
                    "{} 行目の名前または値が空です",
                    i + 1
                );
                match key {
                    "records" => {
                        value.parse::<IpAddr>().with_context(|| {
                            format!("DNS レコード {} 行目の IP が不正です", i + 1)
                        })?;
                    }
                    "reservations" => {
                        value.parse::<std::net::Ipv4Addr>().with_context(|| {
                            format!("固定割り当て {} 行目の IPv4 が不正です", i + 1)
                        })?;
                    }
                    _ => {}
                }
                ensure!(
                    pairs.insert(name.into(), value.into()).is_none(),
                    "{} 行目の名前が重複しています",
                    i + 1
                );
            }
            target.insert(key.into(), Value::Table(pairs));
        }
        Ok(table)
    }
}

pub fn read(source: &str) -> Result<Vec<Draft>> {
    let source = source.trim_start_matches('\u{feff}');
    let parsed: Config = toml::from_str(source)?;
    let tables: Table = toml::from_str(source)?;
    let servers = tables["server"]
        .as_array()
        .context("server 配列が必要です")?;
    servers
        .iter()
        .zip(parsed.server)
        .map(|(value, server)| {
            let table = value.as_table().context("サーバー設定が不正です")?;
            let &(kind, title, _) = TYPES
                .iter()
                .find(|t| Some(t.0) == table["kind"].as_str())
                .context("未対応のサーバーです")?;
            Ok(Draft::from_table(table.clone(), kind, title, server.listen))
        })
        .collect()
}

pub fn encode(drafts: &[Draft]) -> Result<String> {
    let mut tables = Vec::new();
    for (i, draft) in drafts.iter().enumerate() {
        let table = draft
            .table()
            .with_context(|| format!("{}. {}", i + 1, draft.title))?;
        tables.push(Value::Table(table));
    }
    let mut config = Table::new();
    config.insert("server".into(), Value::Array(tables));
    Ok(toml::to_string_pretty(&config)?)
}

pub type Running = (Runtime, String);

pub fn apply(
    path: &Path,
    previous: &str,
    source: &str,
    running: &mut Option<Running>,
) -> Result<()> {
    let config = prepared(source)?;
    let directory = path.parent().context("設定フォルダー")?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(source.as_bytes())?;
    file.as_file().sync_all()?;
    let existing = path.try_exists()?;
    if existing {
        ensure!(
            fs::read_to_string(path)? == previous,
            "設定ファイルが外部で変更されました。再読込してください。"
        );
        let mut backup = tempfile::NamedTempFile::new_in(directory)?;
        backup.write_all(previous.as_bytes())?;
        backup.as_file().sync_all()?;
        backup
            .persist(path.with_extension("toml.bak"))
            .context("バックアップを保存できません")?;
    } else {
        ensure!(
            previous.is_empty(),
            "設定ファイルが削除されました。再読込してください。"
        );
    }
    let restart = running.is_some();
    let rollback = if restart {
        Some(prepared(previous)?)
    } else {
        None
    };
    running.take();
    let result = (|| -> Result<()> {
        if restart {
            *running = Some(launch(config)?);
        }
        if existing {
            file.persist(path).context("設定ファイルを保存できません")?;
        } else {
            file.persist_noclobber(path)
                .context("設定ファイルを作成できません")?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        running.take();
        if let Some(old) = rollback {
            *running = Some(
                launch(old)
                    .with_context(|| format!("{error:#}。以前の設定の再起動にも失敗しました"))?,
            );
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};

    #[test]
    fn round_trip_unresolved_settings_for_all_server_kinds() -> Result<()> {
        let mut drafts = Vec::new();
        for index in 0..TYPES.len() {
            let mut draft = Draft::new(index);
            draft.enabled = false;
            draft.allow = "127.0.0.1\n::1".into();
            for ((key, _), value) in &mut draft.fields {
                *value = match *key {
                    "address" => "192.168.1.1",
                    "mask" => "255.255.255.0",
                    "router" | "dns" => "192.168.1.2",
                    "http_ports" => "80, 8080",
                    "connect_ports" => "443",
                    "allow_domains" => "example.org",
                    "deny_domains" => "blocked.example.org",
                    "target" => "localhost:9999",
                    "domain" => "example.test",
                    "root" => "公開フォルダー",
                    "certificate" => "local.pfx",
                    "password_env" => "BJD_CERT",
                    _ => unreachable!(),
                }
                .into();
            }
            draft.entries = match entry_key(draft.kind) {
                Some("records") => "host.test = ::1",
                Some("reservations") => "00:11:22:33:44:55 = 192.168.1.10",
                Some("users") => "user1 = BJD_USER",
                _ => "",
            }
            .into();
            drafts.push(draft);
        }
        let source = encode(&drafts)?;
        assert!(prepared(&source)?.server.is_empty());
        assert_eq!(encode(&read(&source)?)?, source);
        assert!(source.contains("BJD_USER"));
        assert!(source.contains("127.0.0.1/32"));
        Ok(())
    }

    #[test]
    fn reject_invalid_or_duplicate_settings() -> Result<()> {
        let mut drafts = read(include_str!("../bjd.toml"))?;
        drafts[1].entries = "a = bad-ip".into();
        assert!(encode(&drafts).is_err());
        drafts[1].entries = "a = ::1\na = ::1".into();
        assert!(encode(&drafts).is_err());
        drafts[1].entries.clear();
        drafts[0].port = "65536".into();
        assert!(encode(&drafts).is_err());
        drafts[0].port = "9090".into();
        drafts[0].allow = "192.0.2.1/44".into();
        assert!(encode(&drafts).is_err());
        Ok(())
    }

    #[test]
    fn save_restart_and_recover_after_port_conflict() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("bjd.toml");
        let occupied = TcpListener::bind("127.0.0.1:0")?;
        let free = TcpListener::bind("127.0.0.1:0")?.local_addr()?;
        let sample = |addr: SocketAddr| {
            format!(
                r#"[[server]]
kind="sample"
listen="{addr}"
"#
            )
        };
        let source = sample(free);
        let mut running = None;
        apply(&path, "", &source, &mut running)?;
        running = Some(launch(prepared(&source)?)?);
        assert!(
            apply(
                &path,
                &source,
                &sample(occupied.local_addr()?),
                &mut running
            )
            .is_err()
        );
        assert_eq!(fs::read_to_string(&path)?, source);
        TcpStream::connect(free)?;
        let next = format!("{source}enabled=false\n");
        apply(&path, &source, &next, &mut running)?;
        assert_eq!(fs::read_to_string(path.with_extension("toml.bak"))?, source);
        assert_eq!(fs::read_to_string(&path)?, next);
        assert!(running.unwrap().1.is_empty());
        assert!(apply(&path, &source, &source, &mut None).is_err());
        Ok(())
    }
}
