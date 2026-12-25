<img src="crates/app/assets/brand/app-icon.png" width="112" alt="">

# Polar Code

A native desktop chat app that sits on top of coding-agent harnesses such as
Claude Code and Codex. It talks to the real CLIs, not to model APIs directly,
and each conversation picks its own harness, and can move to another.

Built with Rust and [GPUI](https://gpui.rs). macOS first.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/home-dark.png">
  <img src="docs/screenshots/home-light.png" alt="The home screen: running and completed chats in the sidebar, and a message box with menus for the machine, repo, model and permission mode">
</picture>

## Status

Early, but usable with Claude Code: you can chat with it, approve or deny its
tool calls, answer its questions, choose how much it may do without asking,
stop a turn, and pick a conversation back up later. Codex, OpenCode and other
agents that speak the [Agent Client Protocol](https://agentclientprotocol.com)
work too, but are newer and less tried.

Beyond that, you can:

- [move a chat to another model or harness](#switching-model-or-harness) halfway
- [have several agents work at once](#several-agents-at-once), each in a chat you
  can follow, and let them read your other chats
- give a chat [a git worktree of its own](#a-worktree-for-one-chat)
- [run chats on another machine](#chats-on-another-machine), or on whichever has the
  most room
- keep [a terminal, a browser, files](#beside-the-chat) and
  [background work](#background-work) beside the chat
- [steer or queue messages](#sending-while-the-agent-works) while the agent works,
  and keep unsent ones as [drafts](#drafts)
- [dictate](#dictation), with speech turned into text on your Mac
- [update the harnesses](#updating-claude-code-codex-and-opencode) and see
  [how much of your plan is left](#usage)
- [read the Quran](#quran) while you wait

## Layout

```
crates/
  core/             threads, the event format, the Harness trait, the headless
                    thread runtime, storage
  harness-claude/   Claude Code, driven over the CLI's streaming JSON protocol
  harness-codex/    Codex, driven over `codex app-server`
  harness-acp/      OpenCode and any other agent that speaks the Agent Client
                    Protocol
  json-rpc/         what the Codex and ACP adapters share
  harness-replay/   a fake harness that plays back a recorded session
  harness-testkit/  the contract every harness adapter must pass
  mcp/              the tools an agent gets from the app: the browser, files, and
                    the user's other chats
  engine/           runs many chats at once with no window; the app and the host
                    for other machines both sit on it
  remote/           chats on another machine: the host that runs there, the
                    protocol, and the connection over ssh
  terminal/         the terminal beside a chat: the shell and its screen
  ghostty-sys/      builds Ghostty's libghostty-vt, which the terminal uses
  browser/          the browser beside a chat, on macOS's WKWebView
  speech/           dictation: the microphone and the speech model
  quran/            the Quran from quran.com: its text, fonts and recordings
  releases/         looks up the newest version of each harness
  scores/           looks up how well each model does at coding
  app/              the GPUI window: sidebar, home screen, transcript, requests,
                    composer
fixtures/           recorded sessions used by tests and the replay harness
```

`core` has no UI code and knows nothing about any specific harness. Each
harness adapter is its own crate that turns a CLI's output into the shared
events in `core::event`, and must pass the contract in `harness-testkit`.
`app` is the only crate that depends on GPUI.

## Running

Requires Rust (stable), Zig 0.17 and CMake (`brew install zig cmake`) and, on
macOS, the Xcode Command Line Tools. CMake builds the speech engine. Zig
builds the terminal's engine, Ghostty's libghostty-vt, which is a git
submodule. To chat with Claude Code, install its CLI and sign in with it once;
the app uses that login and stores no credentials for it. The same goes
for Codex and OpenCode, which are offered when their CLI is found.

```sh
git submodule update --init --depth 1
cargo run -p polar-code
```

To build the Mac app, run `scripts/bundle-macos.sh`. It writes
`target/bundle/Polar Code.app`, signed for this Mac only. Set
`POLAR_CODE_SIGN_AS` to a signing identity to use that instead.

Threads and settings are stored in `~/Library/Application Support/Polar Code`.
Set `POLAR_CODE_DATA_DIR` to use a different folder.

The app used to be called Polar Chat. The first start under the new name moves
the old folder and leaves a link in its place, and copies the browser's
sign-ins. `POLAR_CHAT_DATA_DIR` is no longer read.

The app opens on its home screen, and "New chat" in the sidebar returns to
it. Type there to start a chat. The menus under the message box choose:

- **The machine**, once you have added one; see
  [Chats on another machine](#chats-on-another-machine).
- **The repo**, and whether the chat gets a new worktree; see
  [Where chats work](#where-chats-work).
- **The model**: the harness, one of its models, how hard the model should
  reason, and any switches the model has (for Claude Code, Ultracode and Fast).
  The menu always shows the model and level that will really be used, and marks
  which of each the harness uses when you choose nothing. OpenCode does not say
  which level a model starts on, so there the slider begins with "Auto", which
  leaves the level to the model, before the levels that model has.
- **The permission mode**; see [Permissions](#permissions).

A new chat starts on the model and reasoning level of your last chat on
that harness. Switches always start off: Fast may use paid credits and
Ultracode runs many agents, so neither is carried over. A chat is created,
and appears in the sidebar, when its first message is sent.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/home-focused-dark.png">
  <img src="docs/screenshots/home-focused-light.png" alt="The home screen with the sidebar hidden">
</picture>

## Drafts

What you write on the home screen is kept if you leave it without sending. It
waits under "Drafts" in the sidebar, with its attachments and the repo, model,
permission mode and other choices you made. Click it to go on writing. It stays,
also after a restart, until you send it, empty it or discard it. To discard one,
point at its row and press the cross.

Text you have not sent in an existing chat is not saved as a draft.

## Switching model or harness

The model menu is also under the message box of every chat. Pick another model, or
another harness from the logos at its left, and go on in the same chat.

A new harness has not seen the chat, so your next message brings it along: what
you and the agent said, with short pieces of the latest tool calls. A long chat
is shortened, and the agent is told where to read the rest. This uses some of the
new harness's quota. If you go back to a harness, it picks up its own session and
gets only what it missed.

- During a turn, the switch waits until the turn ends. What you send meanwhile
  goes to the new harness.
- A harness with work running in the background cannot be left until you stop
  that work.
- The permission mode stays if the new harness has it. If not, Claude Code and
  Codex ask for approval, and OpenCode and other such agents follow their own
  configuration (see [Permissions](#permissions)).
- Files are left as they are.

## Images and files

Drag images, files or folders from Finder onto a new or existing chat; they
can be dropped anywhere on the page beside the sidebar. You can also paste
a screenshot or a file copied in Finder, or pick files with the paperclip.
They go with your next message, which needs no text of its own.

- **Images** (PNG, JPEG, GIF, WebP) are shown to the model and copied into
  the chat's folder, so the chat still shows them if the original goes.
  An image you paste into a text you have begun leaves "Image 1" at that place, so
  the model knows which image you mean where.
- **Files and folders** are given to the agent by path, not copied, so it
  reads and edits the original. Attaching a file lets the agent read it
  without asking, wherever it is.

## Editing a message

Point at a message you sent to copy it or edit it; you can also drag to
select part of it. Editing puts the message back in the composer and takes
the chat back to before it was sent, so the agent forgets it and everything
after it. Files the agent changed are left as they are. A message cannot be
edited while the agent is working, nor can one that was steered into a turn.

Only Claude Code can go back to any message. With Codex, OpenCode and other
agents you can edit the first message of a chat, but not later ones unless the
chat has changed harness.

## Following the agent

While the agent works, the end of the chat says what it is doing now and how long
the turn has taken. Its steps are gathered under one line that you can open. When
the turn is done, everything before the answer folds under a line such as "Worked
for 1m 31s".

For work with several steps, Claude Code can show a checklist of what it means to
do and which step it is on. The list goes away when the turn ends. The other agents
do not show one yet.

Point at an answer to copy it as Markdown and to see when it was finished.

## Sending while the agent works

You can send a message before the agent is done. What happens to it is a
setting, "Messages while working":

- **Steer** (the default) adds it to the turn that is running. The agent reads
  it at its next step, not at once: after the tool it is running, or after the
  reply it is writing. Codex also breaks off a reply it is writing. So that a long
  shell command does not keep your message waiting, Claude Code is asked to let the
  command run on in the background, which it does once the command has run for
  about three seconds. The command is then listed as background work, and the agent
  reads your message and can still look at what the command prints. Nothing is
  stopped for a steer; press Stop if the agent should drop what it is doing.
- **Queue** keeps it until the turn ends, then sends it. Several go one at a
  time, in order.

Return does what the setting says and Cmd+Return does the other, for that one
message. So does the button beside Send, "Queue" or "Steer". Messages
that have not been read yet are listed above the composer, where a queued one
can be steered, edited or removed. Stopping the agent, an error or a restart
pauses the queue; sending any message starts it again.

Claude Code, Codex and OpenCode can be steered. With any other agent every
message is queued.

## Several agents at once

Ask for them in a message, in your own words:

> Implement this feature using Opus 5.6 medium and Sonnet 5.6 high, and give me
> a summary of the differences.

The agent starts a chat for each, on the model and reasoning level you named, and
gives both the same task. These subagents are ordinary chats: they stand under
the one that started them in the sidebar, and you can open one to follow it,
answer it or write to it. They can run on another harness too ("have Codex review
this"). When all of them are done, their last replies go back to the first chat
together, and its agent goes on from there, here with the summary.

- If they change files, each works in a [worktree of its own](#a-worktree-for-one-chat),
  so they do not get in each other's way. A worktree starts from the last commit.
  Commit first if they need changes you have not committed. Nothing is merged
  until you ask.
- What you leave open is taken from the first chat: its harness, its model and its
  permission mode. A model that does not exist is refused, never replaced by
  another.
- A subagent never may do more without asking than the chat that started it.
- Up to eight can work at a time for one chat. Each uses your quota like any other
  chat.
- A box above the message box lists them while they work, and can stop one.
  Stopping the first chat stops them all.
- Click one there to open it in the panel, beside the chat that started it. You can
  read along, answer what it asks and write to it. The arrow at the top right
  opens it in the main view instead, as its row in the sidebar does.
- "Subagents" (S) in the empty panel (Cmd+J) lists them all, also the ones that are
  done: how each stands, how long it took and how its last reply begins.
- After a restart nothing goes on by itself. Send the first chat a message, and
  its agent is told which subagents were cut off.

This works with harnesses that take the app's tools. Claude Code, Codex and
OpenCode do.

### Referring to another chat

Type `@` in the message box and pick a chat by its title. You can also paste a
chat's link, which "Copy link" in its right-click menu gives you, or its id. The
agent then reads that chat when it needs it: "do it the way we did in @…".

You can also just describe it ("the chat about the login bug"), and the agent
looks for it. On request it can write to another chat, stop it, rename it,
complete it or snooze it. When an agent names a chat in a reply, the name is a
link that opens it. In "Ask for approval" you may be asked before a tool is used.

## Dictation

Press the microphone beside the send button, or Cmd+Shift+D, and talk. The
words appear under the text as they are heard. Press it again to put them in
your message at the cursor; you can keep typing meanwhile. Return or the send
button finishes and sends in one step, and Escape discards. A recording ends
by itself after five minutes.

It understands English. Speech is turned into text on your machine by NVIDIA's
[Parakeet Unified](https://huggingface.co/nvidia/parakeet-unified-en-0.6b)
(NVIDIA Open Model License), run by
[transcribe.cpp](https://github.com/handy-computer/transcribe.cpp). The sound
is never saved or sent. The first press downloads the model once, 731 MB, into
the app's data folder. While in use it takes about as much memory, which is
given back after ten idle minutes.

If you start the app from a terminal, macOS asks for microphone access in the
terminal's name.

## Where chats work

Nothing has to be picked before you can ask something. With no repo picked, a
chat gets a folder of its own in `~/polar-code`, named after the chat, so an
agent does not start among your files and two chats do not write over each
other. The folder is made when you send the first message. What the agent
writes there is yours: deleting the chat removes the folder only if it is
empty.

To work somewhere else, pick a folder under the message box. "Choose folder…"
opens macOS's dialog, where you can take any folder or make a new one, whether
or not it uses git. The agent and the chat's terminal then start there, and the
chat keeps that folder for good. Folders you have used are offered again, and
the next new chat starts with the same choice, a folder or none, until you pick
another.

If your work is in one place, name it in `settings.json`:

```json
{
  "working_dir": "~/git"
}
```

Its subfolders are then offered too, without the hidden ones, and so is the
folder itself. A chat started in it can be told where to go in the conversation
("in jobradar, fix the login bug"), and a short `AGENTS.md` there, listing what
each subfolder is, helps the agent find its way.

`"chat_folders": "~/scratch"` puts the chats' own folders somewhere other than
`~/polar-code`. Chats that already have one keep it.

### A worktree for one chat

Two chats in the same repo edit the same files. To keep them apart, turn on
"New worktree" beside the repo before you send the first message. It is offered
for a repo that uses git and has a commit, and it is off for every new chat.

The chat then gets a checkout of its own, on a new branch named after your
message, such as `polar/fix-the-login-bug`. It starts from what the repo has
checked out; changes you have not committed stay where they are. The checkout
is in `.polar-code/worktrees`, beside the repo. The app does not merge the
branch: ask the agent to, or do it yourself.

Git leaves ignored files out of a new worktree, `.env` for example. List the
ones you want copied in a file named `.worktreeinclude` at the top of the repo,
written like a `.gitignore`:

```
.env
config/*.local.json
```

Dependencies and build output are not copied unless you list them, so the first
build in a worktree is a full one.

Deleting the chat removes the worktree too, unless something in it would be
lost: a file that is not committed, or an ignored file that the repo does not
have in the same form. The app then says what it found and where the worktree
is. Folders that a build or an install makes again, such as `target` and
`node_modules`, do not count. A branch with commits that are not merged is always
kept.

Completing the chat frees the space too. A day later the app removes the
worktree, on the same condition, and keeps the chat. Send a message in it, and the
worktree is made again in the same place, at the commit it was at, before the
agent goes on. Dependencies and build output have to be made again then. To keep
the worktrees of completed chats, choose "Keep" in Settings.

## Chats on another machine

Chats can run on another computer, such as a Linux PC, while you read and answer
them on this Mac. The other machine owns those chats: it keeps them, runs the
agents and goes on working when the Mac sleeps, loses its connection or quits
the app. When the app is back it catches up.

The app reaches the machine with the `ssh` you already have, your keys and your
`~/.ssh/config`. Nothing listens on the network for Polar Code. Over Tailscale,
use the machine's Tailscale name.

1. Make sure you can sign in to the machine with an SSH key. Passwords do not work.
2. On the machine, install the agents you want, such as Claude Code, and sign in
   with each once.
3. In the app, open Settings and press "Add a machine…". Pick one from your SSH
   settings or type `me@pc`.

The app shows the machine's key if it is new, puts a small program in
`~/.local/bin/polar-code-host` there, asks which folder holds your repos and says
which agents it found. It works for Linux and macOS on x86-64 and ARM.

The home screen then has a menu for the machine. Its harnesses and models are the
ones of the machine you pick, and so is a new worktree. A chat with no repo gets
its folder in `~/polar-code` on that machine. Chats from every
machine are in one sidebar, each with its machine's name, and search looks
through all of them.

Pick "Any machine" there if you do not mind where a chat runs. When you send the
message, the app asks every connected machine how busy it is and starts the chat
on the one with the most room: the most cores that are not busy, or the most free
memory at 2 GB a chat, whichever runs out first. A machine is only asked if it has
the repo you chose, by its name, and the harness and model. The repo menu then lists
the repos in the base folders of the connected machines; a folder somewhere else is
on one machine only, so pick that machine by its name. A chat with no repo can start
on any of them and gets its folder there. "Any machine" never copies
a repo; pick a machine by its name for that. A chat stays on the machine it started on.

### Your repos there

Pick a repo in your base folder on this Mac and switch to the other machine: the repo
stays picked.

- If the machine does not have it, it is copied there with your first message. If
  it does, "From this Mac" sends the commits it lacks and starts the chat in a new
  worktree. The copy there is not touched. It is known by its git remote, whatever
  its folder is called.
- Commits you have not pushed come along. They go over SSH from this Mac, so the
  machine needs git but no sign-in to GitHub.
- Uncommitted changes and the ignored files your `.worktreeinclude` names go only if
  you say so. The app asks each time and names them, because they can hold secrets.
- "Bring back as a branch", in the chat's header and in its menu in the sidebar, gets
  the chat's commits as a branch in your repo here, which is looked for in your base
  folder. It never changes a branch you
  are on. Ask the agent to commit first: what is not committed stays there.
- Dependencies, compilers and databases are not copied, and neither are submodules
  or files in Git LFS. A folder without git cannot be copied.

### Good to know

- Files and images you attach are copied to the machine, up to 30 MB and 2,000
  files for each file or folder. A chat's terminal opens a shell there.
- Files open in the panel read-only, as they do here. To pick one, follow a link
  or ask the agent; "File" is not offered.
- Web pages open in the browser on this Mac, so `localhost` is this Mac. For a
  server on the other machine, use that machine's name.
- An agent there cannot use that browser, which holds your sign-ins, unless you
  allow it for the machine under Settings, Machines.
- A chat can start, read and mention only chats on its own machine, and cannot
  move to another.
- Settings that only the machine reads, such as `harness_paths`, go into
  `~/.local/share/Polar Code/host/settings.json` there.
- "Usage" shows the plans you are signed in to on this Mac.
- The worktree of a completed chat stays there until you delete the chat.

If the machine restarts, a turn that was running is lost, and the chat can be
picked up with a new message. Some Linux systems end everything you started when
you log out; `loginctl enable-linger` on the machine turns that off.

After an update of the app, it updates its program on your machines by itself. If
another Mac has put a different version there, Settings offers "Update" instead. The
new one takes over as soon as no chat there is working. On the machine, `polar-code-host status` says whether it runs and
`polar-code-host stop` stops it.

The app carries its program for each kind of machine when it is built with
`scripts/bundle-macos.sh`. If you run it with `cargo run`, build them once with
`scripts/build-hosts.sh`, and again after a change; that needs Rust through `rustup`.
`scripts/install-host.sh me@pc` still installs it by hand.

To remove a machine, press "Remove" in Settings. Its chats stay on it.

## What a reply can show

Replies are drawn as Markdown: headings, lists, tables, code blocks, links,
and images that are files on this Mac. Text can be selected and copied.
A reply cannot make the app fetch anything: HTML in it is shown as written,
and remote images are not loaded.

A tool call that edits a file shows the edit as a diff, before it runs (so
you can see what you are approving) and after. An image a tool returns, such
as a screenshot, is shown under the call and saved in the thread's folder.
Click any image in a chat to see it as large as the window allows.

## Beside the chat

Cmd+J opens a panel at the right of a chat. It holds [changes](#changes), a web
browser, files, a terminal, [side chats](#side-chat),
[background work](#background-work) and [subagents](#several-agents-at-once),
each in a tab. The `+` beside the tabs opens another. "Add to chat" in the panel puts
what you are looking at into your next message.

"Fill the window" at the panel's top right shows it in place of the chat, and "Show
session" brings the chat back.

### Changes

"Changes" (Cmd+Shift+G) shows how the chat's folder differs from its last commit,
file by file, also what is new and not added yet. In a chat with a worktree it shows
everything since the worktree was made, or only what is not committed. It follows
the files while you look, and needs a git repository.

### Terminal

"Terminal" (T) in the empty panel starts your shell in the folder the chat works in.
The agent does not see it. To show it something, select the text and choose "Add to
chat" (Cmd+L).

When a reply has a shell command in a block of code, the play button beside the copy
button runs it in a terminal of its own, in the chat's folder. The agent can read
that terminal, so you can say "look at the output" instead of copying it, and it
reads only the terminals its commands were run in. The command runs as you, outside
the agent's permission mode, so read it before you press.

### Browser

"Browser" (B) opens web pages and local servers. Type an address, such as
`localhost:3000`, or words to search for on Google. Sign-ins are kept, and every
chat's browser shares them. "Add to chat" (Cmd+Shift+L) adds a link to the page and
the text you selected on it.

The agent can use this browser too: open a page, read it, click, type, scroll, take
a screenshot and read the console. You see it happen in the panel. It has your
sign-ins there, so in "Ask for approval" the chat may ask you before a tool is used.

### Files

"Files" (Cmd+Shift+F) lists the chat's folder. Click a file to open it, or choose
"Open another" for one from anywhere on your Mac.

When the agent writes a report or a plan, it can open it in the panel itself. You
can also click a file's path in a reply, a link to a file, or the path above an
edit, or pick one of those changed in this chat, which the empty panel lists.

Markdown is shown formatted, with its source one click away. Code and other
text have line numbers, and images are shown as they are. The view follows the
file while the agent keeps writing. It is for reading: edit a file in your own
editor, or ask the agent. "Add to chat" (Cmd+L) puts the file's path, and
whatever you selected in it, into your next message.

An agent opens a file with a tool, so in "Ask for approval" the chat may ask you
first.

### Side chat

"Side chat" (Cmd+;) opens a second chat beside the one you are in, for a question
that should not end up in it. It knows what was said there so far, runs on the same
model in the same folder, and nothing in it goes back. It is kept as a chat of its
own once you have sent something, and you can open it on the page.

## Background work

A command the agent leaves running, such as a test suite or a server, is listed
above the message box until it ends. Click it, or pick "Background work" (W) in
the empty panel, to see each command, how long it has run and what it prints, as
it prints it. You can stop one there. Finished ones stay listed, with whether
they failed, until you quit the app. This works with Claude Code; the other
agents do not report such work.

## Permissions

Each chat has a permission mode, shown under the composer. Its menu lists
the modes the chat's harness supports:

| Mode | What the agent may do without asking |
| --- | --- |
| Ask for approval | Nothing that changes files or runs commands |
| Accept edits | Change files; commands still ask |
| Approve for me | What the harness judges safe; the rest still asks |
| Full access | Everything |

Full access does not switch off everything. Claude Code still asks where your own
Claude settings say so (their "ask" rules and hooks), while it plans, and before it
deletes the chat's folder, your home or a top-level folder. Claude Code has no
setting that takes these away for an app, short of the app answering for you, which
Polar Code does not do. Those settings can also forbid the mode. The menu says what
is still asked, a chat in full access says it above its first message, and a chat
says so if the harness refuses the mode.

The mode is passed to the harness, which is what enforces it; Polar Code does
not second-guess it. A change applies to the running session at once, except in
Codex, where it applies from your next message. OpenCode and other agents over
the Agent Client Protocol have no such modes: they follow their own
configuration, and still ask in the chat when it tells them to.

New chats start on "Default permissions" in Settings: one of these modes, or "Last
used" for the mode of your most recent chat. A mode you pick on the home screen is
for that chat only.

## Sidebar

Chats are listed as "Ready" (your turn: finished, failed, stopped or waiting
for your answer), "Running", "Snoozed" and "Completed". In each, the chat whose
status changed last is on top; in "Snoozed" it is the next one to wake. Chats that
an agent started stand under the chat they were started from while they work, need
you or have something new, and while you have one of them open. [Drafts](#drafts)
have a list of their own.

When you are done with a chat, point at its row and press the check mark to complete
it. Writing to it brings it back.

To put a chat away until later, point at its row and press the clock, or
right-click it and choose "Snooze…". It comes back on top at the time you pick,
or sooner if its harness asks something or fails, or you write to it. The
harness keeps working in the meantime.

Right-click a chat to rename it or to mark it as unread. An unread chat says so on
its row until you open it again or write to it. The "…" beside the open chat's title
opens the same menu.

## Search

"Search chats" under "New chat" (Cmd+K) finds chats by their title and by
what was said in them, snoozed and completed ones included. Up, Down and Return
open a result; Escape, or a click anywhere else, brings the list back.

## Back and forward

Cmd+[ and Cmd+] go back to the chat or draft you had open before, and forward again,
as in a web browser. "Go Back" and "Go Forward" in the View menu and the side buttons
of a mouse do the same. Chats that are deleted meanwhile are skipped. While the panel's browser has
the keyboard, the two shortcuts go through its pages instead.

## Quran

"Quran" at the bottom of the sidebar (Cmd+Shift+R) opens the Quran beside
whatever chat you are in, to read while a harness works. It stays open as you
move between chats and comes back to the verse you were on. The button at its
top right enlarges it over the window, and puts it back.

Read both languages verse by verse, or only the Arabic or only the English,
page by page. Letters are colored by tajweed; "Tajweed" says what each color
means. Press the surah's name to find another by name or number, or a verse as
`7:24`. The arrow keys, Space and Page Up and Down scroll.

Point at an Arabic word to see what it means, and click it to hear it. The
recording is fetched as you click, so hearing a word needs a connection.

The text, the tajweed, the translations (Saheeh International, and one for each
word), the recordings and the fonts come from [quran.com](https://quran.com), through Quran Foundation's API. It
needs keys of your own: [request access](https://api-docs.quran.foundation/request-access/),
then paste the client ID and client secret into the reader, which asks for
them when they are missing. They are checked with quran.com and kept in your
Mac's Keychain.

The first time, the reader downloads about 160 MB, nearly all of it fonts: the
printed Quran has one for each page. You can read while they arrive. After
that it opens without a connection. While the app runs, it asks quran.com for
corrections once a day, also when the reader is closed. If the keys are
removed, the copy can be read for another week and its text is then deleted.

## Usage

"Usage" at the bottom of the sidebar shows how much is left of each limit on
your plan, when it resets, and whether it will last at the pace you are
going. It is read from the harness each time you open it and costs no quota.
Only Claude Code reports it so far, and only when signed in with a
subscription.

## Updating Claude Code, Codex and OpenCode

When a newer version of an installed harness is out, a button named "Updates"
appears at the bottom of the sidebar. It lists what you have and what is new. The app
looks when it starts and once an hour.

- **Claude Code and Codex from their own installers**: press "Update". A chat that
  is working finishes on the version it started with. The others use the new one
  from their next message.
- **Anything from npm or Homebrew, and OpenCode**: the app shows the command to run
  in a terminal, because these replace the files a working chat is using.

Other machines you added are listed too, and "Update" updates the harness there. It
goes on if the connection is lost. A machine that is not connected is not looked at.

The app follows Claude Code's `autoUpdatesChannel`, and offers nothing if
`DISABLE_UPDATES` is set. "Look for harness updates" in Settings turns all of this off.

## Settings

"Settings" at the bottom of the sidebar opens the settings screen. A change
there applies at once and is saved to `settings.json`, leaving the rest of
that file as you wrote it. It has four sections: "General" (appearance, updates
and coding scores), "Chats", "Machines" and "Dictation".

- **Appearance** (`theme`): `"system"` (the default), `"light"` or `"dark"`.
- **Default harness** (`default_harness`): what a new chat starts on. Unset
  means the harness you last started a chat with.
- **Default permissions** (`permission_mode`): `"ask"` (the default),
  `"accept_edits"`, `"auto"`, `"full_access"` or `"last_used"`; see "Permissions".
- **Messages while working** (`follow_up`): `"steer"` (the default) or
  `"queue"`; see "Sending while the agent works".
- **Title model** (`title_model`): the model that names each new chat from
  its first message, from any harness that can name one, whatever the chat runs on:
  `{"harness": "codex", "model": "…"}`. Claude Code, Codex and OpenCode can name
  chats, so with OpenCode any model you have there can, an OpenRouter one included.
  Unset means the default harness's own choice (Haiku at medium for Claude Code, and
  for OpenCode its default model); `"off"` keeps the first line of the first message. Naming sends that message to the chosen
  harness's provider and uses a little quota.
- **Worktrees of completed chats** (`completed_worktrees`): `"put_away"` (the
  default) or `"keep"`; see "A worktree for one chat".
- **Look for harness updates** (`update_checks`): `"on"` (the default) or `"off"`;
  see "Updating Claude Code, Codex and OpenCode".
- **Coding scores** (`model_scores`): `"on"` (the default) or `"off"`. Shows in the
  model menu how well each model does as a coding agent, from 0 to 100. The scores are
  by [Artificial Analysis](https://artificialanalysis.ai), through OpenRouter's public
  model list, which is asked once a day. Each is the model's best at any reasoning level.
- **Machines** (`machines`): other computers to run chats on; see "Chats on
  another machine".
- **Dictation**, "Words to expect" (`dictation_words`): names to expect when you
  dictate, as a list. The names of the folders in your working folder are added to it.

Set by the app as you use it: `sidebar_hidden`, `sidebar_width`,
`panel_width`, `last_machine`, `any_machine`, `quran_verse` and `quran_reading`. The
sidebar is hidden and shown with the button beside the window buttons or
Cmd+S; while hidden, moving the pointer to the window's left edge slides it
out over the chat. Drag its right edge to resize it; double-click the edge
to reset.

Set by hand only: `harness_paths` (e.g. `{"claude": "/path/to/claude"}`),
for a CLI that is not found automatically. The keys are `claude`, `codex` and
`opencode`.

`acp_agents`, also set by hand, adds any other agent that speaks the Agent
Client Protocol. Each needs the command that starts it in that mode; `name` is
what the app calls it:

```json
{
  "acp_agents": {
    "my-agent": {
      "name": "My Agent",
      "command": "/path/to/my-agent",
      "args": ["acp"]
    }
  }
}
```

The Claude mark shown beside the Claude Code harness is a trademark of
Anthropic, used only to label that harness; see
`crates/app/assets/icons/NOTICE.md`. Polar Code is not affiliated with
Anthropic.

## Keyboard shortcuts

| Keys | What they do |
| --- | --- |
| Cmd+N | New chat |
| Cmd+K | Search chats |
| Cmd+[, Cmd+] | Back and forward through chats and drafts |
| Cmd+S | Show or hide the sidebar |
| Cmd+J | Show or hide the panel |
| Cmd+Shift+D | Start or finish dictating |
| Cmd+Shift+R | Open or close the Quran |
| Cmd+Return | Steer instead of queue, or the other way round |
| Cmd+Shift+G | Changes |
| Cmd+Shift+B | Browser |
| Cmd+Shift+F | Files |
| Cmd+Shift+T | Terminal |
| Cmd+; | Side chat |
| C, B, F, T, W, S, A | In the empty panel: changes, browser, files, terminal, background work, subagents, side chat |
| Cmd+L | In a terminal or a file: add to chat. In the browser: go to the address |
| Cmd+Shift+L | In the browser: add to chat |
| Cmd+R, Cmd+[, Cmd+] | In the browser: reload, back, forward |

Tab and Shift+Tab move between controls, except in a terminal or a web page,
which get those keys themselves. Controls have names that VoiceOver reads.

## Development loop

```sh
cargo check -p polar-code          # type-check only
cargo test -p polar-core           # logic tests, no UI
cargo test --workspace             # everything, including the snapshot test
```

The snapshot tests draw the real window off-screen and write PNGs to
`target/snapshots/`, so the UI can be inspected without launching the app.
`home.png` is the home screen, and `gallery.png` shows every kind of
transcript row and every tool state at once.

No test calls a model. The Claude Code adapter is tested against sessions
recorded from the real CLI (`crates/harness-claude/tests/fixtures`), replayed
both through the translator directly and through a fake CLI process. The Codex
and ACP adapters are tested the same way. One test in each does talk to the
real CLI and is skipped unless asked for:

```sh
cargo test -p polar-harness-claude -- --ignored live
```

Guidance for coding agents working in this repo is in [AGENTS.md](AGENTS.md).
How the app should look, move and speak, and how its mark is built, is in
[DESIGN.md](DESIGN.md).

## Privacy and terms

Polar Code has no account, server or analytics. The
[privacy policy](PRIVACY.md) says what it keeps on your Mac and what it sends
to others. The [terms of use](TERMS.md) cover using the app.

## License

[MIT](LICENSE). The Quran's text, translations, recordings and fonts are not
part of this repository: the app downloads them from Quran Foundation, under
[its terms](https://api-docs.quran.foundation/legal/developer-terms/).
