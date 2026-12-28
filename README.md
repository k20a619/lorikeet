# Lorikeet

An email client for KDE Plasma. A small Rust service keeps a live connection to each account and stores
mail on your PC, so the window opens, searches and switches messages without waiting for the network.

![Lorikeet showing a conversation](docs/screenshot.png)

Works with Gmail, Outlook and Microsoft 365, Proton Mail (through Proton Mail Bridge) and other IMAP accounts.

## Install

**Arch, CachyOS, EndeavourOS**

```sh
curl -fLO https://github.com/k20a619/lorikeet/releases/latest/download/lorikeet-x86_64.pkg.tar.zst
sudo pacman -U ./lorikeet-x86_64.pkg.tar.zst
```

**Debian 13, Ubuntu 26.04**

```sh
curl -fLO https://github.com/k20a619/lorikeet/releases/latest/download/lorikeet-amd64.deb
sudo apt install ./lorikeet-amd64.deb
```

**Fedora 44**

```sh
curl -fLO https://github.com/k20a619/lorikeet/releases/latest/download/lorikeet-x86_64.rpm
sudo dnf install ./lorikeet-x86_64.rpm
```

Packages are 64-bit x86 only. To update, run the same commands again.
The files are also on the [releases page](https://github.com/k20a619/lorikeet/releases/latest).

## Features

- Push mail with desktop notifications, even while the window is closed
- One inbox for all accounts, with conversations and filters for people, newsletters, unread and starred mail
- Full-text search, with searches you can save
- Pinned and muted conversations, and dragging mail onto folders
- Double-click a message to open it in its own window
- A limit per account on how much mail stays on the PC, with or without attachments
- Archive, delete, move, star and snooze, with undo. Changes made offline are sent later.
- Formatting, inline pictures, templates, signatures, undo send, send later and no-reply reminders
- Keyboard shortcuts throughout. Ctrl+K lists every command.
- Rules for new mail, and blocked senders. Rules run only while the PC is on.
- Attachments open in your other apps. Images and text files have a preview, and files that could run are only saved.
- Calendar invitations: see the event, answer it and pass it to your calendar app
- Warnings about forged senders and links that open a different site than they show
- Printing, saving as PDF, and importing or exporting `.eml` files
- Sending from your other addresses, and drafts kept on the mail server
- Quiet hours, notifications from chosen people, and a tray icon with the unread count
- Contacts from Outlook or a `.vcf` file
- One-click unsubscribe
- Optional summaries, drafts and rewriting from a local [Ollama](https://ollama.com) model

The window is available in English, German, French and Spanish. Some messages from the mail service are English only.

There is no built-in calendar and no PGP.

## Adding an account

- **Gmail** needs an [app password](https://myaccount.google.com/apppasswords), which requires 2-Step Verification.
- **Outlook and Microsoft 365** sign in on Microsoft's own page. Turn on IMAP in Outlook's settings first. A work
  or school account may need an administrator's approval.
- **Proton Mail** needs Proton Mail Bridge running on the same PC. Use the password Bridge shows.
- **Anything else** needs the server names from your provider.

## Privacy

- There is no telemetry and no Lorikeet server. The app connects to your mail providers.
- Once a day it asks GitHub for the newest version number. You can turn that off in Settings, under About.
- Passwords and sign-in tokens are kept in KDE Wallet, or another Secret Service wallet.
- Mail is stored unencrypted in `~/.local/share/lorikeet`. Use disk encryption if that matters to you.
- Scripts in messages never run. Remote images stay blocked until you allow them.
- The Ollama features send text only to Ollama on your PC, and only when you ask.

## Build from source

You need a current stable Rust, Qt 6 with WebEngine, Kirigami and qqc2-desktop-style.

```sh
git clone https://github.com/k20a619/lorikeet
cd lorikeet
./install.sh
```

This installs for your user only. `./install.sh --uninstall` removes the app and keeps your mail.

`packaging/package.sh` builds the packages above. Its header has the commands.

If you distribute a modified build, register your own application with Microsoft and change `APP_ID` in
`engine/src/oauth.rs`. It must allow personal and work accounts, with `http://localhost` as a public client
redirect address.

## Development

| Path | Contents |
| --- | --- |
| `engine/` | Rust service: IMAP, SMTP, SQLite storage and the send queue |
| `ui/` | Qt Quick window, which talks to the engine over a private Unix socket |
| `packaging/` | Desktop entry, systemd user service and package scripts |
| `tests/` | End-to-end scenarios against temporary mail servers |

Run the unit tests with `cargo test` in `engine/`. The end-to-end tests need Docker and Python 3:

```sh
(cd engine && cargo build --profile quick --features testing)
mkdir -p ui/build-test && qmake6 -o ui/build-test/Makefile tests/ui-test.pro && make -C ui/build-test
python3 tests/integration.py
```

Pass part of a scenario's name, such as `sending`, to run only that one.

After changing text in the window, run `ui/i18n/update.sh` and translate what it reports as unfinished.

## License

[MIT](LICENSE)
