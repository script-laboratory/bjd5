use super::*;
use tokio::fs;
use uuid::Uuid;

async fn deliver(s: &Server, to: &str, body: &[u8]) -> Result<()> {
    let directory = s.root.join(to);
    fs::create_dir_all(&directory).await?;
    let directory = files::resolve(&s.root, to).await?;
    let file = directory.join(Uuid::new_v4().to_string());
    fs::write(&file, body).await?;
    fs::rename(&file, file.with_extension("eml")).await?;
    Ok(())
}

pub async fn smtp(mut c: Client, s: &Server) -> Result<()> {
    reply(&mut c, "220 BlackJumboDog ESMTP").await?;
    let mut hello = false;
    let mut sender = false;
    let mut recipients = Vec::new();
    loop {
        let (verb, arg) = command(&mut c, LINE_LIMIT).await?;
        let response = match verb.as_str() {
            "QUIT" => return reply(&mut c, "221 Bye").await,
            "HELO" | "EHLO" | "RSET" => {
                sender = false;
                recipients.clear();
                if verb != "RSET" {
                    hello = true;
                }
                if verb == "EHLO" {
                    "250-BlackJumboDog\r\n250 SIZE 10485760"
                } else {
                    "250 OK"
                }
            }
            "NOOP" => "250 OK",
            "MAIL" if hello && arg.to_ascii_lowercase().starts_with("from:") => {
                sender = true;
                recipients.clear();
                "250 OK"
            }
            "RCPT" if sender && arg.to_ascii_lowercase().starts_with("to:") => {
                let addr = arg[3..]
                    .trim()
                    .trim_matches(['<', '>'])
                    .to_ascii_lowercase();
                if let Some((user, domain)) = addr.split_once('@')
                    && domain.eq_ignore_ascii_case(&s.domain)
                    && s.users.contains_key(user)
                {
                    if !recipients.contains(&user.to_owned()) {
                        recipients.push(user.to_owned());
                    }
                    "250 OK"
                } else {
                    "550 Unknown recipient or relay denied"
                }
            }
            "DATA" if !recipients.is_empty() => {
                reply(&mut c, "354 End with .").await?;
                let mut body = Vec::new();
                loop {
                    let bytes = line(&mut c, LINE_LIMIT).await?;
                    if bytes == b"." {
                        break;
                    }
                    body.extend_from_slice(bytes.strip_prefix(b".").unwrap_or(&bytes));
                    body.extend_from_slice(b"\r\n");
                    if body.len() > 10485760 {
                        return reply(&mut c, "552 Message too large").await;
                    }
                }
                sender = false;
                for user in recipients.drain(..) {
                    if deliver(s, &user, &body).await.is_err() {
                        return reply(&mut c, "451 Storage failure").await;
                    }
                }
                "250 Delivered"
            }
            _ => "503 Bad command sequence",
        };
        reply(&mut c, response).await?;
    }
}

pub async fn messages(s: &Server, user: &str) -> Result<Vec<PathBuf>> {
    let mut paths = vec![];
    if !s.root.join(user).exists() {
        return Ok(paths);
    }
    let mut dir = fs::read_dir(files::resolve(&s.root, user).await?).await?;
    while let Some(entry) = dir.next_entry().await? {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "eml") && entry.file_type().await?.is_file() {
            paths.push(path);
        }
    }
    paths.sort();
    Ok(paths)
}

pub async fn pop(mut c: Client, s: &Server) -> Result<()> {
    let mut user = String::new();
    reply(&mut c, "+OK BlackJumboDog POP3").await?;
    loop {
        let (verb, arg) = command(&mut c, LINE_LIMIT).await?;
        match verb.as_str() {
            "QUIT" => return reply(&mut c, "+OK Bye").await,
            "USER" => {
                user = arg;
                reply(&mut c, "+OK").await?;
            }
            "PASS" if s.users.get(&user) == Some(&arg) => break,
            _ => reply(&mut c, "-ERR Login required").await?,
        }
    }
    let paths = messages(s, &user).await?;
    let mut sizes = vec![];
    for path in &paths {
        sizes.push(fs::metadata(path).await?.len());
    }
    let mut deleted = vec![false; paths.len()];
    reply(&mut c, "+OK Logged in").await?;
    loop {
        let (verb, arg) = command(&mut c, LINE_LIMIT).await?;
        let index = arg
            .parse::<usize>()
            .ok()
            .and_then(|n| n.checked_sub(1))
            .filter(|&n| deleted.get(n) == Some(&false));
        let listing = |i: usize| {
            let value = if verb == "UIDL" {
                paths[i].file_stem().unwrap().to_string_lossy().into_owned()
            } else {
                sizes[i].to_string()
            };
            format!("{} {}", i + 1, value)
        };
        match verb.as_str() {
            "QUIT" => {
                for (path, remove) in paths.iter().zip(deleted) {
                    if remove {
                        fs::remove_file(path).await?;
                    }
                }
                return reply(&mut c, "+OK Bye").await;
            }
            "NOOP" => reply(&mut c, "+OK").await?,
            "RSET" => {
                deleted.fill(false);
                reply(&mut c, "+OK").await?;
            }
            "STAT" => {
                let count = deleted.iter().filter(|&&d| !d).count();
                let size: u64 = sizes
                    .iter()
                    .zip(&deleted)
                    .filter(|(_, d)| !**d)
                    .map(|(n, _)| n)
                    .sum();
                reply(&mut c, &format!("+OK {count} {size}")).await?;
            }
            "LIST" | "UIDL" if arg.is_empty() => {
                reply(&mut c, "+OK").await?;
                for (i, removed) in deleted.iter().enumerate() {
                    if !removed {
                        reply(&mut c, &listing(i)).await?;
                    }
                }
                reply(&mut c, ".").await?;
            }
            _ if index.is_none() => reply(&mut c, "-ERR Invalid request").await?,
            "LIST" | "UIDL" => reply(&mut c, &format!("+OK {}", listing(index.unwrap()))).await?,
            "DELE" => {
                deleted[index.unwrap()] = true;
                reply(&mut c, "+OK").await?;
            }
            "RETR" => {
                let bytes = fs::read(&paths[index.unwrap()]).await?;
                reply(&mut c, "+OK").await?;
                for line in bytes.split_inclusive(|&b| b == b'\n') {
                    if line.starts_with(b".") {
                        c.write_all(b".").await?;
                    }
                    c.write_all(line).await?;
                }
                reply(&mut c, ".").await?;
            }
            _ => reply(&mut c, "-ERR Unknown command").await?,
        }
    }
}
