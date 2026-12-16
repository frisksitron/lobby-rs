# Third-Party Notices (`lobby-pidgin`)

`lobby-pidgin` is a standalone Pidgin 2.14 (`libpurple 2`) protocol plugin licensed under
**GPL-2.0-or-later** to maintain compatibility with `libpurple 2` (GPL-2.0-or-later).

## Runtime Host Library

- **Pidgin / libpurple 2.14** — Licensed under GPL-2.0-or-later. Symbols are resolved dynamically
  from the host Pidgin process at runtime; no libpurple source code is vendored in this directory.

## Direct Rust Dependencies

See [`Cargo.toml`](./Cargo.toml) and [`Cargo.lock`](./Cargo.lock) for exact resolved versions.

- `serde` / `serde_json` — MIT OR Apache-2.0
- `ureq` (with `native-tls`/SChannel on Windows and `rustls` + `native-certs` on non-Windows) — MIT OR Apache-2.0
- `libc` (Unix targets only) — MIT OR Apache-2.0
