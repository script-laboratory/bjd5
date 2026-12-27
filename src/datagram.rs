use super::*;
use hickory_proto::{
    op::{Message, MessageType, ResponseCode},
    rr::{
        RData, Record, RecordType,
        rdata::{A, AAAA},
    },
};

async fn exchange(target: &str, packet: &[u8]) -> Result<Vec<u8>> {
    let remote = tokio::net::lookup_host(target)
        .await?
        .next()
        .context("target")?;
    let socket = UdpSocket::bind(if remote.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    })
    .await?;
    socket.connect(remote).await?;
    socket.send(packet).await?;
    let mut buf = vec![0; 65535];
    let len = timeout(Duration::from_secs(5), socket.recv(&mut buf)).await??;
    buf.truncate(len);
    Ok(buf)
}

pub async fn dns(packet: &[u8], s: &Server) -> Result<Vec<u8>> {
    let request = Message::from_vec(packet)?;
    ensure!(
        request.message_type() == MessageType::Query && request.queries().len() == 1,
        "invalid query"
    );
    let q = &request.queries()[0];
    let name = q
        .name()
        .to_ascii()
        .trim_end_matches('.')
        .to_ascii_lowercase();
    let mut answer = Message::new();
    answer
        .set_id(request.id())
        .set_message_type(MessageType::Response)
        .set_authoritative(true)
        .add_query(q.clone())
        .set_recursion_desired(request.recursion_desired())
        .set_recursion_available(!s.target.is_empty());
    if let Some(ip) = s.records.get(&name) {
        let data = match ip {
            IpAddr::V4(ip) => RData::A(A(*ip)),
            IpAddr::V6(ip) => RData::AAAA(AAAA(*ip)),
        };
        if q.query_type() == data.record_type() || q.query_type() == RecordType::ANY {
            answer.add_answer(Record::from_rdata(q.name().clone(), 60, data));
        }
    } else if !s.target.is_empty() && request.recursion_desired() {
        let bytes = exchange(&s.target, packet).await?;
        let upstream = Message::from_vec(&bytes)?;
        ensure!(
            upstream.id() == request.id()
                && upstream.queries() == request.queries()
                && upstream.message_type() == MessageType::Response,
            "invalid reply"
        );
        return Ok(bytes);
    } else {
        answer.set_response_code(ResponseCode::NXDomain);
    }
    Ok(answer.to_vec()?)
}

async fn tftp(addr: SocketAddr, packet: &[u8], s: &Server) -> Result<()> {
    let socket = UdpSocket::bind((s.listen.ip(), 0)).await?;
    socket.connect(addr).await?;
    let mut fields = packet.get(2..).context("short request")?.split(|&b| b == 0);
    let name = std::str::from_utf8(fields.next().context("filename")?)?;
    if !packet.starts_with(&[0, 1])
        || !fields
            .next()
            .is_some_and(|mode| mode.eq_ignore_ascii_case(b"octet"))
    {
        socket.send(b"\0\x05\0\x04Read octet only\0").await?;
        return Ok(());
    }
    let Ok(path) = files::resolve(&s.root, name).await else {
        socket.send(b"\0\x05\0\x01Not found\0").await?;
        return Ok(());
    };
    let mut file = tokio::fs::File::open(path).await?;
    let mut block = 1u16;
    loop {
        let mut buf = vec![0, 3];
        buf.extend_from_slice(&block.to_be_bytes());
        (&mut file).take(512).read_to_end(&mut buf).await?;
        let mut ack = [0; 5];
        let mut confirmed = false;
        for _ in 0..5 {
            socket.send(&buf).await?;
            if let Ok(Ok(4)) = timeout(Duration::from_secs(2), socket.recv(&mut ack)).await
                && ack[..2] == [0, 4]
                && ack[2..4] == buf[2..4]
            {
                confirmed = true;
                break;
            }
        }
        ensure!(confirmed, "missing acknowledgement");
        if buf.len() < 516 {
            break;
        }
        block = block.wrapping_add(1);
    }
    Ok(())
}

pub async fn handle(
    socket: &UdpSocket,
    addr: SocketAddr,
    packet: Vec<u8>,
    s: &Server,
) -> Result<()> {
    let response = match s.kind {
        Kind::UdpTunnel => exchange(&s.target, &packet).await?,
        Kind::Dhcp => {
            return s
                .network
                .as_ref()
                .context("network")?
                .respond(socket, addr, &packet)
                .await;
        }
        Kind::Sip => s.registrar.respond(&packet)?,
        Kind::Dns => dns(&packet, s).await?,
        Kind::Tftp => return tftp(addr, &packet, s).await,
        _ => unreachable!(),
    };
    socket.send_to(&response, addr).await?;
    Ok(())
}
