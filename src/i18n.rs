//! UI の言語（英語／日本語）。英語の文字列をキーにして、日本語を引く。
//! 表に無い文字列はそのまま（英語で）出す。

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Language {
    #[default]
    English,
    Japanese,
}

static JA: AtomicBool = AtomicBool::new(false);

pub fn set_language(l: Language) {
    JA.store(l == Language::Japanese, Ordering::Relaxed);
}

fn table() -> &'static HashMap<&'static str, &'static str> {
    static T: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    T.get_or_init(|| JA_TABLE.iter().copied().collect())
}

/// 今の言語での表示文字列
pub fn t(s: &str) -> &str {
    if !JA.load(Ordering::Relaxed) {
        return s;
    }
    table().get(s).copied().unwrap_or(s)
}

/// 書式付き：`{}` を順に、`{0}` `{1}` … を番号で埋める（訳文で語順を入れ替えられるように）
pub fn tf(s: &str, args: &[&dyn Display]) -> String {
    let tpl = t(s);
    let mut out = String::with_capacity(tpl.len() + 16);
    let mut next = 0;
    let mut rest = tpl;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('}') {
            Some(j) if after[..j].chars().all(|c| c.is_ascii_digit()) => {
                let idx = if j == 0 {
                    next += 1;
                    next - 1
                } else {
                    after[..j].parse().unwrap_or(usize::MAX)
                };
                if let Some(a) = args.get(idx) {
                    out.push_str(&a.to_string());
                }
                rest = &after[j + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// 通知をエラーとして（赤く、長めに）出すか
pub fn is_error(text: &str) -> bool {
    ["Error", "Can't", "Failed", "エラー", "失敗", "送信できません"]
        .iter()
        .any(|p| text.starts_with(p))
}

const JA_TABLE: &[(&str, &str)] = &[
    // ---- 全体・共通 ----
    ("Message deleted", "削除されたメッセージ"),
    ("Settings", "設定"),
    ("Cancel", "キャンセル"),
    ("Close", "閉じる"),
    ("Remove", "削除"),
    ("Delete", "削除"),
    ("Change", "変更"),
    ("Repeat", "もう一度"),
    ("Dismiss", "閉じる"),
    ("Accept", "承認"),
    ("Decline", "拒否"),
    ("Add", "追加"),
    ("Send", "送信"),
    ("Name", "名前"),
    ("Topic", "トピック"),
    ("Open", "開く"),
    ("Save…", "保存…"),
    ("▶ Play", "▶ 再生"),
    ("Copied", "コピーしました"),
    ("Checking…", "確認中…"),
    ("Synced", "同期しました"),
    ("Syncing…", "同期中…"),
    ("Off", "オフ"),
    ("{} min", "{} 分"),
    ("Error: {}", "エラー：{}"),
    ("Not logged in", "ログインしていません"),
    ("Unknown room", "不明なルームです"),
    ("Unnamed device", "名前のない端末"),
    ("Wrong passphrase", "パスフレーズが違います"),
    ("Error: passphrases do not match", "エラー：パスフレーズが一致しません"),
    ("Click to dismiss", "クリックで閉じる"),
    ("Restoring session…", "セッションを復元しています…"),
    // ---- ヘルプ ----
    ("Command palette (rooms and actions)", "コマンドパレット（ルームと操作）"),
    ("Previous / next room", "前／次のルーム"),
    ("Close palette or window", "パレットやウィンドウを閉じる"),
    ("Send an action message", "動作メッセージを送る"),
    ("Join a room", "ルームに参加"),
    ("Leave the current room", "今のルームから退出"),
    ("Send an image, video or file", "画像・動画・ファイルを送る"),
    ("Verify this device", "この端末を検証"),
    ("Low-metadata mode", "低メタデータモード"),
    ("Open windows", "ウィンドウを開く"),
    ("Send text starting with /", "/ で始まる文を送る"),
    ("Commands and shortcuts", "コマンドとショートカット"),
    // ---- ロック ----
    ("🔒 Locked", "🔒 ロック中"),
    ("Passphrase", "パスフレーズ"),
    ("Unlock", "ロック解除"),
    // ---- 検証の案内 ----
    (
        "Confirm it's really you. Until this device is verified, other people's apps hide the messages you send from it, and you can't read your encrypted history.",
        "本人であることを確認してください。この端末を検証するまで、相手のアプリにはこの端末から送ったメッセージが表示されず、暗号化された過去のメッセージも読めません。",
    ),
    ("Verify with another device", "別の端末で検証"),
    ("Use my recovery key", "回復キーを使う"),
    ("Not now", "あとで"),
    // ---- 回復キー ----
    ("Save your recovery key", "回復キーを保存してください"),
    (
        "Key backup is on. Write this key down or store it in a password manager. You need it to read your old messages on a new device. It is shown only once.",
        "鍵のバックアップを有効にしました。このキーを書き留めるか、パスワードマネージャーに保存してください。新しい端末で過去のメッセージを読むのに必要です。表示はこの一度だけです。",
    ),
    ("⎘ Copy", "⎘ コピー"),
    ("Clipboard history may keep a copy", "クリップボードの履歴に残ることがあります"),
    ("I've saved it", "保存しました"),
    // ---- 端末の削除 ----
    ("Remove this device?", "この端末を削除しますか？"),
    ("It will be signed out and can no longer read new messages.", "その端末はサインアウトされ、新しいメッセージを読めなくなります。"),
    ("Your server needs your account password.", "サーバーがアカウントのパスワードを求めています。"),
    ("Account password (if your server asks)", "アカウントのパスワード（サーバーが求める場合）"),
    // ---- ログイン関連の通知 ----
    (
        "This server doesn't support signing in through the browser. Sign in with your password below. To create an account, use your server's website.",
        "このサーバーはブラウザでのサインインに対応していません。下のパスワードでサインインしてください。アカウントの作成はサーバーのウェブサイトで行ってください。",
    ),
    // ---- メッセージの削除 ----
    ("Delete message?", "メッセージを削除しますか？"),
    ("It will be removed for everyone in the room. This can't be undone.", "ルームの全員から見えなくなります。元に戻せません。"),
    // ---- 入力欄・コマンド ----
    ("Select a room first", "先にルームを選んでください"),
    ("Unknown or incomplete command: /{}  (type /help)", "不明または不完全なコマンド：/{}（/help で一覧）"),
    // ---- コマンドパレット ----
    ("◆ Home (all rooms)", "◆ ホーム（すべてのルーム）"),
    ("👤 Switch to {}", "👤 {} に切り替え"),
    ("Send image / video / file…", "画像・動画・ファイルを送る…"),
    ("Join a room…", "ルームに参加…"),
    ("Leave current room", "今のルームから退出"),
    ("Security alerts ({})", "セキュリティ通知（{}）"),
    ("Turn low-metadata mode on", "低メタデータモードをオンにする"),
    ("Turn low-metadata mode off", "低メタデータモードをオフにする"),
    ("Help: commands and shortcuts", "ヘルプ：コマンドとショートカット"),
    ("Restore key backup…", "鍵のバックアップを復元…"),
    ("Lock now", "今すぐロック"),
    ("Add another account…", "別のアカウントを追加…"),
    ("Manage my devices…", "自分の端末を管理…"),
    ("Create a space…", "スペースを作成…"),
    ("Create a room…", "ルームを作成…"),
    ("Log out", "ログアウト"),
    ("Sending request…", "リクエストを送信中…"),
    ("Set a startup passphrase in Settings → Security to use locking", "ロックを使うには 設定 → セキュリティ で起動パスフレーズを設定してください"),
    ("Command palette", "コマンドパレット"),
    ("Type a room or action…  (↑↓ Enter, Esc)", "ルーム名や操作を入力…（↑↓ Enter、Esc）"),
    ("No matches", "見つかりません"),
    // ---- セキュリティ通知 ----
    ("Security alerts", "セキュリティ通知"),
    (
        "No alerts. You will be notified here when a contact (or your own account) gets a new device or a changed identity.",
        "通知はありません。相手（または自分のアカウント）に新しい端末が加わったり、身元が変わったりすると、ここに通知します。",
    ),
    ("Block device", "端末をブロック"),
    ("This device will no longer receive room keys from you", "この端末にはあなたから部屋の鍵が渡らなくなります"),
    ("Accept new identity", "新しい身元を承認"),
    ("Clear all", "すべて消去"),
    // ---- 設定：タブ ----
    ("🎨  Appearance", "🎨  外観"),
    ("👁  Privacy", "👁  プライバシー"),
    ("🔐  Security", "🔐  セキュリティ"),
    ("💻  Devices", "💻  端末"),
    ("🌐  Network", "🌐  ネットワーク"),
    ("😀  Emoji", "😀  絵文字"),
    // ---- 設定：外観 ----
    ("Theme", "テーマ"),
    ("System", "システム"),
    ("Dark", "ダーク"),
    ("Light", "ライト"),
    ("Language", "言語"),
    ("Language of the app's menus and messages.", "メニューやメッセージの表示言語。"),
    ("Transparency", "透過"),
    ("Background opacity", "背景の不透明度"),
    (
        "Like a terminal emulator: only the background becomes see-through; text stays sharp.",
        "ターミナルのように背景だけを透かします。文字はくっきりしたままです。",
    ),
    ("Current: {}%  ·  needs a desktop that supports transparent windows", "現在：{}%  ·  透過ウィンドウに対応したデスクトップが必要です"),
    // ---- 設定：プライバシー ----
    ("Reduce what the server can learn", "サーバーに知られる情報を減らす"),
    ("Hides activity patterns and identifying details.", "活動のパターンや個人を特定できる情報を隠します。"),
    ("Presence is always “offline” (after restart)", "在席状態を常に「オフライン」にする（再起動後）"),
    ("Generic device name and user agent", "端末名と User-Agent を汎用のものにする"),
    ("Original file names are not sent (image.jpg, video.mp4 …)", "元のファイル名を送らない（image.jpg、video.mp4 …）"),
    ("Messages are sent after a random 0.5–4 s delay", "メッセージを 0.5〜4 秒ランダムに遅らせて送る"),
    ("Always on", "常に有効"),
    ("Read receipts and typing notifications are never sent", "既読通知と入力中通知は送らない"),
    ("Location and camera data (EXIF) are removed from images", "画像から位置情報やカメラ情報（EXIF）を除去する"),
    ("Opened media is deleted when you quit", "開いたメディアは終了時に削除する"),
    // ---- 設定：セキュリティ ----
    ("Key backup", "鍵のバックアップ"),
    (
        "Messages sent before this device logged in can only be read with keys from your key backup. Enter the recovery key (or security phrase) you saved when you set up backup in Element or another client.",
        "この端末でログインする前のメッセージは、鍵のバックアップにある鍵でしか読めません。Element などでバックアップを設定したときに保存した回復キー（またはセキュリティフレーズ）を入力してください。",
    ),
    ("✔ {}", "✔ {}"),
    ("No key backup was found on the server.", "サーバーに鍵のバックアップが見つかりません。"),
    (
        "Turn on key backup so you don't lose access to your messages if this device is lost. You'll get a recovery key to keep somewhere safe.",
        "この端末をなくしてもメッセージを読めるよう、鍵のバックアップを有効にしてください。回復キーが発行されるので、安全な場所に保管してください。",
    ),
    ("Setting up…", "設定中…"),
    ("Set up key backup", "鍵のバックアップを設定"),
    ("EsT1 xxxx xxxx …  or security phrase", "EsT1 xxxx xxxx …  またはセキュリティフレーズ"),
    ("Restoring…", "復元中…"),
    ("Restore", "復元"),
    ("Import from a key file instead", "代わりに鍵ファイルから読み込む"),
    ("Element: Settings → Security & Privacy → Export E2E room keys", "Element：設定 → セキュリティとプライバシー → E2E ルームキーをエクスポート"),
    ("File passphrase", "ファイルのパスフレーズ"),
    ("Choose file…", "ファイルを選ぶ…"),
    ("Startup passphrase", "起動パスフレーズ"),
    ("🔐 A passphrase is required to start the app", "🔐 起動時にパスフレーズが必要です"),
    (
        "The key is stored in the system keyring, so the app starts without a passphrase.",
        "鍵はシステムのキーリングに保存されているので、パスフレーズなしで起動します。",
    ),
    ("New passphrase", "新しいパスフレーズ"),
    ("Change passphrase", "パスフレーズを変更"),
    ("Set passphrase", "パスフレーズを設定"),
    ("Remove (use system keyring)", "解除（システムのキーリングを使う）"),
    ("Auto-lock", "自動ロック"),
    ("Lock after inactivity", "操作がないときにロック"),
    (
        "Hides everything and asks for your passphrase again. Messages shown on screen are cleared from memory.",
        "画面を隠し、もう一度パスフレーズを求めます。表示していたメッセージはメモリから消去します。",
    ),
    ("🔒 Lock now   (Ctrl+L)", "🔒 今すぐロック   (Ctrl+L)"),
    ("Set a startup passphrase above to use locking.", "ロックを使うには、上で起動パスフレーズを設定してください。"),
    ("Duress passphrase", "偽パスフレーズ"),
    (
        "If someone forces you to unlock the app, type this instead of your real passphrase. All local data is silently destroyed and an empty account is shown. Your account on the server is not affected.",
        "誰かにロック解除を強要されたら、本物の代わりにこれを入力します。ローカルのデータは気づかれずに消去され、空のアカウントが表示されます。サーバー上のアカウントには影響しません。",
    ),
    ("Set a startup passphrase first.", "先に起動パスフレーズを設定してください。"),
    ("✔ Duress passphrase is set", "✔ 偽パスフレーズは設定済みです"),
    (
        "Set it again to also sign this device out on the server when it is used.",
        "使われたときにサーバー側でもこの端末をログアウトさせるには、もう一度設定してください。",
    ),
    ("When used, this device is also signed out on the server.", "使われると、この端末はサーバー側でもログアウトされます。"),
    ("Set duress passphrase", "偽パスフレーズを設定"),
    // ---- 設定：端末 ----
    ("Your devices", "あなたの端末"),
    ("Everything signed in to your account. Remove any you don't recognise.", "アカウントにサインインしている端末です。心当たりのないものは削除してください。"),
    ("Refresh", "更新"),
    ("This device", "この端末"),
    ("  ·  last seen {}", "  ·  最終利用 {}"),
    ("✔ Verified", "✔ 検証済み"),
    ("⚠ Not verified", "⚠ 未検証"),
    // ---- 設定：ネットワーク ----
    ("Connection", "接続"),
    ("🛡 Post-quantum protected", "🛡 耐量子暗号で保護"),
    ("Key exchange: {} (X25519 + ML-KEM-768 hybrid)", "鍵交換：{}（X25519 + ML-KEM-768 ハイブリッド）"),
    ("⚠ Classical key exchange only", "⚠ 従来の鍵交換のみ"),
    ("Key exchange: {}. The server does not support post-quantum TLS.", "鍵交換：{}。サーバーが耐量子 TLS に対応していません。"),
    ("Could not check the connection", "接続を確認できませんでした"),
    ("Sync", "同期"),
    ("Fast startup: the server sends only what the room list needs.", "高速起動：サーバーはルーム一覧に必要な分だけを送ります。"),
    ("Post-quantum TLS", "耐量子 TLS"),
    ("Require post-quantum TLS", "耐量子 TLS を必須にする"),
    (
        "Refuse servers that don't support X25519MLKEM768. Applies after restart.",
        "X25519MLKEM768 に対応していないサーバーには接続しません。再起動後に有効になります。",
    ),
    // ---- 作成ダイアログ ----
    ("No rooms to add", "追加できるルームがありません"),
    ("Create a space", "スペースを作成"),
    ("Create a room", "ルームを作成"),
    ("Add rooms to space", "スペースにルームを追加"),
    ("A space groups rooms together, like a folder or a community.", "スペースはフォルダーやコミュニティのようにルームをまとめます。"),
    ("Who can join", "参加できる人"),
    ("Invite only", "招待のみ"),
    ("Anyone with the link", "リンクを知っている全員"),
    ("Rooms to put in this space", "このスペースに入れるルーム"),
    ("Create space", "スペースを作成"),
    ("End-to-end encryption (cannot be turned off later)", "エンドツーエンド暗号化（あとから無効にはできません）"),
    ("Add to space \"{}\"", "スペース「{}」に追加"),
    ("Create room", "ルームを作成"),
    // ---- ログイン画面 ----
    ("Secure, end-to-end encrypted chat on Matrix", "Matrix で、エンドツーエンド暗号化された安全なチャット"),
    ("Add another account", "別のアカウントを追加"),
    ("← Back", "← 戻る"),
    ("Homeserver", "ホームサーバー"),
    ("matrix.org is the largest public server. You can use any server.", "matrix.org は最大の公開サーバーです。どのサーバーでも使えます。"),
    ("Local passphrase", "ローカルのパスフレーズ"),
    (
        "No system keyring was found, so data on this computer is encrypted with a passphrase you enter every time you start the app. It cannot be recovered.",
        "システムのキーリングが見つからないため、このコンピューター上のデータは起動のたびに入力するパスフレーズで暗号化します。忘れると復元できません。",
    ),
    ("Passphrase (8+ characters)", "パスフレーズ（8 文字以上）"),
    ("Repeat passphrase", "パスフレーズをもう一度"),
    ("Create account", "アカウントを作成"),
    ("Sign in", "サインイン"),
    ("You'll continue on your server's page in your web browser.", "この先はウェブブラウザでサーバーのページに進みます。"),
    ("Sign in with a password instead (older servers)", "代わりにパスワードでサインイン（古いサーバー向け）"),
    ("🔐 Data on this computer is encrypted with a key kept in your system keyring.", "🔐 このコンピューター上のデータは、システムのキーリングにある鍵で暗号化されます。"),
    ("Error: the local passphrase must be at least 8 characters", "エラー：ローカルのパスフレーズは 8 文字以上にしてください"),
    ("Contacting the server…", "サーバーに接続しています…"),
    ("Continue in your browser", "ブラウザで続けてください"),
    ("Waiting for you to finish on your server's page…", "サーバーのページでの操作が終わるのを待っています…"),
    ("When you're done, the browser sends you back here automatically.", "終わるとブラウザから自動でここに戻ります。"),
    ("Open the page again", "ページをもう一度開く"),
    ("Copy link", "リンクをコピー"),
    ("Sign in with password", "パスワードでサインイン"),
    ("Username or @user:server", "ユーザー名または @user:server"),
    ("Password", "パスワード"),
    ("Signing in…", "サインインしています…"),
    ("← Back to browser sign-in", "← ブラウザでのサインインに戻る"),
    ("Enter the local passphrase for {}", "{} のローカルのパスフレーズを入力してください"),
    ("Unlocking…", "解除しています…"),
    ("Forgot the passphrase?", "パスフレーズを忘れた場合"),
    (
        "The local data cannot be decrypted without it. You can delete it and log in again as a new device (you will need to verify again).",
        "パスフレーズがないとローカルのデータは復号できません。データを削除して、新しい端末としてログインし直せます（検証もやり直しになります）。",
    ),
    ("Delete local data and log in again", "ローカルのデータを削除してログインし直す"),
    // ---- 上部バー ----
    ("Accounts", "アカウント"),
    ("➕  Add another account…", "➕  別のアカウントを追加…"),
    ("Log out of {}", "{} からログアウト"),
    ("✔ Verified device", "✔ 検証済みの端末"),
    ("⚠ Unverified device", "⚠ 未検証の端末"),
    (
        "Other people's devices may not share room keys with this one until you verify it",
        "検証するまで、相手の端末はこの端末に部屋の鍵を渡さないことがあります",
    ),
    ("Post-quantum hybrid key exchange: {}", "耐量子ハイブリッド鍵交換：{}"),
    ("⚠ Classical TLS", "⚠ 従来の TLS"),
    ("Key exchange: {}. The server does not offer post-quantum TLS.", "鍵交換：{}。サーバーは耐量子 TLS を提供していません。"),
    ("👁 Low-metadata", "👁 低メタデータ"),
    ("Low-metadata mode is on", "低メタデータモードがオンです"),
    ("🔔 Alerts", "🔔 通知"),
    ("🔔 Alerts ({})", "🔔 通知（{}）"),
    ("⚙ Settings", "⚙ 設定"),
    ("Settings (Ctrl+,)", "設定（Ctrl+,）"),
    ("Command palette (Ctrl+K)", "コマンドパレット（Ctrl+K）"),
    // ---- ルーム一覧 ----
    ("All rooms", "すべてのルーム"),
    ("Rooms", "ルーム"),
    ("Add rooms…", "ルームを追加…"),
    ("Leave space", "スペースから退出"),
    ("Add existing rooms to this space…", "既存のルームをこのスペースに追加…"),
    ("Remove from this space", "このスペースから外す"),
    ("Leave room", "ルームから退出"),
    ("This space has no rooms yet. Use ＋ to add some.", "このスペースにはまだルームがありません。＋ から追加できます。"),
    ("No rooms", "ルームがありません"),
    ("Select a room before dropping files", "ファイルをドロップする前にルームを選んでください"),
    // ---- 入力欄 ----
    ("↩ Replying to {}", "↩ {} に返信"),
    ("✏ Editing message", "✏ メッセージを編集中"),
    ("Enter to save · Esc to cancel", "Enter で保存 · Esc で取り消し"),
    ("Cancel (Esc)", "取り消し（Esc）"),
    ("Send image / video / file (or drop files onto the window)", "画像・動画・ファイルを送る（ウィンドウへのドロップでも可）"),
    ("Message…   Enter to send · Shift+Enter for a new line · /help", "メッセージ…   Enter で送信 · Shift+Enter で改行 · /help"),
    // ---- タイムライン ----
    ("No rooms yet. Use /join #room:server to join one.", "ルームがまだありません。/join #room:server で参加できます。"),
    ("Select a room  (Ctrl+K to search, Alt+↑↓ to switch)", "ルームを選んでください（Ctrl+K で検索、Alt+↑↓ で切り替え）"),
    ("🔒 End-to-end encrypted", "🔒 エンドツーエンド暗号化"),
    ("🔓 Not encrypted — the server can read this room", "🔓 暗号化なし — サーバーがこのルームを読めます"),
    (
        "🔑 {} message(s) here can't be decrypted on this device. Restore your key backup to read them.",
        "🔑 このルームの {} 件のメッセージはこの端末で復号できません。鍵のバックアップを復元すると読めます。",
    ),
    ("Restore…", "復元…"),
    ("Load more", "さらに読み込む"),
    ("Reply", "返信"),
    ("Original message not loaded", "元のメッセージは読み込まれていません"),
    ("Drop to send", "ドロップして送信"),
    // ---- 検証 ----
    ("Device verification", "端末の検証"),
    ("Verification request from {}", "{} から検証のリクエスト"),
    ("Confirm that the same emoji appear in the same order on the other device", "相手の端末に同じ絵文字が同じ順で表示されているか確認してください"),
    ("They match", "一致する"),
    ("They don't match", "一致しない"),
    ("✔ Verification complete", "✔ 検証が完了しました"),
    ("Verification cancelled: {}", "検証は取り消されました：{}"),
    // ---- メッセージ ----
    ("Encrypted, from a verified sender", "暗号化済み・検証済みの送信者から"),
    ("Encrypted. You have not verified this sender's identity", "暗号化済み。この送信者の身元はまだ検証していません"),
    ("This message was not encrypted", "このメッセージは暗号化されていません"),
    ("↩  Reply", "↩  返信"),
    ("⎘  Copy text", "⎘  テキストをコピー"),
    ("✏  Edit", "✏  編集"),
    ("🗑  Delete", "🗑  削除"),
    ("(edited)", "（編集済み）"),
    ("🗑 Message deleted", "🗑 削除されたメッセージ"),
    ("Click to open", "クリックで開く"),
    ("(preview unavailable)", "（プレビューなし）"),
    ("🔒 Unable to decrypt message", "🔒 メッセージを復号できません"),
    ("🛡 Hidden: sent from a device its owner hasn't verified", "🛡 非表示：持ち主が検証していない端末から送信されました"),
    ("The sender's identity changed since you verified them", "検証したあとに送信者の身元が変わりました"),
    ("Sent from a device its owner has not verified", "持ち主が検証していない端末から送信されました"),
    ("Sent from an unknown or deleted device", "不明な、または削除された端末から送信されました"),
    ("[Verification request]", "［検証のリクエスト］"),
    // ---- 絵文字・リアクション（MSC2545） ----
    ("😀  React", "😀  リアクション"),
    ("React", "リアクション"),
    ("Emoji", "絵文字"),
    ("Stickers", "ステッカー"),
    ("Search emoji…", "絵文字を検索…"),
    ("Insert emoji or sticker", "絵文字・ステッカーを入れる"),
    ("No emoji packs yet. Add your own in Settings → Emoji.", "絵文字パックはまだありません。設定 → 絵文字 で追加できます。"),
    ("My emoji", "自分の絵文字"),
    ("Your emoji pack", "あなたの絵文字パック"),
    (
        "Custom emoji and stickers (MSC2545 image packs). Your pack is stored in your account and works in every room. Emoji images are uploaded unencrypted, like avatars.",
        "カスタム絵文字とステッカー（MSC2545 イメージパック）。パックはアカウントに保存され、どのルームでも使えます。絵文字の画像はアバターと同じく暗号化されずにアップロードされます。",
    ),
    ("Shortcode", "ショートコード"),
    ("Use as", "用途"),
    ("Emoji and sticker", "絵文字とステッカー"),
    ("Sticker only", "ステッカーのみ"),
    ("Emoji only", "絵文字のみ"),
    ("Add image…", "画像を追加…"),
    ("Your pack is empty.", "パックは空です。"),
    ("Packs in this room", "このルームのパック"),
    ("No packs in the current room.", "今のルームにはパックがありません。"),
    ("Enable in all rooms", "すべてのルームで使う"),
    ("Reload", "再読み込み"),
    ("Shortcodes may use letters, digits, - and _", "ショートコードに使えるのは英数字と - _ です"),
    ("Type :shortcode: in a message to send a custom emoji", "メッセージに :shortcode: と書くとカスタム絵文字になります"),
    ("Sticker", "ステッカー"),
    ("Reacted by {}", "{} がリアクション"),
    ("You", "あなた"),
    // ---- 起動画面・言語 ----
    ("English", "English"),
    ("日本語", "日本語"),
    // ---- バックエンドの通知 ----
    ("Refusing to connect over unencrypted {}://. Use https://", "暗号化されていない {}:// には接続しません。https:// を使ってください"),
    ("Passphrase must be at least 8 characters", "パスフレーズは 8 文字以上にしてください"),
    ("Unknown account", "不明なアカウントです"),
    ("Error: could not open {}: {}", "エラー：{} を開けませんでした：{}"),
    ("Failed to restore session: {}", "セッションを復元できませんでした：{}"),
    ("Failed to get session", "セッションを取得できませんでした"),
    ("Sign-in was cancelled or timed out", "サインインが取り消されたか、時間切れになりました"),
    ("No saved account", "保存されたアカウントがありません"),
    ("Storage was upgraded. Please set your duress passphrase again.", "保存形式を更新しました。偽パスフレーズをもう一度設定してください。"),
    ("For security, ginZO can only save files into Downloads, Documents, Pictures, Videos, Music or Desktop.", "安全のため、ginZO が保存できるのはダウンロード・ドキュメント・ピクチャ・ビデオ・ミュージック・デスクトップのフォルダーだけです。"),
    ("Not kept in clipboard history. Cleared after {} seconds", "クリップボード履歴には残しません。{} 秒後に消去します"),
    ("Recovery key copied. The clipboard will be cleared in {} seconds", "回復キーをコピーしました。{} 秒後にクリップボードを消去します"),
    ("Lock with the screen", "画面ロックと一緒にロック"),
    ("Also lock ginZO when your computer's screen locks or it goes to sleep.", "パソコンの画面がロックされたときや、スリープに入るときに ginZO もロックします。"),
    ("Error: this link can't be opened", "エラー：このリンクは開けません"),
    ("Open this link?", "このリンクを開きますか？"),
    ("This link goes to:", "このリンクの行き先："),
    ("(shown in the message as {})", "（メッセージ上の表示は {}）"),
    ("⚠ This address uses international characters, which can imitate other sites. Check it carefully.", "⚠ このアドレスには国際化文字が使われています。似た文字で別のサイトに見せかけている場合があるので、よく確認してください。"),
    ("⚠ This link is not encrypted (http).", "⚠ このリンクは暗号化されていません（http）。"),
    ("Please set your duress passphrase again to upgrade its protection.", "偽パスフレーズの保護を強化するため、もう一度設定してください。"),
    ("Error: a key backup already exists. Restore it with your recovery key instead.", "エラー：鍵のバックアップはすでにあります。回復キーで復元してください。"),
    ("Setting up key backup…", "鍵のバックアップを設定しています…"),
    ("Error: could not set up key backup: {}", "エラー：鍵のバックアップを設定できませんでした：{}"),
    (
        "Local data deleted. The old session stays listed on the server until you remove it from another client.",
        "ローカルのデータを削除しました。古いセッションは、別のクライアントで削除するまでサーバーの一覧に残ります。",
    ),
    ("could not build the reply: {}", "返信を作れませんでした：{}"),
    ("could not edit: {}", "編集できませんでした：{}"),
    ("could not edit this message", "このメッセージは編集できません"),
    ("Not a room address: {} (use #alias:server or !id:server)", "ルームのアドレスではありません：{}（#alias:server か !id:server の形式）"),
    ("Joined {}", "{} に参加しました"),
    ("Left the room", "ルームから退出しました"),
    ("Creating space {}…", "スペース {} を作成しています…"),
    ("Created space {}", "スペース {} を作成しました"),
    ("Created space {}, but {} room(s) could not be added", "スペース {} を作成しましたが、{} 件のルームを追加できませんでした"),
    ("Created room {}", "ルーム {} を作成しました"),
    ("Added {} room(s) to the space", "{} 件のルームをスペースに追加しました"),
    ("Unknown space", "不明なスペースです"),
    ("Removed from the space", "スペースから外しました"),
    ("Error: could not restore the key backup: {}", "エラー：鍵のバックアップを復元できませんでした：{}"),
    ("Import room keys", "ルームの鍵を読み込む"),
    ("Importing keys…", "鍵を読み込んでいます…"),
    ("Imported {} of {} keys. Older messages are being decrypted.", "{1} 個中 {0} 個の鍵を読み込みました。過去のメッセージを復号しています。"),
    ("Error: could not import the key file ({}). Check the file and its passphrase.", "エラー：鍵ファイルを読み込めませんでした（{}）。ファイルとパスフレーズを確認してください。"),
    ("Settings saved. Network changes apply after restart.", "設定を保存しました。ネットワークの変更は再起動後に有効になります。"),
    ("This is your duress passphrase; choose a different one", "それは偽パスフレーズです。別のものを選んでください"),
    ("Startup passphrase set", "起動パスフレーズを設定しました"),
    ("No system keyring available; the passphrase cannot be removed", "システムのキーリングがないため、パスフレーズは解除できません"),
    ("Startup passphrase removed; using the system keyring", "起動パスフレーズを解除しました。システムのキーリングを使います"),
    ("Set a startup passphrase first", "先に起動パスフレーズを設定してください"),
    ("The duress passphrase must differ from your real passphrase", "偽パスフレーズは本物のパスフレーズと別にしてください"),
    ("Duress passphrase set", "偽パスフレーズを設定しました"),
    ("Duress passphrase removed", "偽パスフレーズを解除しました"),
    ("Unknown device", "不明な端末です"),
    ("Blocked device {} of {}: it will not receive room keys", "{1} の端末 {0} をブロックしました。部屋の鍵は渡りません"),
    ("Accepted the new identity of {}", "{} の新しい身元を承認しました"),
    ("Send files", "ファイルを送る"),
    ("Cross-signing is not set up. Set it up in another client (e.g. Element) first", "クロス署名が未設定です。先に別のクライアント（Element など）で設定してください"),
    ("Accept the verification request on your other device", "別の端末で検証のリクエストを承認してください"),
    ("Waiting for the other device to start…", "相手の端末が始めるのを待っています…"),
    ("Waiting for the other device to confirm…", "相手の端末の確認を待っています…"),
    ("Error: this session has ended on the server. Log out and sign in again.", "エラー：このセッションはサーバー側で終了しています。ログアウトしてサインインし直してください。"),
    (
        "Can't send: this device is not verified yet. Click \"Verify this device\" and confirm on your other device.",
        "送信できません：この端末はまだ検証されていません。「この端末を検証」を押し、別の端末で確認してください。",
    ),
    ("Can't send: a verified user has a device they haven't verified. Check Alerts.", "送信できません：検証済みの相手に、本人が検証していない端末があります。通知を確認してください。"),
    ("Can't send: a verified user's identity changed. Check Alerts and accept or re-verify.", "送信できません：検証済みの相手の身元が変わりました。通知を確認し、承認するか検証し直してください。"),
    ("Restored — this device has the backup key", "復元済み — この端末はバックアップの鍵を持っています"),
    ("Partly set up", "一部だけ設定済み"),
    ("Not set up on this account", "このアカウントでは未設定"),
    ("Not restored on this device", "この端末では未復元"),
    ("Unlocking key backup…", "鍵のバックアップを開いています…"),
    ("{}. Check the recovery key or security phrase", "{}。回復キーかセキュリティフレーズを確認してください"),
    (
        "Secrets restored, but there is no key backup on the server, so older messages can't be recovered.",
        "秘密情報は復元しましたが、サーバーに鍵のバックアップがないため、過去のメッセージは復元できません。",
    ),
    ("Downloading keys… room {}/{}", "鍵をダウンロードしています… ルーム {}/{}"),
    ("Key backup restored. Older messages are being decrypted.", "鍵のバックアップを復元しました。過去のメッセージを復号しています。"),
    ("Key backup restored ({} room(s) failed). Older messages are being decrypted.", "鍵のバックアップを復元しました（{} 件のルームで失敗）。過去のメッセージを復号しています。"),
    ("This is the device you are using. Use Log out instead.", "これは使用中の端末です。ログアウトを使ってください。"),
    ("Removed device {}", "端末 {} を削除しました"),
    (
        "Your server only allows removing devices on its account page. It was opened in your browser.",
        "このサーバーでは、端末の削除はアカウントのページでしかできません。ブラウザで開きました。",
    ),
    ("could not remove the device: {}", "端末を削除できませんでした：{}"),
    ("wrong password", "パスワードが違います"),
    (
        "A new device signed in to YOUR account: \"{}\" ({}). If this was not you, change your password and block it now.",
        "あなたのアカウントに新しい端末がサインインしました：「{}」（{}）。心当たりがなければ、すぐにパスワードを変更し、端末をブロックしてください。",
    ),
    ("{} has a new device: \"{}\" ({})", "{} に新しい端末：「{}」（{}）"),
    (
        "{} was verified, but their identity has changed. Their account may be compromised; verify them again.",
        "{} は検証済みでしたが、身元が変わりました。アカウントが乗っ取られた可能性があります。もう一度検証してください。",
    ),
    (
        "Your own cryptographic identity was reset. If you did not do this, your account may be compromised.",
        "あなた自身の暗号の身元がリセットされました。心当たりがなければ、アカウントが乗っ取られた可能性があります。",
    ),
    ("{} reset their encryption identity", "{} が暗号の身元をリセットしました"),
    (
        "could not read the key from the system keyring ({}). Unlock your keyring and restart, or log in again",
        "システムのキーリングから鍵を読めませんでした（{}）。キーリングのロックを解除して再起動するか、ログインし直してください",
    ),
    ("Local storage is now encrypted. Please log in again and re-verify this device.", "ローカルの保存データを暗号化しました。ログインし直し、この端末を検証し直してください。"),
    ("Sliding sync unavailable ({}); using classic sync", "Sliding Sync が使えません（{}）。従来の同期を使います"),
    ("Failed to send {}: {}", "{} を送信できませんでした：{}"),
    ("folders cannot be sent", "フォルダーは送れません"),
    (" (metadata NOT removed: unsupported format)", "（未対応の形式のため、メタデータは除去していません）"),
    ("could not remove metadata: {}", "メタデータを除去できませんでした：{}"),
    ("Uploading {} ({})…", "{} をアップロードしています（{}）…"),
    ("Sent {}{}", "{} を送信しました{}"),
    ("Downloading {}…", "{} をダウンロードしています…"),
    (
        "{} is not an image, video or audio file, so it was not opened. Use Save… if you trust it",
        "{} は画像・動画・音声ではないので開きませんでした。信頼できるなら「保存…」を使ってください",
    ),
    ("Opened {}", "{} を開きました"),
    ("Save file", "ファイルを保存"),
    ("Saved to {}", "{} に保存しました"),
    ("Choose an image", "画像を選ぶ"),
    ("Error: the image is too large (max 5 MB)", "エラー：画像が大きすぎます（最大 5 MB）"),
    ("Added :{}:", ":{}: を追加しました"),
    ("Removed :{}:", ":{}: を削除しました"),
    ("Uploading emoji…", "絵文字をアップロードしています…"),
    ("Error: :{}: already exists", "エラー：:{}: はすでにあります"),
    ("Error: not a supported image (PNG, JPEG, GIF or WebP)", "エラー：対応していない画像です（PNG、JPEG、GIF、WebP）"),
    // 通知・未読・プロフィール
    ("Encrypted message", "暗号化されたメッセージ"),
    ("Sent a file", "ファイルを送信しました"),
    ("New message", "新着メッセージ"),
    ("Choose a profile picture", "プロフィール画像を選択"),
    ("Images", "画像"),
    ("The image is too large (max 10 MB)", "画像が大きすぎます（最大 10 MB）"),
    ("This file is not a supported image", "対応していない画像です"),
    ("Uploading profile picture…", "プロフィール画像をアップロード中…"),
    ("Profile picture updated", "プロフィール画像を変更しました"),
    ("Profile picture removed", "プロフィール画像を削除しました"),
    ("Display name updated", "表示名を変更しました"),
    ("Enter a valid email address", "正しいメールアドレスを入力してください"),
    ("Enter a country code (like JP) and a phone number", "国コード（JP など）と電話番号を入力してください"),
    ("This server can't check phone numbers by SMS code", "このサーバーは SMS のコードで電話番号を確認できません"),
    ("No phone number is waiting for a code", "コードを待っている電話番号がありません"),
    ("The code was not accepted", "コードが受け付けられませんでした"),
    ("Nothing is waiting to be confirmed", "確認待ちのものがありません"),
    ("Not confirmed yet. Open the link in the email first.", "まだ確認されていません。先にメールのリンクを開いてください。"),
    ("Removed {}", "{} を削除しました"),
    ("Added to your account", "アカウントに追加しました"),
    ("👤  Account", "👤  アカウント"),
    ("🔔  Notifications", "🔔  通知"),
    ("Desktop notifications", "デスクトップ通知"),
    ("Notify me about new messages", "新着メッセージを通知する"),
    ("While the app is running, show a notification for messages in rooms you aren't looking at. Rooms muted in another client stay silent.", "アプリの起動中、見ていないルームにメッセージが届いたら通知します。他のクライアントでミュートしたルームは通知しません。"),
    ("Show message content", "メッセージの内容を表示する"),
    ("Show the room, the sender and the text. When off, or while the app is locked, notifications only say “New message”.", "ルーム名・送信者・本文を表示します。オフのときやロック中は「新着メッセージ」とだけ表示します。"),
    ("Unread messages", "未読メッセージ"),
    ("The number next to a room counts messages you haven't opened yet. What you have read is remembered only on this device, so it is never sent to the server.", "ルーム名の横の数字は、まだ開いていないメッセージの数です。どこまで読んだかはこの端末にだけ記録し、サーバーには送りません。"),
    ("Profile", "プロフィール"),
    ("Change picture…", "画像を変更…"),
    ("Remove picture", "画像を削除"),
    ("Location and camera data are removed from the picture before it is uploaded. Everyone in your rooms can see it.", "位置情報やカメラの情報は、アップロード前に画像から取り除きます。画像は同じルームの全員に見えます。"),
    ("Display name", "表示名"),
    ("Save", "保存"),
    ("Email addresses and phone numbers", "メールアドレスと電話番号"),
    ("Used to reset your password and, if you allow it, to let people find you. Other people can't see them.", "パスワードの再設定や、許可した場合に他の人があなたを見つけるのに使います。他の人には表示されません。"),
    ("None added", "登録されていません"),
    ("Your server manages these on its account page.", "このサーバーでは、アカウントページで管理します。"),
    ("Open account page", "アカウントページを開く"),
    ("We sent an email to {}. Open the link in it, then press Continue.", "{} にメールを送りました。メール内のリンクを開いてから「続ける」を押してください。"),
    ("Continue", "続ける"),
    ("We sent a code by SMS to {}. Enter it here.", "{} に SMS でコードを送りました。ここに入力してください。"),
    ("Confirm", "確認"),
    ("Enter your account password to finish.", "完了するにはアカウントのパスワードを入力してください。"),
    ("Add an email address", "メールアドレスを追加"),
    ("Add a phone number", "電話番号を追加"),
    ("Country code (2 letters)", "国コード（英字 2 文字）"),
    ("Many servers (including matrix.org) don't support phone numbers.", "電話番号に対応していないサーバーも多くあります（matrix.org など）。"),
    // 端末の指紋・鍵の書き出し
    ("Export room keys", "部屋の鍵を書き出す"),
    ("Exporting keys…", "鍵を書き出し中…"),
    ("Keys exported to {}", "鍵を {} に書き出しました"),
    ("Error: could not export keys: {}", "エラー：鍵を書き出せませんでした：{}"),
    ("Save the keys for your encrypted messages to a file protected by a passphrase. Import it in another app (or here later) to read your old messages without key backup.", "暗号化メッセージの鍵を、パスフレーズで保護したファイルに保存します。別のアプリ（または後でこのアプリ）で読み込むと、鍵のバックアップが無くても過去のメッセージを読めます。"),
    ("Use at least 8 characters", "8 文字以上にしてください"),
    ("The passphrases don't match", "パスフレーズが一致しません"),
    ("Export keys…", "鍵を書き出す…"),
    ("Anyone with the file and its passphrase can read your encrypted messages. Keep both safe.", "ファイルとパスフレーズの両方を持つ人は、あなたの暗号化メッセージを読めます。どちらも大切に保管してください。"),
    ("Encryption details of this device", "この端末の暗号化の情報"),
    ("To verify this device by hand, check that another device shows the same session key. These values are public; they are safe to share.", "この端末を手動で検証するときは、別の端末に同じセッションキーが表示されているか確認します。これらは公開情報なので、人に見せても問題ありません。"),
    ("Session ID", "セッション ID"),
    ("Session key", "セッションキー"),
    ("Unknown", "不明"),
    ("This server doesn't let apps change email addresses or phone numbers. Use your server's account page.", "このサーバーでは、アプリからメールアドレスや電話番号を変更できません。サーバーのアカウントページを使ってください。"),
    ("You can choose up to {} options", "選べるのは {} 個までです"),
    ("Ignore {}?", "{} を無視しますか？"),
    ("You won't see their messages or invites in any room. They are not told about it. You can stop ignoring them in Settings → Privacy.", "どのルームでも、この人のメッセージと招待が表示されなくなります。相手には知らされません。設定 → プライバシー でいつでも解除できます。"),
    ("Ignore", "無視する"),
    ("Create a poll…", "投票を作成…"),
    ("Messages", "メッセージ"),
    ("Format messages with Markdown", "Markdown で書式を付ける"),
    ("**bold**, *italic*, `code`, > quotes and lists. /plain sends one message exactly as typed.", "**太字**、*斜体*、`コード`、> 引用、箇条書きが使えます。/plain を付けると、その 1 通は入力どおりに送ります。"),
    ("Unsent drafts are kept only in memory and cleared when the app locks", "送っていない下書きはメモリにだけ置き、ロックすると消去"),
    ("Ignored users", "無視しているユーザー"),
    ("You don't see messages or invites from these people. To ignore someone, right-click one of their messages.", "この人たちのメッセージと招待は表示されません。誰かを無視するには、その人のメッセージを右クリックします。"),
    ("You aren't ignoring anyone.", "無視している人はいません。"),
    ("Stop ignoring", "無視をやめる"),
    ("Forward message", "メッセージを転送"),
    ("Create a poll", "投票を作成"),
    ("Search rooms…", "ルームを検索…"),
    ("⚠ That room is not encrypted: the server will be able to read the forwarded message.", "⚠ 転送先のルームは暗号化されていません。転送したメッセージをサーバーが読めます。"),
    ("Forward", "転送"),
    ("Question", "質問"),
    ("Options", "選択肢"),
    ("Option {}", "選択肢 {}"),
    ("➕ Add option", "➕ 選択肢を追加"),
    ("Create poll", "投票を作成"),
    ("Invites ({})", "招待（{}）"),
    ("Invited by {}", "{} からの招待"),
    ("Join", "参加する"),
    ("Poll type", "投票の種類"),
    ("Open poll", "公開投票"),
    ("Closed poll", "非公開投票"),
    ("Everyone can see the results while the poll is open", "締め切り前から全員が結果を見られます"),
    ("Results are shown only after the poll ends", "結果は締め切ったあとにだけ表示されます"),
    ("Decline and ignore {}", "断って {} を無視する"),
    ("Tab or Enter to choose · Esc to close", "Tab か Enter で選択 · Esc で閉じる"),
    ("📌 {} pinned message(s)", "📌 ピン留め {} 件"),
    ("Message not available", "メッセージを表示できません"),
    ("Unpin", "ピン留めを外す"),
    ("Scan this code with your other device (for example, Element on your phone).", "このコードを別の端末（スマートフォンの Element など）で読み取ってください。"),
    ("Compare emoji instead", "代わりに絵文字で確認する"),
    ("Your other device scanned the code.", "別の端末がコードを読み取りました。"),
    ("Confirm only if the other device says the code was read successfully.", "別の端末に「読み取れた」と表示されている場合だけ確定してください。"),
    ("Yes, it was read", "はい、読み取れた"),
    ("No", "いいえ"),
    ("↪  Forward…", "↪  転送…"),
    ("📌  Unpin", "📌  ピン留めを外す"),
    ("📌  Pin", "📌  ピン留め"),
    ("🚫  Ignore {}…", "🚫  {} を無視…"),
    ("🏁  End poll", "🏁  投票を締め切る"),
    ("Choose up to {}", "{} 個まで選べます"),
    ("Poll ended · {} vote(s)", "締め切り済み · {} 票"),
    ("{} vote(s)", "{} 票"),
    ("{} vote(s) · results will be shown when the poll ends", "{} 票 · 結果は締め切り後に表示"),
    ("Declined the invite and ignored {}", "招待を断り、{} を無視しました"),
    ("Declined the invite", "招待を断りました"),
    ("Error: could not load the members: {}", "エラー：メンバーを読み込めませんでした：{}"),
    ("Ignored {}", "{} を無視しました"),
    ("Stopped ignoring {}", "{} の無視をやめました"),
    ("Forwarded", "転送しました"),
    ("Pinned", "ピン留めしました"),
    ("Unpinned", "ピン留めを外しました"),
    ("A poll needs 2 to 20 options", "投票の選択肢は 2〜20 個にしてください"),
    ("Waiting for the other device…", "相手の端末を待っています…"),
    ("The other device can't compare emoji", "相手の端末は絵文字での確認に対応していません"),
    ("Finishing verification…", "検証を仕上げています…"),
    ("This message can't be forwarded", "このメッセージは転送できません"),
    ("Send without Markdown formatting", "Markdown の書式を付けずに送る"),
    ("Mention someone (Tab or Enter to pick)", "メンション（Tab か Enter で選ぶ）"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_and_reorder() {
        set_language(Language::English);
        assert_eq!(tf("Imported {} of {} keys. Older messages are being decrypted.", &[&3, &5]),
            "Imported 3 of 5 keys. Older messages are being decrypted.");
        set_language(Language::Japanese);
        assert!(tf("Imported {} of {} keys. Older messages are being decrypted.", &[&3, &5]).starts_with("5 個中 3 個"));
        assert_eq!(t("not in table"), "not in table");
        set_language(Language::English);
    }

    #[test]
    fn no_duplicate_keys() {
        let mut seen = std::collections::HashSet::new();
        for (k, _) in JA_TABLE {
            assert!(seen.insert(k), "duplicate key: {k}");
        }
    }
}
