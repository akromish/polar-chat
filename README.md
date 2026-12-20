# Polar Chat

A native desktop chat app that sits on top of coding-agent harnesses such as
Claude Code and Codex. It talks to the real CLIs, not to model APIs directly,
and each conversation picks its own harness.

Built with Rust and [GPUI](https://gpui.rs). macOS first.

## Status

Early, but usable with Claude Code: you can chat with it, approve or deny its
tool calls, stop a turn, and pick a conversation back up later. Next:
permission modes, then the Codex adapter.

## Layout

```
crates/
  core/             threads, the event format, the Harness trait, the headless
                    thread runtime, storage
  harness-claude/   Claude Code, driven over the CLI's streaming JSON protocol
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

Requires Rust (stable) and, on macOS, the Xcode Command Line Tools. To chat
with Claude Code, install its CLI and sign in with it once; the app uses that
login and stores no credentials of its own.

```sh
cargo run -p polar-chat
```

Threads and settings are stored in `~/Library/Application Support/Polar Chat`.
Set `POLAR_CHAT_DATA_DIR` to use a different folder.

## Where chats work

There are no projects or folders to pick. Every chat works in one folder, and
you tell the agent where to go in the conversation ("in jobradar, fix the
login bug"). Set that folder once in `settings.json`, to somewhere that
contains your work:

```json
{
  "working_dir": "~/git"
}
```

Until you set it, chats share an empty folder of the app's own, so an agent
cannot touch anything of yours by default. A short `AGENTS.md` in the folder
you choose, listing what each subfolder is, helps the agent find its way.

Other settings: `default_harness` (e.g. `"claude"`) and `harness_paths`
(e.g. `{"claude": "/path/to/claude"}`) for a CLI that is not found
automatically.

## Development loop

```sh
cargo check -p polar-chat          # type-check only
cargo test -p polar-core           # logic tests, no UI
cargo test --workspace             # everything, including the snapshot test
```

The snapshot tests draw the real window off-screen and write PNGs to
`target/snapshots/`, so the UI can be inspected without launching the app.
`gallery.png` shows every kind of transcript row and every tool state at once.

No test calls a model. The Claude Code adapter is tested against sessions
recorded from the real CLI (`crates/harness-claude/tests/fixtures`), replayed
both through the translator directly and through a fake CLI process. One test
does talk to the real CLI and is skipped unless asked for:

```sh
cargo test -p polar-harness-claude -- --ignored live
```

Guidance for coding agents working in this repo is in [AGENTS.md](AGENTS.md).

## License

[MIT](LICENSE)
