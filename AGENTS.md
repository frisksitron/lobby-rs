# Working in lobby-rs

Rules for anyone changing this repository, human or agent. Lobby Protocol v1 is spec-first:
TypeSpec sources in `spec/src/` compile to `spec/generated/openapi.json` (the wire contract) and
generate `crates/lobby-protocol/src/generated.rs`, paired with normative `spec/PROTOCOL.md`.

## Product

- Lobby is for friend groups who know each other and host their own server. Every Member sees
  everything in the Lobby. The first Member is the owner, and can hand ownership to another Member.
- Security effort goes to the front door: sign in, Magic Codes, admission (Vouch), sessions, rate
  limits and TLS. There is no encryption at rest and no end-to-end encryption. Elsewhere, prefer
  simplicity over hardening.
- Use the domain language: Lobby, Member, owner, Vouch, Ask to Join, Voice, Screen Share, Watch,
  Issue, Magic Code. The Lobbies a person has added on this device are "Lobbies", never
  "Known Lobbies". `README.md` is the exception: it is for people who do not know Lobby yet, so it
  stays short and says voice, screen share, member and code in plain lowercase.
- Make the desktop app delightful, and keep it usable in the small window (480×400). Build UI from
  `lobby-desktop/src/components` and the controls in `lobby-desktop/src/ui` before writing new
  ones. `ui` is Lobby's self-owned UI layer built directly on `gpui` (`gpui-fast`), and a control
  enters it once two components use it. `ui` imports nothing from `components`, `lobby_client` or
  `lobby_protocol`. `cargo xtask check-ui` enforces this boundary, bans `gpui_kit`, blocks raw
  colour literals in views, and audits GPUI `Global`s.
- Never copy code from other projects into this repository. They are for ideas only.

## Dependency rules

`cargo xtask check-deps` enforces these.

- gpui appears only in `lobby-desktop`. axum appears only in `lobby-server` and `lobby-push`.
  `redb` appears only in `lobby-server` and `lobby-client`; `sqlx` must not appear.
- `lobby-protocol` has no tokio, no reqwest and no IO. The server never depends on reqwest or cpal.
  `lobby-conformance` is a black-box client and never depends on `lobby-server`, `axum`, `gpui`,
  `redb`, `sqlx` or `cpal`.
- rustls-graviola is the only rustls provider: `ring`, `aws-lc-rs` and `aws-lc-sys` must not appear.
- Exact versions are pinned in the root `Cargo.toml`. Change a pin only on purpose.
- A binary's `main` builds its Tokio runtime. Elsewhere only the two media threads build one: the
  client's RTC thread and the server's SFU thread each run a current-thread runtime of their own.
  Tests build their own.
- `lobby-client` exports no `pub async fn` outside its `testing` module (feature `test-support`).
  IO entry points spawn on the client's runtime and return a `ClientTask` or a channel.
  `cargo xtask check-api` enforces this one.
- Add a trait only when two implementations exist in the repository.

## Code style

- Errors are domain enums with `thiserror`, and map to the wire once, at the edge. Use `anyhow` only
  in `main` functions and tests.
- Use plain structs with explicit constructors, and one composition root per binary.
- One place decides each rule. A running Lobby has one Session, owned by its driver task. Views
  act through `Intent`s on its `SessionHandle` (Entry's the same way) and read the snapshot;
  they never decide again what the Session decides. Tests go in by Intents too.
- Every server task runs in a `TaskTracker` tier with a `CancellationToken`. Every client task is
  owned by a handle whose `Drop` cancels it. Cleanup that must finish is an awaited `shutdown()`.
- Never hold a `std::sync::MutexGuard` across `.await`.
- Timeouts, retries and limits are named constants or config values.
- Desktop layout sizes are `u(px)` from `crate::scale`: rems, so they follow the UI scale. A bare
  `px(..)` in a view file needs a `// px: <why>` comment (`cargo xtask check-px`).
- Corners use named tiers or derive from their container's inset (`cargo xtask check-corners`).
- Secrets live only in the `lobby-protocol` secret newtypes, whose `Debug` prints `***`. Log emails
  as their domain only.
- Write a comment only when the code cannot explain itself: a non-obvious why, a constraint or a
  trap. Write it in plain words, within 100 columns: rustfmt does not wrap comments, and
  `cargo xtask check-comments` fails on a longer line.

## Tests

- Test the main user flows, each once: sign in with a Magic Code, bootstrap, Vouch
  and Ask to Join, chat with attachments, Voice join, mute and leave, Screen Share and Watch,
  owner actions, reconnect, and the small window. They are the desktop scenarios in
  `crates/lobby-desktop/tests/scenarios/` and client flows against the real server. Breakage
  anywhere else is fixed when it is found, so do not add a test to guard it.
- Test deep modules at their boundary, such as the Voice state machine, the SFU, the Markdown normaliser
  and file-type checks. Do not test small helpers, tuning or timing on their own.
- A test never asserts a frame rate, a bitrate or a duration measured on the real clock.
- The suite runs in under two minutes and `cargo xtask gates` in under five. A test that fails
  once without a code change is deleted or made deterministic, never retried.
- Tests never wait out a real timer. Use a paused clock or shorter config.
- nextest runs each test in its own process, so tests share nothing through statics. A test that
  needs the machine to itself, such as the hardware encoder, joins the `real-media` group in
  `.config/nextest.toml`.
- Every server integration test ends with `assert!(server.shutdown().await.is_clean())`.

## Commits

A subject is `<type>[(<scope>)][!]: <description>`. The commits since the last release become its
`CHANGELOG.md` entry and the Release's description. `cargo xtask check-commits` enforces the
format, and `cargo xtask changelog` previews the entry.

- `feat` adds something a person using Lobby can do. `fix` fixes something that was broken.
  `perf` makes something faster or lighter. These three reach the changelog.
- `refactor` changes structure, not behaviour. `style` is formatting. `test` is tests. `docs` is
  documentation. `build` is the build, dependencies and releases. `ops` is CI, deploy and
  hosting. `chore` is anything else. None of these reach the changelog.
- `!` after the type marks a breaking change, and lists it first under Breaking.
- The scope is optional: 1 to 20 lowercase letters, digits or hyphens, such as `voice`. It is not
  shown.
- The description is imperative, starts lowercase and has no period. For a type the changelog
  shows, write it for someone using Lobby: what changes for them, not which code moved.
- A follow-up to work not yet released is folded into its commit, or typed `chore`: it is news
  to no one.
- A `Revert "..."` subject is valid and never shown.

## Rule enforcement

| Rule | Enforced by |
|---|---|
| Format & comment hygiene (<=100 cols, no mangled comments) | `cargo fmt --all --check`, `cargo xtask check-comments` |
| Toolchain & Dockerfile Rust channel parity | `cargo xtask check-toolchain` |
| `Cargo.lock` stays in sync with `Cargo.toml` (`--locked`) | `cargo xtask check-lockfile` |
| Layout sizes use `u(..)` and corners use named tiers/insets | `cargo xtask check-px`, `cargo xtask check-corners` |
| `src/ui/` boundary, no `gpui_kit`, no raw colors, audited `Global`s | `cargo xtask check-ui` |
| No platform-only unconditional imports; integration waits >=10 s | `cargo xtask check-cfg` |
| Conventional commit subjects for `CHANGELOG.md` | `cargo xtask check-commits` |
| Crate dependency graph & `rustls-graviola` only | `cargo xtask check-deps` |
| No `pub async fn` on `lobby-client` outside `testing` | `cargo xtask check-api` |
| TypeSpec, `openapi.json`, and `generated.rs` stay in sync | `cargo xtask check-spec` |
| No `unsafe`, `MutexGuard` across `.await`, `dbg!`, `todo!`, etc. | `[workspace.lints]` + `cargo clippy -- -D warnings` |
| Linux-only `#[cfg(target_os = "linux")]` compile & clippy parity | `cargo xtask check-linux` (WSL on Windows; CI Linux) |
| Third-party crate licenses accepted in `packaging/notices/about.toml` | `cargo xtask check-notices` |
| No unverified or unsigned release tags pushed | `cargo xtask release <ver>` preflight + `dist` fail-closed signing |

## Commands

```sh
cargo fmt --all --check
cargo xtask check-toolchain
cargo xtask check-lockfile
cargo xtask check-comments
cargo xtask check-px
cargo xtask check-corners
cargo xtask check-ui
cargo xtask check-cfg
cargo xtask check-commits  # the subjects since the last tag
cargo xtask check-deps
cargo xtask check-api
cargo xtask check-spec
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy --workspace -- -D warnings  # the shipped build: no tests, no automation, no server test-support
cargo clippy -p xtask --features drive --all-targets -- -D warnings  # scenario driver behind xtask/drive
cargo nextest run --workspace --lib --tests  # not the examples: clippy checks they build
cargo test --workspace --doc  # nextest skips doctests
cargo xtask check-linux   # Linux clippy via WSL on Windows (mandatory in `release` preflight)
cargo xtask check-notices # cargo-about license check (mandatory in `release` preflight)
```

All of the checks in `cargo xtask gates` must pass with no warnings before a change is done.
`cargo xtask gates` runs the first 17 commands above in order, prints each step's time and stops
at the first failure. Before pushing a cross-platform desktop/UI change or cutting a release, also
run `cargo xtask check-linux` (`cargo xtask release` runs `gates`, `check-linux`, `check-notices`,
and the GitHub signing secret check automatically). Use the single workspace target directory
(`./target`).
