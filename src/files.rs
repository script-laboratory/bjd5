use super::*;
use std::path::Path;
use tokio::fs::{self, File};

pub fn component(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !name.is_empty()
        && !name.ends_with([' ', '.'])
        && !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        && !name.chars().any(char::is_control)
        && !matches!(
            stem.as_str(),
            "AUX" | "CON" | "NUL" | "PRN" | "CONIN$" | "CONOUT$"
        )
        && !((stem.starts_with("LPT") || stem.starts_with("COM"))
            && stem.chars().count() == 4
            && stem.ends_with(|c: char| c.is_ascii_digit() || "¹²³".contains(c)))
}

pub async fn resolve(root: &Path, name: &str) -> Result<PathBuf> {
    let mut path = root.to_owned();
    for part in name.split('/').filter(|p| !p.is_empty()) {
        ensure!(component(part), "invalid path");
        path.push(part);
        ensure!(
            !fs::symlink_metadata(&path).await?.file_type().is_symlink(),
            "symlink"
        );
    }
    let path = fs::canonicalize(path).await?;
    ensure!(path.starts_with(root), "outside root");
    Ok(path)
}

async fn data(listener: &mut Option<TcpListener>, peer: IpAddr) -> Result<TcpStream> {
    let (stream, addr) = timeout(
        Duration::from_secs(20),
        listener.take().context("PASV required")?.accept(),
    )
    .await??;
    ensure!(addr.ip() == peer, "unexpected peer");
    Ok(stream)
}

async fn transfer(
    client: &mut Client,
    passive: &mut Option<TcpListener>,
    s: &Server,
    verb: &str,
    name: &str,
) -> Result<()> {
    let ip = client.get_ref().peer_addr()?.ip();
    reply(client, "150 Opening data connection").await?;
    let mut socket = data(passive, ip).await?;
    if verb == "STOR" {
        ensure!(s.writable, "read only");
        let (dir, file) = name.rsplit_once('/').unwrap_or(("", name));
        ensure!(component(file), "invalid name");
        let path = resolve(&s.root, dir).await?.join(file);
        let pending = tempfile::NamedTempFile::new_in(path.parent().context("upload directory")?)?;
        let (file, temp_path) = pending.into_parts();
        let mut out = File::from_std(file);
        tokio::io::copy(&mut socket, &mut out).await?;
        out.sync_all().await?;
        drop(out);
        temp_path.persist_noclobber(path)?;
    } else {
        let path = resolve(&s.root, name).await?;
        if verb == "RETR" {
            ensure!(path.is_file(), "file required");
            tokio::io::copy(&mut File::open(path).await?, &mut socket).await?;
        } else {
            let mut entries = fs::read_dir(path).await?;
            while let Some(entry) = entries.next_entry().await? {
                let name = entry.file_name().to_string_lossy().into_owned();
                if !component(&name) {
                    continue;
                }
                let prefix = if verb == "LIST" {
                    let meta = entry.metadata().await?;
                    let kind = if meta.is_dir() { "d" } else { "-" };
                    let modified = time::OffsetDateTime::from(meta.modified()?);
                    let date = modified.format(time::macros::format_description!(
                        "[month repr:short] [day]  [year]"
                    ))?;
                    format!("{kind}r--r--r-- 1 bjd bjd {} {date} ", meta.len())
                } else {
                    String::new()
                };
                socket
                    .write_all(format!("{prefix}{name}\r\n").as_bytes())
                    .await?;
            }
        }
    }
    socket.shutdown().await?;
    Ok(())
}

pub async fn ftp(mut c: Client, s: &Server) -> Result<()> {
    let mut user = String::new();
    let mut auth = false;
    let mut passive = None;
    let mut cwd = String::new();
    reply(&mut c, "220 BlackJumboDog FTP").await?;
    loop {
        let (verb, arg) = command(&mut c, 512).await?;
        let name = if arg.starts_with('/') {
            arg.clone()
        } else {
            format!("{cwd}/{arg}")
        };
        let response = match verb.as_str() {
            "QUIT" => return reply(&mut c, "221 Bye").await,
            "USER" => {
                user = arg;
                auth = false;
                passive = None;
                "331 Password required"
            }
            "PASS" => {
                auth = s.users.get(&user) == Some(&arg);
                if auth {
                    "230 Logged in"
                } else {
                    "530 Login failed"
                }
            }
            "FEAT" => "211-Features\r\n UTF8\r\n EPSV\r\n211 End",
            "OPTS" | "NOOP" => "200 OK",
            _ if !auth => "530 Login required",
            "TYPE" => "200 OK",
            "SYST" => "215 UNIX Type: L8",
            "PWD" => {
                reply(&mut c, &format!("257 \"/{cwd}\"")).await?;
                continue;
            }
            "CDUP" => {
                cwd = cwd.rsplit_once('/').map_or("", |p| p.0).to_owned();
                "250 OK"
            }
            "CWD" => {
                if resolve(&s.root, &name).await.is_ok_and(|p| p.is_dir()) {
                    cwd = name.trim_matches('/').to_owned();
                    "250 OK"
                } else {
                    "550 Directory unavailable"
                }
            }
            "SIZE" => {
                if let Ok(path) = resolve(&s.root, &name).await {
                    let size = fs::metadata(path).await?.len();
                    reply(&mut c, &format!("213 {size}")).await?;
                    continue;
                }
                "550 File unavailable"
            }
            "EPSV" | "PASV" => {
                let ip = c.get_ref().local_addr()?.ip();
                let listener = TcpListener::bind((ip, 0)).await?;
                let port = listener.local_addr()?.port();
                passive = Some(listener);
                let msg = if verb == "EPSV" {
                    format!("229 Entering Extended Passive Mode (|||{port}|)")
                } else if ip.is_ipv4() {
                    format!(
                        "227 Entering Passive Mode ({},{},{})",
                        ip.to_string().replace('.', ","),
                        port / 256,
                        port % 256
                    )
                } else {
                    "522 Use EPSV".to_owned()
                };
                reply(&mut c, &msg).await?;
                continue;
            }
            "RETR" | "LIST" | "NLST" | "STOR" => {
                if passive.is_none() {
                    "425 Use PASV or EPSV"
                } else if transfer(&mut c, &mut passive, s, &verb, &name)
                    .await
                    .is_ok()
                {
                    "226 Transfer complete"
                } else {
                    "550 Transfer failed"
                }
            }
            _ => "502 Command not implemented",
        };
        reply(&mut c, response).await?;
    }
}
