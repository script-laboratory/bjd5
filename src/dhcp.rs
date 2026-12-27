use super::*;
use std::net::Ipv4Addr;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Network {
    address: Ipv4Addr,
    mask: Ipv4Addr,
    router: Option<Ipv4Addr>,
    dns: Option<Ipv4Addr>,
    reservations: HashMap<String, Ipv4Addr>,
}

impl Network {
    pub fn validate(&self) -> Result<()> {
        let subnet = ipnet::Ipv4Net::with_netmask(self.address, self.mask)?;
        let mut used = std::collections::HashSet::new();
        for (mac, ip) in &self.reservations {
            ensure!(
                mac.split(':').count() == 6
                    && mac
                        .split(':')
                        .all(|b| b.len() == 2 && b.bytes().all(|c| c.is_ascii_hexdigit()))
                    && mac == &mac.to_lowercase(),
                "invalid MAC"
            );
            ensure!(
                subnet.contains(ip)
                    && *ip != subnet.network()
                    && *ip != subnet.broadcast()
                    && *ip != self.address
                    && used.insert(ip),
                "invalid reservation"
            );
        }
        Ok(())
    }

    pub async fn respond(&self, socket: &UdpSocket, peer: SocketAddr, bytes: &[u8]) -> Result<()> {
        if bytes.len() < 240
            || bytes[..3] != [1, 1, 6]
            || bytes[236..240] != [99, 130, 83, 99]
            || bytes[24..28] != [0; 4]
        {
            return Ok(());
        }
        let mac = bytes[28..34]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join(":");
        let Some(ip) = self.reservations.get(&mac) else {
            return Ok(());
        };
        let mut options = &bytes[240..];
        let mut kind = 0;
        let mut requested = None;
        while let Some((&tag, rest)) = options.split_first() {
            options = rest;
            match tag {
                0 => continue,
                255 => break,
                _ => (),
            }
            let (&len, rest) = options.split_first().context("option length")?;
            let (value, rest) = rest
                .split_at_checked(len as usize)
                .context("truncated option")?;
            options = rest;
            match tag {
                53 if len == 1 => kind = value[0],
                54 if value != self.address.octets() => return Ok(()),
                50 => requested = Some(value),
                _ => (),
            }
        }
        let reply = match kind {
            1 => 2,
            3 if requested.unwrap_or(&bytes[12..16]) == ip.octets() => 5,
            _ => return Ok(()),
        };
        let mut out = vec![0; 240];
        out[..3].copy_from_slice(&[2, 1, 6]);
        out[4..12].copy_from_slice(&bytes[4..12]);
        out[16..20].copy_from_slice(&ip.octets());
        out[28..34].copy_from_slice(&bytes[28..34]);
        out[236..].copy_from_slice(&bytes[236..240]);
        out.extend([53, 1, reply]);
        let mut option = |tag, addr: Ipv4Addr| {
            out.extend([tag, 4]);
            out.extend(addr.octets());
        };
        option(54, self.address);
        option(1, self.mask);
        if let Some(router) = self.router {
            option(3, router);
        }
        if let Some(dns) = self.dns {
            option(6, dns);
        }
        out.extend([51, 4]);
        out.extend(3600u32.to_be_bytes());
        out.push(255);
        out.resize(300, 0);
        let dest = if peer.ip().is_unspecified() {
            socket.set_broadcast(true)?;
            SocketAddr::new(Ipv4Addr::BROADCAST.into(), 68)
        } else {
            peer
        };
        socket.send_to(&out, dest).await?;
        Ok(())
    }
}
