# ginZO

English | [日本語](README.ja.md)

A privacy-focused desktop client for [Matrix](https://matrix.org), written in Rust with
[matrix-rust-sdk](https://github.com/matrix-org/matrix-rust-sdk) and [egui](https://github.com/emilk/egui).
Linux only for now. The interface is available in English and Japanese.

> [!WARNING]
> **ginZO is alpha software.** Expect bugs and breaking changes, including to local storage.
> Don't rely on it as your only Matrix client, and keep your recovery key somewhere safe.

<p>
  <img src="assets/icon.svg" alt="ginZO" width="15%">
  <img src="assets/themes/shiba-red-256.png" alt="Red" width="15%">
  <img src="assets/themes/shiba-blue-256.png" alt="Blue" width="15%">
  <img src="assets/themes/shiba-brown-256.png" alt="Brown" width="15%">
  <img src="assets/themes/shiba-green-256.png" alt="Green" width="15%">
  <img src="assets/themes/shiba-purple-256.png" alt="Purple" width="15%">
</p>

## Screenshots

<p>
  <img src="assets/screenshots/login.png" alt="Sign-in" width="49%">
  <img src="assets/screenshots/chat.png" alt="Chat" width="49%">
</p>
<p>
  <img src="assets/screenshots/search-red-light.png" alt="Message search (Red, light)" width="49%">
  <img src="assets/screenshots/room-settings-green.png" alt="Room settings (Green, dark)" width="49%">
</p>

## Features

- **End-to-end encryption** with device verification (QR code or emoji), key backup and recovery keys.
  New accounts get their signing keys automatically; existing keys are never replaced
- **Invisible Cryptography (MSC4153)**: messages from devices their owner hasn't verified are hidden,
  and room keys are only shared with cross-signed devices
- **Sign in with OAuth 2.0** (next-gen Matrix auth) or a password on older servers; **multiple accounts**
- **Simplified Sliding Sync (MSC4186)** for fast startup, with classic `/sync` as a fallback
- **Post-quantum TLS**: X25519MLKEM768 hybrid key exchange is preferred and can be required
- **Encrypted local storage**: keys, messages and media cache are encrypted; the key lives in the system keyring
  or behind a startup passphrase, with auto-lock (also when the screen locks or the computer goes to sleep)
- **Hardened process**: the startup passphrase is stretched with Argon2id (64 MiB); core dumps and
  `ptrace` are disabled; a **Landlock sandbox** limits writes to ginZO's own data, caches, `/tmp` and your
  Downloads/Documents/Pictures/Videos/Music/Desktop folders, and blocks running programs outside `/usr`
- **Duress passphrase**: unlocking with it silently wipes local data and signs the device out on the server
- **Low-metadata mode**: always offline presence, generic device name and user agent,
  no original file names, randomized send delay
- Images, video and files (EXIF/XMP removed before sending), replies, edits, deletion
- Formatted messages are displayed with their formatting (headings, bold, quotes, lists, code; external images are never loaded)
- **Markdown** formatting (`**bold**`, `` `code` ``, quotes, lists; raw HTML is never sent as markup) and **@mentions** with completion from the room's members
- **Invites**: join or decline, or decline and ignore the sender; **ignore users** (managed in Settings → Privacy)
- **Room settings** (⚙ at the top of a room or right-click → Room settings…): name, topic and picture; members with roles (Member / Moderator / Admin), change roles, remove, ban and unban. Each action asks first and warns before changes you can't undo
- **Explore public rooms** (＋ → Explore public rooms…): search your server's or another server's public directory and join
- **Message search** (Ctrl+F or 🔍): searches messages already loaded on this device, in this room or all open rooms (encrypted rooms can't be searched on the server); load older messages to go further back; click a result to jump to it
- **Paste images** with Ctrl+V (e.g. screenshots); a preview is shown before sending
- **Find people, invite and start chats**: search the server's user directory by name or enter a full `@name:server`; invite to the current room (👤＋ Invite, room menu or `/invite`) or start an encrypted one-to-one chat (＋ → Start a chat…, "Message …" on a message, or `/dm`). An existing chat with that person is reused. In low-metadata mode the directory isn't searched: enter the full ID
- **Polls** (📊 button next to the message box; open or closed results; vote, end; Element's newer `m.poll.*` polls are shown and can be voted on too), **pinned messages**, **forwarding** to another room (with a warning when the target isn't encrypted)
- Per-room **drafts**, kept only in memory and wiped when the app locks
- **Reactions** and **custom emoji / stickers (MSC2545 image packs)**
- **Desktop notifications** for new messages while the app is running (content can be hidden; always hidden while locked)
- **Unread counts** next to room names. What you've read is remembered only on this device; no read receipts are sent
- Clickable `http(s)` links in messages. Before opening, a dialog shows the real destination
  (international domains as punycode, `user@host` tricks revealed, a warning for plain `http`)
- Copy and paste with other apps. A copied recovery key is kept out of clipboard history and cleared after 30 seconds
- **Account settings**: profile picture, display name, email addresses and phone numbers
  (on servers that delegate accounts to OAuth/MAS, such as matrix.org, the server's account page is opened instead)
- **Encryption details**: this device's session ID and session key (fingerprint) for manual verification,
  and export of room keys to a passphrase-protected file (Element-compatible)
- Spaces, room creation, command palette (Ctrl+K), light/dark themes, **color themes** (Settings → Appearance → Color theme: red, blue, brown, green or purple dog; colors the bars, selections and your messages, and changes the in-app icon), translucent window

## Download

Prebuilt packages for x86_64 Linux are on the [Releases page](https://github.com/gloomydog/ginZO/releases/latest).
Each file has a `.sha256` file next to it: `sha256sum -c <file>.sha256`

**Debian / Ubuntu** (`.deb`, built on Ubuntu 24.04: needs glibc 2.39 or newer, e.g. Ubuntu 24.04+ or Debian 13+):

```sh
sudo apt install ./ginzo_0.4.0-1_amd64.deb
```

**Binary** ([`ginzo-0.4.0-x86_64-linux.tar.gz`](https://github.com/gloomydog/ginZO/releases/tag/v0.4.0), built on Arch Linux with fat LTO): it needs **glibc 2.43 or newer** (e.g. current Arch Linux) and **SQLite 3** (`libsqlite3`).

```sh
tar xzf ginzo-0.4.0-x86_64-linux.tar.gz
cd ginzo-0.4.0-x86_64-linux
./ginzo
# optional: add it to your application menu
install -Dm755 ginzo ~/.local/bin/ginzo
install -Dm644 ginzo.png ~/.local/share/icons/hicolor/256x256/apps/ginzo.png
install -Dm644 ginzo.desktop ~/.local/share/applications/ginzo.desktop
```

On other distributions, build from source (below).

## Build

Requirements: Rust 1.96 or newer, and

| Distribution  | Packages |
|---------------|----------|
| Debian/Ubuntu | `build-essential pkg-config libsqlite3-dev libxkbcommon-dev fonts-noto-cjk` |
| Fedora        | `gcc pkgconf sqlite-devel libxkbcommon-devel google-noto-sans-cjk-fonts` |
| Arch          | `base-devel pkgconf sqlite libxkbcommon noto-fonts-cjk` |

```sh
git clone https://github.com/gloomydog/ginZO.git
cd ginZO
cargo run --release
```

For the same optimized build as the release binary (fat LTO, slow): `cargo build --profile dist` (output: `target/dist/ginzo`).

To add ginZO to your application menu with its icon:

```sh
./install-desktop.sh            # installs to ~/.local/bin and ~/.local/share
./install-desktop.sh --uninstall
```

To look at the interface without a server or any local data: `GINZO_DEMO=1 cargo run --release`
(add `ja` for Japanese, `light` for the light theme, e.g. `GINZO_DEMO=ja,light`).

## Usage tips

- Click a message to react or reply; right-click for copy, forward, pin, edit, delete and ignore
- Type `@` and a few letters to mention someone (↑↓ and Tab/Enter to pick)
- Settings → Emoji: add your own emoji and stickers; type `:shortcode:` in a message to use them
- Settings → Account: profile picture, display name, email and phone; Settings → Notifications: desktop notifications
- Settings → Security → Export room keys; Settings → Devices: session ID and session key
- Settings → Appearance → Language: English / 日本語
- Commands: `/me`, `/join #room:server`, `/leave`, `/invite @user:server`, `/dm @user:server`, `/file`, `/poll question | option | option`, `/plain text`, `/verify`, `/lowmeta on|off`, `/help`

## Japanese / CJK input (IME)

ginZO uses your system input method (fcitx5, IBus, …) directly. On **KDE Plasma (Wayland)**,
input methods only reach Wayland apps through KWin: open System Settings → Keyboard →
Virtual Keyboard, select **Fcitx 5 Wayland Launcher** (the plain "Fcitx 5" entry may not
work), apply, then restart ginZO.

Workaround without changing settings: run ginZO under XWayland with `WAYLAND_DISPLAY= ginzo`
(needs `XMODIFIERS=@im=fcitx`, which fcitx5 normally sets).

## Memory usage

Measured on Arch Linux, KDE Plasma (Wayland), with the release binary (`cargo build --profile dist`,
56.7 MiB) in demo mode (`GINZO_DEMO=1`), about 8 seconds after start, using `smem`:

| Measure | Value | Meaning |
|---------|-------|---------|
| USS | ~54 MiB | memory used by ginZO alone |
| PSS | ~86 MiB | USS plus a fair share of shared libraries |
| RSS | ~210 MiB | everything mapped, including shared libraries and fonts |

With a real account and many rooms, usage grows with the rooms and images you open.

## Data

Local data is stored in `~/.local/share/ginzo/` (encrypted). Media you open is written to
`$XDG_RUNTIME_DIR/ginzo/media` and deleted on exit.

## Security

See [SECURITY.md](SECURITY.md) for how to report a vulnerability.

Because of the Landlock sandbox, files can only be saved into the folders listed above. Links and media are
opened by a small helper process started before the sandbox, which checks every request again.
To run without the sandbox (for troubleshooting), start ginZO with `GINZO_NO_SANDBOX=1`.

## License

[MIT](LICENSE)
