BlackJumboDog
=============

## Rust 版（Windows x64、移植途中）

配布 ZIP を展開して bjd.exe を起動します。管理画面に「稼働中」と表示されたら http://127.0.0.1:8080/ を開いてください。初期設定では Web と DNS（UDP 53535、bjd.test）のみがローカルで動きます。

### 管理画面での設定

1. 左の一覧でサーバーを選択します。新規作成は一覧上の種類を選び「追加」を押します。「このサーバーを使用する」を外すと、設定を残して無効にできます。
2. 待受 IP とポートを入力し、Web なら「参照」で公開フォルダーを選びます。DNS はホスト名と IP、DHCP は MAC と固定 IPv4、利用者はユーザー名とパスワードを格納した環境変数名を入力し、「行を追加」を押します。追加後は下の一覧を直接編集し、不要な行は削除します。パスワードの値は入力せず、環境変数は起動前に設定します。
3. ACL は許可する IP または CIDR を 1 行ずつ入力します。空欄はこの PC のみです。指定した場合は必要に応じて 127.0.0.1 や ::1 も含めます。
4. 「設定を検査」で入力内容を確認し、「保存して反映」を押します。稼働中は処理中の接続を終了して全サーバーを再起動し、待受に失敗すると以前の設定で再起動を試みます。停止中は保存後に「開始」を押します。

一覧の切り替えでは編集中の値が保持されます。保存時に bjd.toml を再生成するためコメントと書式は引き継がれません。直前の内容は bjd.toml.bak に残ります。外部で編集したときは「停止」→「再読込」→「開始」の順で反映してください。Windows サービスは別プロセスです。

[公式ドキュメント（導入編）](https://www.sapporoworks.ne.jp/spw/?page_id=517) を参考に、Rust 版で利用できる項目を表示します。

### 社内からインターネットへのフォワードプロキシ

1. 管理画面で「フォワードプロキシ」を追加し、待受 IP をサーバーの社内側 IP（例 192.168.10.5）、ポートを 3128 にします。
2. ACL に社内端末の範囲（例 192.168.10.0/24）を入力します。空欄はこの PC のみで、/0 は指定できません。Windows ファイアウォールで同じ範囲からの TCP 3128 を許可します。
3. 「設定を検査」→「保存して反映」で起動します。端末の HTTP と HTTPS の両方に同じ HTTP プロキシを指定します。端末から次の例で確認できます。

```powershell
curl.exe -x http://192.168.10.5:3128 http://example.com/
curl.exe -x http://192.168.10.5:3128 https://example.org/
```

同じ設定を TOML で追加する場合の例です。

```toml
[[server]]
kind = "forward_proxy"
listen = "192.168.10.5:3128"
allow = ["192.168.10.0/24"]
http_ports = [80]
connect_ports = [443]
allow_domains = []
deny_domains = []
access_log = false
# users = { alice = "BJD_PROXY_ALICE" }
```

- ポートとドメインは GUI ではカンマ区切りです。ポートの空欄は HTTP 80、CONNECT 443 に戻ります。ループバック、プライベート IP、リンクローカルなどは名前解決後にも除外します。
- 許可ドメインが空欄なら公開 IP 宛てを許可します。指定時はその名前と配下だけを許可し、IP 直接指定も拒否します。例えば許可に example.org、拒否に blocked.example.org を入力すると、後者とその配下を除外できます。拒否が優先です。ドメインは ASCII で入力してください。
- ユーザーを登録すると Basic プロキシ認証が必須になります。例では起動前に環境変数 BJD_PROXY_ALICE にパスワードを設定します。端末からプロキシまでの認証情報は平文相当のため、信頼できる社内回線で利用してください。
- 「アクセスログを記録」で設定フォルダーの proxy-access.jsonl に時刻、接続元 IP、メソッド、要求先ホスト、ポート、応答コードを追記します。CONNECT の 200 はトンネル確立を示します。
- CONNECT は要求されたホストとポートを検査し、その先の TLS 通信をそのまま中継します。暗号化された URL や内容の検査、キャッシュは未対応です。待受ごとに同時 128 接続、接続開始から最大 30 分です。

### ビルドとテスト

Windows x64、Git Bash、Rust stable の x86_64-pc-windows-gnu、MinGW-w64 の bin を PATH に設定します。Windows Server 2022 で確認しました。実通信テストは Python 3.13 の標準ライブラリを使います。

~~~sh
cargo build --locked --release
cargo test --locked --release
cargo clippy --release -- -D warnings
python tests/windows.py
target/release/bjd.exe --gui .
~~~

引数を省略すると実行ファイルと同じディレクトリから設定を読みます。第1引数に --gui、--console（Ctrl+C で停止）、--check（設定検査）、--service（サービス制御マネージャー用）を指定できます。第2引数で設定ディレクトリを指定できます。

### Windows サービス

GUI を終了し、管理者だけが書き込める固定ディレクトリに配布物を配置します。管理者 PowerShell でそのディレクトリを開いて実行します。既存版と同じサービス名を使います。

~~~powershell
$exe = (Resolve-Path .\bjd.exe).Path
New-Service -Name BlackJumboDog -BinaryPathName ('"' + $exe + '" --service') -StartupType Manual
Start-Service BlackJumboDog
Suspend-Service BlackJumboDog
Resume-Service BlackJumboDog
Stop-Service BlackJumboDog
~~~

登録を解除する場合は停止後に sc.exe delete BlackJumboDog を実行します。

### 設定

各 [[server]] に kind と listen を指定します。allow を省略するか空配列にするとループバックだけを受け付けます。指定時は列挙した CIDR だけを許可します。root は設定ディレクトリ基準の既存フォルダーです。公開ファイル、メール、証明書、設定は別々に配置してください。users は小文字のユーザー名とパスワードを格納した環境変数名の対応です。実行アカウントの環境変数を設定してください。FTP、POP3、SMTP の通信は平文です。

~~~toml
[[server]]
kind = "web"
listen = "127.0.0.1:8080"
root = "www"
allow = ["127.0.0.1/32"]

[[server]]
kind = "smtp"
listen = "127.0.0.1:2525"
root = "mail"
domain = "bjd.test"
users = { local = "BJD_LOCAL_PASSWORD" }

[[server]]
kind = "pop3"
listen = "127.0.0.1:1110"
root = "mail"
users = { local = "BJD_LOCAL_PASSWORD" }
~~~

| kind | 実装範囲と追加設定 |
| --- | --- |
| web | root 以下の静的ファイルと index.html。users を指定すると全パスで Basic 認証が必須。HTTPS は certificate に PFX パス、password_env に秘密鍵パスワードの環境変数名を指定 |
| dns / dns_tcp | UDP / TCP。records = { "host.test" = "127.0.0.1" } で A または AAAA。target に上流 DNS の host:port を指定すると未知の名前の再帰要求を UDP 転送 |
| dhcp | DHCPv4 の固定予約、DISCOVER と REQUEST、リース1時間。下記の例を参照 |
| ftp | root、users を指定。コマンドは改行込みで最大512バイト。パッシブ転送、一覧、取得。writable = true で新規ファイルの保存を許可 |
| tftp | root 内のファイルを octet モードで取得 |
| smtp / pop3 | ローカル配送と取得。root と users を共有。SMTP の domain に一致する登録宛先のみ受信。SMTP は users の名前のみ参照。上限10 MiB |
| web_api | root、users を指定。Basic 認証で本人の GET /mail/message。writable = true で DELETE /mail/message?filename=ファイル名 と全 SMTP の PUT /mail/control?service=start または stop を許可 |
| remote | 管理者用 users を指定。Basic 認証で GET /services。writable = true で PUT /services/0?action=pause または resume により指定 ID の新規受付を制御。外部待受には HTTPS が必須。web_api と remote の証明書設定は web と共通 |
| sip | UDP の OPTIONS、REGISTER、Expires による登録管理。認証と通話中継は未対応 |
| tcp_tunnel / udp_tunnel | target に固定の host:port を指定。UDP は要求ごとに応答1件 |
| forward_proxy | 社内端末から外部向けの HTTP 転送と HTTPS CONNECT |
| proxy_http | target に指定した1宛先への HTTP と CONNECT |
| proxy_ftp / proxy_smtp / proxy_pop3 / proxy_telnet | target 宛ての TCP 転送。FTP は制御接続のみ |
| sample | TCP で1行を受け取り、その行を返す |

DHCP のローカルテスト例です。実ネットワークでのブロードキャスト配布は未検証です。

~~~toml
[[server]]
kind = "dhcp"
listen = "127.0.0.1:1067"
[server.network]
address = "192.0.2.1"
mask = "255.255.255.0"
reservations = { "02:00:00:00:00:01" = "192.0.2.5" }
~~~

### C# 版との互換性

C# 版は元のソリューションから参照できます。Rust 版は独立した実行ファイルです。旧 Option.ini、メール保存形式、プラグイン、リモート管理プロトコルには非互換です。設定は手動で移行してください。旧 GUI 固有の詳細設定・ログ機能、CGI・SSI、DNS ゾーン管理、動的 DHCP、外部メール配送・メーリングリスト、プロキシのキャッシュ・コンテンツフィルター、インストーラー等は未移植です。

[Apache License Version 2.0](LICENSE)
