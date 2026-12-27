use super::*;
use std::{sync::Mutex, time::Instant};

#[derive(Default)]
pub struct Registrar(Mutex<HashMap<String, (String, Instant)>>);

impl Registrar {
    pub fn respond(&self, bytes: &[u8]) -> Result<Vec<u8>> {
        let text = std::str::from_utf8(bytes)?;
        let mut lines = text.split("\r\n");
        let start = lines.next().context("start line")?;
        ensure!(start.ends_with(" SIP/2.0"), "invalid SIP version");
        let mut fields = HashMap::new();
        for line in lines.take_while(|l| !l.is_empty()) {
            let (key, value) = line.split_once(':').context("header")?;
            ensure!(!value.chars().any(char::is_control), "invalid SIP header");
            fields.insert(key.to_ascii_lowercase(), value.trim());
        }
        let get = |key: &str| fields.get(key).copied().context("missing SIP field");
        let to = get("to")?;
        let via = get("via")?;
        let from = get("from")?;
        let id = get("call-id")?;
        let seq = get("cseq")?;
        let mut contact = String::new();
        let status = match start.split_whitespace().next() {
            Some("OPTIONS") => "200 OK",
            Some("REGISTER") => {
                let key = to.split(';').next().unwrap_or(to).to_owned();
                let now = Instant::now();
                let mut users = self
                    .0
                    .lock()
                    .map_err(|_| anyhow::anyhow!("registrar unavailable"))?;
                users.retain(|_, (_, until)| *until > now);
                if let Some(value) = fields.get("contact") {
                    let ttl = fields
                        .get("expires")
                        .unwrap_or(&"3600")
                        .parse::<u64>()?
                        .min(3600);
                    if ttl == 0 {
                        users.remove(&key);
                    } else {
                        ensure!(
                            users.len() < 1024 || users.contains_key(&key),
                            "registrar full"
                        );
                        users.insert(
                            key.clone(),
                            (value.to_string(), now + Duration::from_secs(ttl)),
                        );
                    }
                }
                if let Some((addr, until)) = users.get(&key) {
                    contact = format!(
                        "Contact: {addr}\r\nExpires: {}\r\n",
                        (*until - now).as_secs()
                    );
                }
                "200 OK"
            }
            _ => "501 Not Implemented",
        };
        let tag = if to.contains(";tag=") { "" } else { ";tag=bjd" };
        Ok(format!("SIP/2.0 {status}\r\nVia: {via}\r\nFrom: {from}\r\nTo: {to}{tag}\r\nCall-ID: {id}\r\nCSeq: {seq}\r\n{contact}Allow: OPTIONS, REGISTER\r\nContent-Length: 0\r\n\r\n").into_bytes())
    }
}
