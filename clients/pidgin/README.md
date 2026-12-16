# Lobby Plugin for Pidgin 2.14 (`libpurple 2`)

Standalone protocol plugin (`prpl-lobby`) connecting [Pidgin 2.14](https://pidgin.im/) to any
[Lobby Protocol v1](../../spec/PROTOCOL.md) server over REST and Server-Sent Events (SSE).

This crate is intentionally excluded from the main Rust workspace and depends on **none** of the
workspace crates (`lobby-client`, `lobby-protocol`, etc.). It is implemented purely from
[`spec/generated/openapi.json`](../../spec/generated/openapi.json) and
[`spec/PROTOCOL.md`](../../spec/PROTOCOL.md).

## Supported Features

- Magic Code sign-in, Create Lobby (first Member), and Ask to Join with Vouch polling
- Automatic refresh-token rotation persisted atomically in `<purple_user_dir>/lobby-tokens.json`
- Full Lobby room chat (`PurpleConvChat`) with history backfill (`Reset`) and `Last-Event-ID`
  incremental catch-up (`Delta`) on reconnect
- Live messages, edits, deletes, reactions, clickable attachment URLs, Member list sync, and
  presence (`Online`, `Away`, `Do Not Disturb`)
- Unified Lobby v1 connection heartbeat + live re-authentication

Voice and Screen Share are desktop-only capabilities and are intentionally not implemented in this
chat-only Pidgin plugin.

## Building

### Windows (Pidgin 2.14.x — 32-bit x86)

The official Windows installer of Pidgin 2.14 is 32-bit (`i686`). Install the 32-bit Rust target
once and build the DLL:

```powershell
rustup target add i686-pc-windows-msvc
cargo build --manifest-path clients/pidgin/Cargo.toml --target i686-pc-windows-msvc --release
```

This produces:

```text
clients/pidgin/target/i686-pc-windows-msvc/release/lobby_pidgin.dll
```

### Linux (Pidgin 2.14.x — 64-bit)

No `libpurple-dev` headers are required at build time; symbols are resolved dynamically from the
host Pidgin process:

```sh
cargo build --manifest-path clients/pidgin/Cargo.toml --release
```

This produces:

```text
clients/pidgin/target/release/liblobby_pidgin.so
```

## Installing in Pidgin

1. Close Pidgin if it is running.
2. Copy the compiled library into Pidgin's user plugins directory:
   - **Windows:** `%APPDATA%\.purple\plugins\lobby_pidgin.dll`
   - **Linux:** `~/.purple/plugins/liblobby_pidgin.so`
3. Start Pidgin.
4. Open **Accounts → Manage Accounts → Add…**:
   - **Protocol:** `Lobby`
   - **Username:** your Lobby email address (for example `alice@example.com`)
   - **Advanced → Lobby Server URL:** your Lobby server origin (for example
     `https://lobby.example.com` or `http://127.0.0.1:8080`)
5. Click **Add** and enable the account. Pidgin will prompt you for the Magic Code sent to
   your email (showing the 3-letter confirmation label) and join your Lobby room automatically.

## Verifying the Windows ABI Probe

With Pidgin 2.14 installed at `C:\Program Files (x86)\Pidgin`:

```powershell
cargo run --manifest-path clients/pidgin/Cargo.toml --target i686-pc-windows-msvc --release --bin pidgin-probe -- `
  clients/pidgin/target/i686-pc-windows-msvc/release/lobby_pidgin.dll
```

## License

Licensed under `GPL-2.0-or-later` for compatibility with `libpurple 2`.
