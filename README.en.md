# Glacier Line Backuper

**Keep a continuous backup of your LINE chats, photos, videos and files on your own computer.** Free, open source, and your data never leaves your devices.

[繁體中文](README.md) ・ [Try it online (made-up data)](https://glacier-line-backuper.github.io/glacier-line-backuper/demo/?lang=en) ・ [Website](https://glacier-line-backuper.github.io/glacier-line-backuper/)

![Chat view](docs/screenshots/chat-en.png)

> **Important: automatic backup works until 26 January 2027.** LINE has [announced](https://help.line.me/line/smartphone?contentId=200001456) that "LINE for Chrome" ends on that day. Automatic backup signs in through it, so it will no longer be able to back up new messages. Let one complete backup finish before then. What is already backed up is not affected: you can still browse, search, export and archive it, and keep adding chats exported from LINE on your phone or computer with "Import TXT".

> **Unofficial software.** This project is not affiliated with, authorized or endorsed by LY Corporation (LINE). Please read [Risks and responsibility](#risks-and-responsibility) before using it.

## What it does

- **Automatic backup**: sign in once; new messages and the original photos, videos, files and stickers are backed up in the background.
- **Import old history**: `.txt` chat exports from the LINE phone app can be imported; messages that are already there are skipped.
- **Browse and search**: read chats the way a chat app shows them, full-text search in Chinese, English, Japanese and Thai, jump to a date, see all media and links of a chat.
- **Unsent messages stay**: a message that was backed up before it was unsent is kept and marked.
- **Delete with a trash**: delete chats or messages and restore them within 30 days.
- **Cold storage**: pack every month into one file for an external disk or a NAS, or upload it to WebDAV or S3-compatible storage, and import it again when needed.
- **Encryption**: the whole backup can be protected with a password (AES-256-GCM).
- **Open format**: the backup is plain JSONL text plus the original media files, and can be exported as HTML, ZIP, CSV or JSON at any time.

| Overview | Search | Cold storage |
|---|---|---|
| ![Overview](docs/screenshots/overview-en.png) | ![Search](docs/screenshots/search-en.png) | ![Cold storage](docs/screenshots/cold-storage-en.png) |

## Download

Get the [latest release](https://github.com/glacier-line-backuper/glacier-line-backuper/releases/latest):

| System | File |
|---|---|
| macOS (Apple Silicon and Intel) | `Glacier.Line.Backuper_<version>_universal.dmg` |
| Windows 10 / 11 (64-bit) | `Glacier.Line.Backuper_<version>_x64-setup.exe` |
| Linux, NAS, VPS | Docker edition: see the [server guide](apps/server/README.md) and the [NAS templates](docs/nas.md) (Chinese) |

The installers are not yet notarized by Apple or code-signed for Windows, so the first start may show a warning:

- **macOS**: open System Settings → Privacy & Security and choose "Open Anyway".
- **Windows**: in the SmartScreen window choose "More info → Run anyway".

Later updates are installed from inside the app (Settings → Version and updates); update files are signature-checked.

## Getting started

1. Open the app and pick a backup folder in the setup wizard.
2. On the "Auto Backup" page, scan the QR code with LINE on your phone.
3. Tick the chats to back up. From then on backups run whenever the computer is on.

Importing `.txt` exports needs no LINE sign-in. The interface is available in Traditional Chinese, English, Japanese and Thai; the detailed documentation is in Traditional Chinese for now.

## Risks and responsibility

**Relation to LINE.** Independent open-source software, not affiliated with, authorized or endorsed by LY Corporation. "LINE" is a trademark of its owner.

**Your data.** Chats, contacts and media are processed and stored only on your computer or your own server. Nothing is uploaded to us and there is no telemetry. The program connects only to LINE's servers, Google (to download Chrome for Testing and the LINE extension), GitHub (to check for updates), and the remote storage you configure yourself, if any.

**Risk of automatic backup.** Automatic backup drives the official LINE extension by automation without LINE's authorization, which may be against LINE's terms of service; LINE may restrict or delete an account for it. You bear this risk. Importing `.txt` exports involves no automation.

**Unsent messages and other people's data.** A backup contains other people's messages and personal data; how you keep, share and use it is your responsibility.

**No warranty.** The software is provided "as is", without warranty of any kind; keep separate backups of important data. See the [license](LICENSE).

## License

Dual-licensed under [MIT](LICENSE-MIT) or [GNU AGPL v3.0](LICENSE-AGPL), at your option.
