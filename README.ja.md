# ginZO

[English](README.md) | 日本語

Matrix 用のデスクトップクライアント（Linux）。エンドツーエンド暗号化とプライバシーを重視しています。

> [!WARNING]
> **ginZO はアルファ版です。** バグや、ローカルデータを含む互換性のない変更がありえます。
> 唯一の Matrix クライアントとして頼らず、リカバリーキーは安全な場所に保管してください。

<p>
  <img src="assets/icon.svg" alt="ginZO" width="15%">
  <img src="assets/themes/shiba-red-256.png" alt="赤" width="15%">
  <img src="assets/themes/shiba-blue-256.png" alt="青" width="15%">
  <img src="assets/themes/shiba-brown-256.png" alt="茶" width="15%">
  <img src="assets/themes/shiba-green-256.png" alt="緑" width="15%">
  <img src="assets/themes/shiba-purple-256.png" alt="紫" width="15%">
</p>

## スクリーンショット

<p>
  <img src="assets/screenshots/login.png" alt="サインイン画面" width="49%">
  <img src="assets/screenshots/chat.png" alt="チャット画面" width="49%">
</p>
<p>
  <img src="assets/screenshots/search-red-light.png" alt="メッセージ検索（赤・ライト）" width="49%">
  <img src="assets/screenshots/room-settings-green.png" alt="ルーム設定（緑・ダーク）" width="49%">
</p>

## ダウンロード
x86_64 Linux 用のパッケージを [Releases](https://github.com/gloomydog/ginZO/releases/latest) に置いています。
どのファイルにも `.sha256` が付いているので、`sha256sum -c <ファイル名>.sha256` で確認できる。

**Debian / Ubuntu**（`.deb`。Ubuntu 24.04 でビルドしたので glibc 2.39 以上が必要：Ubuntu 24.04 以降、Debian 13 以降など）
```sh
sudo apt install ./ginzo_0.4.1-1_amd64.deb
```

**バイナリ**（[`ginzo-0.4.1-x86_64-linux.tar.gz`](https://github.com/gloomydog/ginZO/releases/tag/v0.4.1)。Arch Linux で fat LTO ビルド）
**glibc 2.43 以上**（今の Arch Linux など）と **SQLite 3**（libsqlite3）が必要。
```sh
tar xzf ginzo-0.4.1-x86_64-linux.tar.gz
cd ginzo-0.4.1-x86_64-linux
./ginzo
# アプリ一覧に登録する場合
install -Dm755 ginzo ~/.local/bin/ginzo
install -Dm644 ginzo.png ~/.local/share/icons/hicolor/256x256/apps/ginzo.png
install -Dm644 ginzo.desktop ~/.local/share/applications/ginzo.desktop
```

それ以外の環境では、下の手順でソースからビルドしてください。

## 必要なもの
- Rust (rustup) 1.96以上（rustup update で更新）
- Debian/Ubuntu: sudo apt install build-essential pkg-config libsqlite3-dev libxkbcommon-dev fonts-noto-cjk
- Fedora: sudo dnf install gcc pkgconf sqlite-devel libxkbcommon-devel google-noto-sans-cjk-fonts
- Arch: sudo pacman -S base-devel pkgconf sqlite libxkbcommon noto-fonts-cjk

## 起動
    git clone https://github.com/gloomydog/ginZO.git
    cd ginZO
    cargo run --release

配布用と同じ最適化（fat LTO）でビルドするには `cargo build --profile dist`（target/dist/ginzo に出る。時間がかかる）

## デスクトップに登録（アイコン付き）
    ./install-desktop.sh
ビルドして ~/.local/bin/ginzo に置き、柴犬のアイコンと .desktop をアプリ一覧に登録する。
取り消しは `./install-desktop.sh --uninstall`。アイコンの元画像は assets/icon-1024.png

## 言語
- ⚙ Settings → Appearance → Language で English / 日本語 を切り替え（すぐ反映）。ログイン画面の下でも選べる

## 日本語入力（IME）
- OS の入力メソッド（fcitx5 / IBus など）をそのまま使う。入力欄で切り替えキー（半角/全角 など）を押せば日本語になる
- **KDE Plasma（Wayland）** では、KWin 経由でないと Wayland アプリに IME がつながらない。
  システム設定 → キーボード → 仮想キーボード で **Fcitx 5 Wayland Launcher** を選んで適用し、ginZO を起動し直す
  （ただの「Fcitx 5」では入力できないことがある）
- 設定を変えずに試すなら XWayland で起動：`WAYLAND_DISPLAY= ginzo`（`XMODIFIERS=@im=fcitx` が必要。通常は fcitx5 が設定済み）

## メモリ使用量
Arch Linux・KDE Plasma（Wayland）で、配布用ビルド（`cargo build --profile dist`、56.7 MiB）をデモモード（`GINZO_DEMO=1`）で起動し、約 8 秒後に `smem` で測定：

| 指標 | 値 | 意味 |
|------|----|------|
| USS | 約 54 MiB | ginZO だけが使うメモリ |
| PSS | 約 86 MiB | USS に共有ライブラリの按分を足したもの |
| RSS | 約 210 MiB | 共有ライブラリやフォントも含めた全体 |

実際のアカウントでは、開いたルームや画像の量に応じて増える。

## 通知・未読・リンク
- アプリの起動中、見ていないルームに新着メッセージが届くとデスクトップ通知を出す。通知をクリックするとそのルームを開く
- ⚙ Settings → Notifications でオン／オフと、内容（ルーム名・送信者・本文）を表示するかを選べる。ロック中は「新着メッセージ」とだけ表示。他のクライアントでミュートしたルームは通知しない
- ルーム名の横に未読数を表示。どこまで読んだかはこの端末の暗号化ストアにだけ記録し、既読通知はサーバーに送らない
- メッセージ中の http:// / https:// のリンクはクリックで開く（それ以外のスキームは開かない）。開く前に本当の行き先を確認するダイアログを出す。
  国際化ドメインは punycode で表示し、`user@host` で別のサイトに見せかけるリンクや暗号化されていない http には警告を出す

## アカウント設定
- ⚙ Settings → Account：プロフィール画像（メタデータを除去してからアップロード）、表示名、メールアドレス・電話番号の追加と削除
- matrix.org のようにアカウント管理を OAuth（MAS）に任せているサーバーでは、メール・電話番号はサーバーのアカウントページで変更する（ボタンで開く）

## 画像・動画の送受信
- 入力欄左の 📎 ボタン、またはファイルをウィンドウにドロップすると選択中のルームへ送信
- 受信した画像はタイムラインにプレビュー表示。クリック／Open で既定のアプリで開く
- 動画・音声は ▶ Play で既定のプレイヤーを起動（xdg-open）。Save… で保存

## セキュリティ
- ローカルデータ（暗号鍵・メッセージ・メディアキャッシュ）とアクセストークンは暗号化して保存。
  鍵は OS のキーリング（gnome-keyring / KWallet 等）に置く。キーリングが無い環境では起動時にパスフレーズを入力
- 部屋の鍵は「持ち主が署名した端末」にだけ配る（署名のない端末には渡さない）
- 送信する画像（JPEG/PNG/WebP）から EXIF・XMP 等のメタデータ（位置情報など）を無劣化で除去。向きだけは残す
- 受信ファイルは中身で種別を判定し、画像・動画・音声以外は外部アプリで開かない（保存のみ）
- 開いたメディアは $XDG_RUNTIME_DIR/ginzo/media に置き、終了・ログアウト時に削除
- メッセージ横の印：🛡 緑＝検証済みの送信者 / 🛡 灰＝未検証、または鍵をバックアップ・ファイルから復元したため送信者を確認できない / ⚠ 赤＝署名のない端末や身元変更 / 🔓＝暗号化なし
- http:// のホームサーバーには接続しない（localhost を除く）
- TLS はポスト量子ハイブリッド鍵交換（X25519MLKEM768）を優先。上部バーに 🛡 PQ TLS と表示。
  設定で「PQ 必須」にすると、対応していないサーバーには接続しない
- 起動時パスフレーズは Argon2id（64 MiB）で鍵にする（GPU での総当たりに強い）。古い保管庫は次の解除時に自動で強化
- コアダンプと ptrace を禁止（クラッシュしても鍵がディスクに残らない。他のプロセスからメモリを読めない）
- Landlock サンドボックス：書き込めるのは ginZO のデータ・キャッシュ・/tmp と、ダウンロード・ドキュメント・ピクチャ・ビデオ・ミュージック・デスクトップだけ。
  /usr の外にあるプログラムは実行できない。リンクやメディアは、サンドボックスの前に起動した小さな起動係が確かめ直してから開く。
  問題の切り分けには `GINZO_NO_SANDBOX=1` で無効にできる
- 起動時パスフレーズと偽パスフレーズ（⚙ 設定）。偽パスフレーズで解除するとローカルデータを鍵ごと消去し、空のアカウント画面を表示
- 🔔 セキュリティ通知：相手や自分のアカウントに新しい端末が追加された、身元が変わった、を通知。端末のブロックも可能
- 低メタデータモード：在席を常に offline、端末名・User-Agent を汎用名に、元のファイル名を送らない、送信を 0.5〜4 秒ランダムに遅らせる

## 画面の確認だけしたいとき
    GINZO_DEMO=1 cargo run --release
（GINZO_DEMO=light / 0.6 / space で、ライトモード・透過・スペース表示を試せる。ja で日本語、picker でリアクションの小窓）
見本データで表示する（サーバーにもローカルデータにも触れない）

## サインイン・複数アカウント
- 初回起動時は「Create account / Sign in」の画面。OAuth 2.0（ブラウザでサーバーのページを開く）で登録・サインイン
- OAuth に対応していない古いサーバーは「Sign in with a password instead」からパスワードでログイン
- 複数アカウント：名前（左上）のメニュー → Add another account… / アカウント切り替え（Ctrl+K からも可）
  - 全アカウントが同時に同期し続け、画面には選んだ 1 つを表示。裏のアカウントの端末・身元の警告も届く
  - ローカルデータは保管庫（vault.json）にまとめ、起動パスフレーズ 1 つで全アカウントを守る
- 同期：サーバーが対応していれば Simplified Sliding Sync（MSC4186）、無ければ従来の /sync（低メタデータモードでは常に従来方式）
- Invisible Cryptography（MSC4153）：持ち主が検証していない端末からのメッセージは表示せず、未検証の自分の端末には検証を促す
- 署名鍵（クロス署名）がまだ無いアカウントでは、ログイン時に自動で作る。すでにある鍵は置き換えない
- 端末の検証：相手の端末がカメラで読めるなら QR コードを表示（スマートフォンの Element などで読み取る）。「Compare emoji instead」で絵文字の照合に切り替えられる
- OAuth の登録で送るアプリのページは環境変数 GINZO_CLIENT_URI で変えられる（既定は https://github.com/gloomydog/ginZO）

## ロック・端末管理
- 自動ロック：Settings → Security → Auto-lock で時間を選ぶ（Off / 1〜60 分、既定 5 分）。Ctrl+L ですぐロック。
  パソコンの画面ロックやスリープでも一緒にロックする（同じ画面でオフにできる）
- 他のアプリとコピー＆ペーストできる。回復キーをコピーしたときは、クリップボード履歴に残さず 30 秒後に消去する
- ロック中は画面に出ていた会話をメモリから消し、解除後に読み直す（起動パスフレーズが必要）
- 鍵のバックアップ作成：Settings → Security → Set up key backup。回復キーは一度だけ表示
- 偽パスフレーズを使うと、ローカル消去に加えてサーバー側でもこの端末をログアウト
- Settings → Devices：自分の端末の一覧（検証状態・最終利用）と削除

## メッセージの返信・編集・削除
- 吹き出しをクリック → リアクションの小窓（よく使う絵文字・全絵文字・カスタム絵文字、↩ Reply で返信）
- 吹き出しの下のリアクションを押すと、自分のリアクションを付け外し（マウスを乗せると誰が付けたか表示）
- 右クリック → Reply / React / Copy text / Edit / Delete（編集・削除は自分のメッセージのみ）
- 空の入力欄で ↑ → 自分の最後のメッセージを編集
- 右クリック → Forward…（別のルームへ転送。暗号化ルームから暗号化されていないルームへ送るときは警告）、Pin（ピン留め）、Ignore（送信者を無視）
- ピン留めがあるルームでは、上部の「📌 N pinned message(s)」で一覧を開く

## 書式・メンション・下書き
- Markdown で書式を付けて送る（`**太字**`、`*斜体*`、`` `コード` ``、```` ``` ```` のコードブロック、`> 引用`、箇条書き、`~~取り消し線~~`）。改行はそのまま改行。入力した HTML はタグとして送らず文字のまま。受け取った書式付きメッセージ（見出し・太字・引用・リスト・コードなど）もその書式で表示（外部の画像は読み込まない）。⚙ Settings → Appearance → Messages でオフにできる。`/plain 本文` でその 1 通だけ書式なし
- `@` に続けて名前の一部を入力するとメンバーの候補が出る（↑↓ で選び Tab / Enter で決定、Esc で閉じる）。m.mentions を付けて送るので相手に通知が届く。メンバー一覧は @ を入力したルームでだけ読み込む
- 送らずに別のルームへ移ると、ルームごとに下書きとして残る。下書きはメモリ上だけで、ロック・終了で消える

## 招待・会話・無視・投票
- 届いた招待はルーム一覧の上に表示。Join（参加）/ Decline（拒否）/ ⋯ → 断って招待した人を無視
- ユーザー検索：名前か `@名前:サーバー` でサーバーのユーザー一覧を検索（多くのサーバーは同じルームか同じサーバーの人しか出さないので、見つからなければ完全な ID を入力）。低メタデータモードでは一覧を検索せず、ID の直接入力のみ
- 招待：ルーム上部の 👤＋ Invite、ルーム一覧の右クリック → Invite people…、`/invite @user:server`
- 1 対 1 の会話（DM）：＋ → Start a chat…、メッセージの右クリック → Message ○○、`/dm @user:server`。その人との DM が既にあればそれを開き、無ければ暗号化したルームを作って招待
- 無視したユーザーのメッセージと招待は表示されない（相手には知らされない）。⚙ Settings → Privacy → Ignored users で解除
- 投票（MSC3381。Element の新しい `m.poll.*` 形式の投票も表示・投票できる）：入力欄の 📊 ボタン（公開投票／締め切りまで結果を隠す非公開投票を選べる）、`/poll 質問 | 選択肢1 | 選択肢2`、またはコマンドパレットの「Create a poll…」。選択肢を押して投票（押し直すと変更）。自分の投票は右クリック → End poll で締め切り

## ルームの管理・探す・検索
- ルームの設定：ルーム上部の ⚙ か右クリック → Room settings…。名前・トピック・アイコンの変更、メンバー一覧（役割つき）、役割の変更（Member / Moderator / Admin）、ルームから外す・BAN・BAN 解除。操作の前に確認し、取り消せない変更は警告
- 公開ルームを探す：＋ → Explore public rooms…。自分のサーバーか、別のサーバー（例：matrix.org）の公開ルーム一覧を検索して参加
- メッセージ検索：Ctrl+F か 🔍。この端末に読み込み済みのメッセージから探す（暗号化ルームはサーバーで検索できないため）。「古いメッセージを読み込む」でさらに遡れる。結果を押すとそのメッセージへ移動
- 画像の貼り付け：Ctrl+V（スクリーンショットなど）。送る前にプレビューで確認

## カスタム絵文字・ステッカー（MSC2545）
- ⚙ Settings → Emoji：ショートコードを決めて「Add image…」で自分のパックに画像を追加（アカウントに保存され、全ルームで使える）
  - 用途は「絵文字とステッカー／絵文字のみ／ステッカーのみ」。画像のメタデータは除去してからアップロード
  - 絵文字の画像はアバターと同じく暗号化されない（MSC2545 の仕様）
- ルームのパック（im.ponies.room_emotes）も使える。「Enable in all rooms」で他のルームでも使う（im.ponies.emote_rooms）
- 入力欄の 😀 から絵文字を入れる／ステッカーを送る。本文に :shortcode: と書けばカスタム絵文字になる
- カスタム絵文字でのリアクションも可（mxc:// をキーにし、ショートコードを MSC4027 の形で添える）

## 過去のメッセージを読む（鍵のバックアップ）
- ⚙ Settings → Security → Key backup に回復キー（またはセキュリティフレーズ）を入れて Restore
- Element で書き出した鍵ファイル（Export E2E room keys）も「Import from a key file instead」から読み込める
- ⚙ Settings → Security → Export room keys：部屋の鍵をパスフレーズ付きのファイルに書き出す（Element と同じ形式）
- ⚙ Settings → Devices：この端末のセッション ID とセッションキー（指紋）を表示。手動での検証に使う
- 復号できないメッセージがあるルームには「Restore…」の案内が出る

## スペース・見た目
- 左端の列がスペース。⌂ ですべてのルーム、＋ でスペース作成（作成時に既存ルームを選んで入れられる）
- ルーム一覧の ＋ からルーム作成・スペースへの追加。右クリックでスペースから外す／退出
- ⚙ Settings → Appearance：テーマ（System / Dark / Light）、色のテーマ（赤・青・茶・黄緑・紫の犬。上下のバー・選択・自分の吹き出しが犬の色になり、アプリ内のアイコンも変わる）と背景の不透明度（30〜100%、文字は不透明のまま）

## 操作
- Ctrl+K：コマンドパレット（ルーム検索・各種操作） / Alt+↑↓：ルーム切替 / Ctrl+F：メッセージ検索 / Ctrl+V：画像を貼り付けて送る / Ctrl+,：設定 / Esc：閉じる
- 入力欄のコマンド：/me /join /leave /invite /dm /file /poll /plain /verify /lowmeta on|off /settings /alerts /help（//text で / から始まる文を送信）

## データの場所
~/.local/share/ginzo/ （vault.json と accounts/。どちらも暗号化済み）
消すと次回はログイン画面から始まる。旧名（matrix-gui）のデータとキーリングの鍵は、初回起動時に自動で移る。


## ライセンス
MIT（[LICENSE](LICENSE)）。脆弱性の報告は [SECURITY.md](SECURITY.md) を参照。
