# Polar Chat

A native desktop chat app that sits on top of coding-agent harnesses such as
Claude Code and Codex. It talks to the real CLIs, not to model APIs directly,
and each conversation picks its own harness.

Built with Rust and [GPUI](https://gpui.rs). macOS first.

## Status

Early. The window, sidebar, transcript, approvals, message composer, storage
and the harness interface exist. The only harness so far is a replay harness
that plays back a recorded session. Next: the Claude Code adapter.

## Layout

```
crates/
  core/             threads, the event format, the Harness trait, the headless
                    thread runtime, storage
  harness-replay/   a fake harness that plays back a recorded session
  harness-testkit/  the contract every harness adapter must pass
  app/              the GPUI window: sidebar, transcript, requests, composer
fixtures/           recorded sessions used by tests and the replay harness
```

`core` has no UI code and knows nothing about any specific harness. Each
harness adapter is its own crate that turns a CLI's output into the shared
events in `core::event`, and must pass the contract in `harness-testkit`.
`app` is the only crate that depends on GPUI.

## Running

Requires Rust (stable) and, on macOS, the Xcode Command Line Tools.

```sh
cargo run -p polar-chat
```

Threads and settings are stored in `~/Library/Application Support/Polar Chat`.
Set `POLAR_CHAT_DATA_DIR` to use a different folder.

## Development loop

```sh
cargo check -p polar-chat          # type-check only
cargo test -p polar-core           # logic tests, no UI
cargo test --workspace             # everything, including the snapshot test
```

The snapshot tests draw the real window off-screen and write PNGs to
`target/snapshots/`, so the UI can be inspected without launching the app.
`gallery.png` shows every kind of transcript row and every tool state at once.

Guidance for coding agents working in this repo is in [AGENTS.md](AGENTS.md).

## License

[MIT](LICENSE)
