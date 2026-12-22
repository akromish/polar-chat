---
title: Cold start
status: draft
---

# Why the first launch is slow

The window takes **1.9 seconds** to appear after a restart, and 0.4 seconds after that. Almost all of the difference is one step: the list of models is read before anything is drawn.

## What was measured

| Step | First launch | Later launches |
| --- | ---: | ---: |
| Open the window | 0.2 s | 0.2 s |
| Read the chats | 0.1 s | 0.1 s |
| Ask for the models | 1.6 s | 0.1 s |

Each number is the median of ten launches on the same machine.

## What to change

1. Draw the window first, with the models that were known last time.
2. Ask for the models in the background.
3. Replace the list when the answer arrives.

- [x] Measure where the time goes
- [ ] Keep the last list of models
- [ ] Ask in the background

> The list rarely changes, so an old one is almost always right.

```rust
fn models(&self) -> Vec<Model> {
    self.saved.clone().unwrap_or_default()
}
```

## What this does not fix

The first launch after an update still asks for the models, because the saved list may name one that is gone. That is about one launch in fifty.

A slow disk makes *Read the chats* slower too. It was not measured here.

## How to check it

Restart the machine, open the app, and compare the first launch with the second. They should take the same time.
