BlackJumboDog
=============

## Rust 版（Windows x64、移植途中）

配布 ZIP を展開して bjd.exe を起動します。管理画面に「稼働中」と表示されたら http://127.0.0.1:8080/ を開いてください。初期設定では Web と DNS（UDP 53535、bjd.test）のみがローカルで動きます。「設定をメモ帳で開く」で bjd.toml を編集し、保存後に停止、開始の順で反映します。停止すると処理中の接続も終了します。

### ビルドとテスト

Windows x64、Git Bash、Rust stable の x86_64-pc-windows-gnu、MinGW-w64 の bin を PATH に設定します。Windows Server 2022 で確認しました。実通信テストは Python 3.13 の標準ライブラリを使います。

~~~sh
cargo build --locked --release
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

C# 版は元のソリューションから参照できます。Rust 版は独立した実行ファイルです。旧 Option.ini、メール保存形式、プラグイン、リモート管理プロトコルには非互換です。設定は手動で移行してください。旧 GUI の詳細設定・ログ機能、CGI・SSI、DNS ゾーン管理、動的 DHCP、外部メール配送・メーリングリスト、プロキシのキャッシュ・フィルター、インストーラー等は未移植です。

[Apache License Version 2.0](LICENSE)
