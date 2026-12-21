# Polar Chat agent instructions

## Layout and boundaries

- `crates/core`: threads, the event format, the `Harness` trait, the headless
  `ThreadRuntime`, and storage. No UI code, and nothing specific to one harness.
- `crates/harness-*`: one crate per harness adapter. An adapter turns one CLI's
  output into `polar_core::HarnessEvent`s and nothing else.
- `crates/harness-testkit`: the contract every adapter must pass.
- `crates/app`: the GPUI window, and the only crate that depends on GPUI.

Put logic in `core`, where it is tested without a window. In `app`,
`thread.rs` feeds session events to the runtime and `thread_view.rs` only
draws; the choices on the home screen are `core`'s `Draft`, and
`home_view.rs` only draws them. The UI decides what to offer from `Capabilities`, never from a
harness's name.

## Code comments

Write no comments, in any language: no line comments, no doc comments, no
docstrings. Names, types and tests carry the meaning. Do not add comments
when editing existing code either. Knowledge that code cannot express goes
in this file or in `DECISIONS.md`. The one exception is text the program
itself uses, such as the module docstring `record.py` prints as its usage.

## Before handing off

```sh
cargo fmt --all
cargo clippy --workspace --all-targets   # no warnings
cargo test --workspace
```

## The harness contract

`crates/harness-testkit` enforces these rules. `Validator` checks a stream of
events against them; `check_harness` drives a real harness through a few
turns and validates what it emits.

1. Turns do not overlap, and every turn ends with exactly one `TurnEnded`.
2. Items and requests only appear inside a turn.
3. An item id is used for one item only, across the whole session.
4. `TextDelta` targets an item that has started, has not completed, and
   is an assistant message or reasoning.
5. `ItemCompleted` keeps the item's kind, and for streamed text the
   completed text equals what was streamed.
6. Harnesses never emit user messages or error items. A failure is
   reported through `TurnEnded`.
7. A request id is used once. A request about an item names one that is
   still open. An approval offers at least one option.
8. `RequestResolved` names a request that is open.
9. A turn that ends `Completed` leaves no item or request open.
10. A harness that declares `resume` reports its session before its first
    turn ends.
11. A harness only reports a permission mode it declares.
12. A tool call's file changes are well-formed diffs, and its images are
    sent inline with an image media type. Only a thread saves images.

- Every adapter crate runs `assert_harness_contract` in its tests.
- To change a rule, change the validator, its test and this list in the
  same commit.
- Scripts in `fixtures/` are checked against the contract automatically. A
  script may stop mid-turn but must not break a rule.

## Harness adapters

- Keep protocol knowledge and process handling apart, as `harness-claude`
  does: `translate.rs` turns the CLI's lines into events and is tested with
  no process; `process.rs` only runs the CLI and moves lines.
- Learn a CLI's behaviour by recording it, not from memory.
  `crates/harness-claude/tools/record.py` records a real session and
  sanitizes it. Recordings contain the recorder's paths, MCP servers and
  account details until sanitized; never commit a raw one.
- A new behaviour gets a recorded fixture and a test that replays it. Do not
  hand-write what you think the CLI sends.
- The `live` test is the only thing that may call a real model, and only
  when someone asks for it. It uses real quota.
- A tool call can carry file changes (as a diff) and images. An adapter
  sends images inline; the runtime moves them to files in the thread's
  folder, so the transcript never holds image bytes.
- Permission modes are this app's own four terms (`PermissionMode`). An
  adapter maps them to its harness's names and declares only the ones the
  harness really enforces. Never imitate a mode the harness lacks by
  answering requests on the user's behalf.

## Changing the UI

- Third-party widgets (`gpui_component`) are used only inside
  `crates/app/src/ui/`, wrapped in types this app owns such as `TextInput`.
  The rest of the app must not name that library; a test enforces this. To
  use another of its widgets, add a wrapper in `ui/` and use the wrapper.
- Text from a model is untrusted. Draw it with `ui::markdown`, which renders
  no HTML and loads no remote image. Nothing a model writes may make the app
  send a request by being displayed.
- Colors come from `crates/app/src/theme.rs`. Wrappers draw their own border
  and background and turn the library's off.

- GPUI is pre-1.0 and thinly documented. Read the crate source in
  `~/.cargo/registry/src/*/gpui-0.3.0` (start with `examples/`) instead of
  guessing an API.
- After a UI change, run `cargo test -p polar-chat snapshot` and look at the
  images in `target/snapshots/`. Those tests can also press keys in the
  off-screen window (`press("h i enter")`), which is how to check keyboard
  behaviour.
- A new kind of transcript row, or a new state of one, goes into
  `fixtures/gallery.jsonl` so that it shows up in `gallery.png`.

## Tests

- Add a test when it protects behaviour that the types and existing tests
  would miss: saved data, the event contract, state transitions. Skip tests
  for mechanical changes.
- Tests run against the replay harness. Never call a real model from a test.

## Saved data

- `meta.json` carries a `version`. Files written by older versions must keep
  loading; when the layout changes, add a test that parses the old shape.
- `log.jsonl` is append-only. Never rewrite it in place.
