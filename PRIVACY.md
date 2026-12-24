# Privacy policy for Polar Code

Effective and last updated: 2026-12-24

Polar Code is a free, open-source Mac app by
[akromish](https://github.com/akromish). It has no account and no server of its
own. It has no analytics, crash reports or ads. The developer never receives
your chats, files, reading or any other data from the app.

It uses the Quran Foundation APIs, the source of [Quran.com](https://quran.com).
It does not use QuranReflect. It is independent, and not an official app of
Quran Foundation or of any other company named here.

## What stays on your Mac

These are in `~/Library/Application Support/Polar Code` unless noted:

- **Chats**, with their attached images, and your **settings**, so you can
  return to them.
- **Drafts** of new chats, with their attached images, until you send or discard
  them.
- **A folder for each chat that you start with no repo picked**, in
  `~/polar-code` unless you set another place. The coding agent works there, and
  what it writes there is yours.
- **The Quran's text and fonts**, so it opens without a connection.
- **The verse and reading you were last on**, so the reader can return there.
  This can say something about your religion, which many laws treat as
  sensitive. It is saved when you use the reader and is never sent to the
  developer.
- **Your Quran Foundation keys**, in the macOS Keychain, to download the Quran.
- **The browser's cookies and website data**, in WebKit's own storage under
  `~/Library`, so you stay signed in.
- **Images from chats on your other machines**, if you add any, so they need not
  be fetched each time. They go when the chat or the machine is removed.
- **The dictation model.** Speech becomes text on your Mac. The sound is never
  saved or sent.

If you back up or sync these folders, your backup service has a copy too. The
app does not encrypt its files itself; FileVault, macOS's disk encryption, does
if it is on.

## What is sent, and to whom

The app connects to others only for the features below, using HTTPS for the ones
it contacts itself, and SSH for your own machines. Each of them sees your IP address and handles what it
receives under its own policy.

- **The coding agent you choose**, such as Claude Code, Codex or OpenCode. It
  gets your messages, attachments and what its tools read, including pages it
  opens in the app's browser. It passes these to the model provider you use it
  with. When you press the play button beside a command in a reply, the agent of that
  chat can read the terminal it runs in, with all that is printed there until you
  close it. It cannot read a terminal you opened yourself. If you move a chat to another agent, that one gets what was said and done
  in it so far, and so does the agent of a side chat you open beside it. An agent can also find and read your other chats, write to them
  and start other agents, for example when you refer to a chat or ask for
  several agents. What one of your chats holds can this way reach another agent
  and its model provider. Unless you turn titles off, the first message of a chat is also sent to
  your default agent, or the one you chose in Settings, to name it.
  See the policies of [Anthropic](https://www.anthropic.com/legal/privacy) and
  [OpenAI](https://openai.com/policies/privacy-policy/), or of the provider you
  set up.
- **Other machines of yours**, if you add them in Settings. The app reaches them
  with SSH and your own keys. Chats you start on such a machine are stored there,
  with what you attach to them, and its agents send what they need to their
  providers, as above. If you start a chat there on a repo of this Mac, the repo's
  commits are copied to that machine. Uncommitted changes, and ignored files that the
  repo's `.worktreeinclude` names, are copied only if you agree when asked. To offer
  machines to add, the app reads the names in your SSH settings. It puts its own
  program on a machine you add, and adds the machine's key to your list of known hosts
  when you accept it. An agent there can show you files of that machine. It can
  use the browser on your Mac, with your sign-ins, only if you allow it for that
  machine. The app also asks such a machine how busy its processor and memory are,
  to show it in the menu of machines and to choose one for a chat you send to
  "Any machine". The answer is not saved.
- **Quran Foundation**, when you use the Quran. It gets your keys, and requests
  for the text, its corrections and the fonts. Once there is a copy, the app
  asks for corrections about once a day while it runs. The page you are on is
  not sent, but the first download starts with the fonts of the pages nearest
  to it. When you click a word to hear it, the app asks for that word's
  recording, which says which word it is. The recording is not saved on your
  Mac: it is forgotten when the app quits.
  See [its privacy policy](https://quran.com/privacy).
- **Where your coding agents are released**, when the app starts and about once an
  hour while it runs, to see whether there is a newer version. It asks only about
  the agents installed on this Mac and on other machines you added, and only the
  place yours came from:
  `downloads.claude.ai` ([Anthropic](https://www.anthropic.com/legal/privacy)),
  `releases.openai.com` ([OpenAI](https://openai.com/policies/privacy-policy/)),
  `registry.npmjs.org` ([npm](https://docs.npmjs.com/policies/privacy))
  or `formulae.brew.sh` (Homebrew). The request says which agent it is about, and not
  which version you have. You can turn this off in Settings. When you press "Update",
  the agent's own updater downloads the new version from its maker, on the machine
  that is being updated.
- **OpenRouter**, when the app starts and about once a day while it runs, for its public
  list of models, which has the coding scores shown in the model menu. The request is
  the same for everyone: it does not say which models or agents you use. The list is
  not saved on your Mac. You can turn this off in Settings.
  See [its privacy policy](https://openrouter.ai/privacy). The scores are made by
  Artificial Analysis, which is only contacted if you click its name.
- **Hugging Face**, once, to download the dictation model when you first use
  dictation. See [its privacy policy](https://huggingface.co/privacy).
- **Websites you or your agent open** in the app's browser. Words typed in its
  address bar that are not an address are searched on
  [Google](https://policies.google.com/privacy).

## What is never done

The developer does not sell your data, build advertising profiles from it or
train AI models on it, and has none of it to do so. The Quran reader's
verse and reading are not given to the coding agent by the app. An agent you
allow to read files on your Mac could read the app's files too.

## Seeing and deleting your data

The files are yours to open, copy or correct. To delete:

- **A chat:** delete it in the app. This removes what the app kept of it. The
  folder the agent worked in stays, with one exception: a folder that was made
  for the chat is removed if it is empty. The coding agent
  may keep its own history of the chat, on your Mac or with its provider; delete
  that with the agent.
- **Repos copied to another machine:** delete their folders there.
- **Chats on another machine:** delete them in the app while it is connected.
  Removing the machine in Settings leaves them there. To delete everything there,
  run `polar-code-host stop` on it, then delete `~/.local/share/Polar Code/host`
  (on a Mac, `~/Library/Application Support/Polar Code/host`) and
  `~/.local/bin/polar-code-host`.
- **The Quran and your place in it:** quit the app, delete the `quran` folder in
  the app's folder, and remove `quran_verse` and `quran_reading` from
  `settings.json`.
- **Your Quran Foundation keys:** delete `polar-chat-quran-foundation` in
  Keychain Access. You can also revoke them with Quran Foundation. The Quran's
  text is deleted at the first sync attempt after the copy is a week old.
- **Everything in the app's folder:** quit the app and delete
  `~/Library/Application Support/Polar Code`.
- **The browser's data:** quit the app and delete the items named `polar-code`,
  and `polar-chat` from before the app was renamed, in `~/Library/WebKit` and
  `~/Library/HTTPStorages`.

The developer has no copy, so there is nothing to ask the developer to delete.
For data held by a service above, ask that service.

## Children

Polar Code is not directed at children under 13.

## Changes

Changes are made in this file, with a new date at the top. Its
[history](https://github.com/akromish/polar-code/commits/main/PRIVACY.md) shows
every version.

## Contact

For questions about privacy, write to
[polarcodegithub.headlamp626@passmail.net](mailto:polarcodegithub.headlamp626@passmail.net).

You can also
[open an issue on GitHub](https://github.com/akromish/polar-code/issues/new).
Issues are public, so do not put personal details, keys or chats in one.
