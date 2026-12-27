"""Run with Python 3 after cargo build --release on Windows."""
import base64
import ftplib
import http.client
import io
import json
import os
from pathlib import Path
import poplib
import secrets
import smtplib
import socket
import subprocess
import tempfile

HOST = '127.0.0.1'
EXE = Path(__file__).resolve().parents[1] / 'target/release/bjd.exe'
socket.setdefaulttimeout(5)


def exercise(directory):
    password = secrets.token_hex()
    env = dict(os.environ, BJD_TEST_PW=password)
    settings = []
    ports = {}
    reserved = []

    def add(kind, options='', udp=False):
        sock = socket.socket(type=socket.SOCK_DGRAM if udp else socket.SOCK_STREAM)
        sock.bind((HOST, 0))
        reserved.append(sock)
        port = sock.getsockname()[1]
        ports[kind] = port
        settings.append(f'[[server]]\nkind="{kind}"\nlisten="{HOST}:{port}"\n{options}\n')
        return port

    def target(kind):
        return f'target="{HOST}:{ports[kind]}"'

    www = directory / 'www'
    www.mkdir()
    (directory / 'mail').mkdir()
    body = b'BlackJumboDog' * 80
    (www / 'index.html').write_bytes(body)
    users = 'users={local="BJD_TEST_PW"}'
    public_port = add('web', 'root="www"')
    add('proxy_http', target('web'))
    ports['protected'] = add('web', 'root="www"\n' + users)
    ports['web'] = public_port
    ports['acl_denied'] = add('forward_proxy', 'allow=["192.0.2.0/24"]')
    add('forward_proxy', 'access_log=true\ndeny_domains=["blocked.example.org"]\n' + users)
    add('sample')
    add('tcp_tunnel', target('sample'))
    add('dns', 'records={"bjd.test"="127.0.0.1"}', True)
    add('udp_tunnel', target('dns'), True)
    add('dns_tcp', 'records={"bjd.test"="127.0.0.1"}')
    add("remote", "writable=true" + chr(10) + users)
    add('sip', udp=True)
    add('dhcp', """[server.network]
address="192.0.2.1"
mask="255.255.255.0"
reservations={"02:00:00:00:00:01"="192.0.2.5"}""", True)
    add('tftp', 'root="www"', True)
    add('ftp', 'root="www"\nwritable=true\n' + users)
    add('smtp', 'root="mail"\ndomain="bjd.test"\n' + users)
    add('pop3', 'root="mail"\n' + users)
    add('web_api', 'root="mail"\n' + users)
    add('proxy_pop3', target('pop3'))
    add('proxy_smtp', target('smtp'))
    for sock in reserved:
        sock.close()
    config = directory / 'bjd.toml'
    config.write_text(''.join(settings), encoding='utf8')
    subprocess.run([EXE, '--check', directory], env=env, check=True)
    with subprocess.Popen([EXE, '--console', directory], env=env, stdout=subprocess.PIPE) as proc:
        try:
            assert proc.stdout.readline()
            verify(ports, body, password)
            log = (directory / 'proxy-access.jsonl').read_text()
            assert password not in log and 'private-query' not in log
            assert {json.loads(line)['status'] for line in log.splitlines()} >= {407, 403, 400}
        finally:
            proc.terminate()
            proc.wait(5)


def verify(ports, body, password):
    def get(kind, path, status=200, headers=None):
        con = http.client.HTTPConnection(HOST, ports[kind])
        con.request('GET', path, headers=headers or {})
        response = con.getresponse()
        assert response.status == status, (kind, path, response.status)
        data = response.read()
        con.close()
        return data

    assert get('web', '/') == body
    get('web', '/%2e%2e/bjd.toml', 404)
    get('web', '/index.html%3A%3A$DATA', 404)
    assert get('proxy_http', f'http://{HOST}:{ports["web"]}/') == body
    get('proxy_http', 'http://example.org/', 403)
    tunnel = http.client.HTTPConnection(HOST, ports['proxy_http'])
    try:
        tunnel.set_tunnel(HOST, ports['web'])
        tunnel.request('GET', '/')
        assert tunnel.getresponse().read() == body
    finally:
        tunnel.close()
    token = base64.b64encode(f'local:{password}'.encode()).decode()
    auth = {'Proxy-Authorization': 'Basic ' + token}
    get('forward_proxy', 'http://example.org/', 407)
    get('forward_proxy', 'http://example.org/', 407, {'Authorization': 'Basic ' + token})
    get('forward_proxy', '/', 400, auth)
    for dest in ['127.0.0.1', '[::1]', '10.0.0.1', 'blocked.example.org', 'example.org:25']:
        get('forward_proxy', f'http://{dest}/?private-query', 403, auth)
    with socket.create_connection((HOST, ports['acl_denied'])) as denied:
        try:
            denied.sendall(b'GET http://127.0.0.1/ HTTP/1.1\r\nHost: localhost\r\n\r\n')
            assert denied.recv(1) == b''
        except ConnectionError:
            pass
    with socket.create_connection((HOST, ports['tcp_tunnel'])) as client:
        client.sendall(b'hello\r\n')
        assert client.makefile('rb').readline() == b'hello\r\n'
    print('Web, proxy, TCP OK')
    with socket.socket(type=socket.SOCK_DGRAM) as udp:
        packet = bytearray(240)
        packet[:3] = bytes([1, 1, 6])
        packet[28:34] = bytes([2, 0, 0, 0, 0, 1])
        packet[236:] = bytes([99, 130, 83, 99])
        for request, expected in [(1, 2), (3, 5)]:
            udp.sendto(packet + bytes([53, 1, request, 50, 4, 192, 0, 2, 5, 255]), (HOST, ports['dhcp']))
            response = udp.recv(512)
            assert response[242] == expected and response[16:20] == bytes([192, 0, 2, 5])
        sip = (b'REGISTER sip:bjd.test SIP/2.0\r\nVia: SIP/2.0/UDP localhost\r\n'
               b'From: <sip:local@bjd.test>\r\nTo: <sip:local@bjd.test>\r\n'
               b'Call-ID: 1\r\nCSeq: 1 REGISTER\r\nContact: <sip:local@localhost>\r\n\r\n')
        udp.sendto(sip, (HOST, ports['sip']))
        response = udp.recv(1024)
        assert response.startswith(b'SIP/2.0 200') and b'Contact: <sip:local@localhost>' in response
        print('DHCP, SIP OK')
        query = bytes.fromhex('12340100000100000000000003626a6404746573740000010001')
        udp.sendto(query, (HOST, ports['udp_tunnel']))
        with socket.create_connection((HOST, ports['dns_tcp'])) as tcp:
            tcp.sendall(len(query).to_bytes(2, 'big') + query)
            buf = tcp.makefile('rb')
            size = int.from_bytes(buf.read(2), 'big')
            assert buf.read(size).endswith(socket.inet_aton(HOST))
        packet = udp.recv(512)
        assert packet[:2] == query[:2] and packet.endswith(socket.inet_aton(HOST))
        udp.sendto(b'\0\1index.html\0octet\0', (HOST, ports['tftp']))
        data = b''
        for block in range(1, 4):
            packet, peer = udp.recvfrom(516)
            assert packet[:4] == bytes([0, 3, 0, block])
            data += packet[4:]
            udp.sendto(bytes([0, 4, 0, block]), peer)
        assert data == body
    with socket.create_connection((HOST, ports['ftp'])) as control:
        with control.makefile('rb') as replies:
            assert replies.readline().startswith(b'220')
            control.sendall(b'NOOP ' + b'x' * 505 + b'\r\n')
            assert replies.readline()
            control.sendall(b'NOOP ' + b'x' * 506 + b'\r\n')
            assert not replies.readline()

    with ftplib.FTP() as ftp:
        ftp.connect(HOST, ports['ftp'])
        ftp.login('local', password)
        ftp.storbinary('STOR upload.txt', io.BytesIO(body))
        assert 'upload.txt' in ftp.nlst()
        buffer = io.BytesIO()
        ftp.retrbinary('RETR upload.txt', buffer.write)
        assert buffer.getvalue() == body
    print('DNS, UDP, TFTP, FTP OK')
    with smtplib.SMTP(HOST, ports['proxy_smtp'], local_hostname='localhost') as smtp:
        smtp.sendmail('test@bjd.test', 'local@bjd.test', 'Subject: test\r\n\r\n.body')
    headers = {'Authorization': 'Basic ' + base64.b64encode(f'local:{password}'.encode()).decode()}
    get('protected', '/', 401)
    get('protected', '/', 401, {'Authorization': headers['Authorization'].replace('Basic', 'Unknown')})
    assert get('protected', '/', headers=headers) == body
    get('remote', '/services', 401)
    services = json.loads(get('remote', '/services', headers=headers))
    assert services[0]['server'].startswith('Web ') and services[0]['accepted'] > 0
    for action in ['pause', 'resume']:
        con = http.client.HTTPConnection(HOST, ports['remote'])
        con.request('PUT', '/services/0?action=' + action, headers=headers)
        assert con.getresponse().status == 204
        con.close()
        services = json.loads(get('remote', '/services', headers=headers))
        assert services[0]['paused'] == (action == 'pause')
    assert get('web', '/') == body
    print('Remote control OK')
    get('web_api', '/mail/message', 401)
    assert len(json.loads(get('web_api', '/mail/message', headers=headers))['data']) == 1
    pop = poplib.POP3(HOST, ports['proxy_pop3'])
    pop.user('local')
    pop.pass_(password)
    assert pop.stat()[0] == 1 and pop.retr(1)[1][-1] == b'.body'
    pop.dele(1)
    pop.quit()
    assert json.loads(get('web_api', '/mail/message', headers=headers))['data'] == []
    print('SMTP, POP3, mail API OK')


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as temp:
        exercise(Path(temp))
