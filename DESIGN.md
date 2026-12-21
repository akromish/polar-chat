# Polar Chat design language

How Polar Chat looks, moves and speaks, and why. Use it when adding or
changing anything a person sees.

It sits beside two other files. `AGENTS.md` holds the rules of the code
(where widgets live, how colors are read, what a test enforces). This file
holds the taste those rules serve. `crates/app/src/theme.rs` holds the color
values the app draws with; the tables here record their roles, and when a
value differs, `theme.rs` is right and this file needs updating.

The app follows it, apart from the few places the last section lists.

<p>
  <img src="crates/app/assets/brand/app-icon.png" width="128" alt="The Polar Chat app icon">
</p>

## The idea

In a long-exposure photograph of the northern sky, every star draws an arc.
One does not. The pole star stays where it is and the rest of the sky turns
around it.

Polar Chat is that point. Harnesses, models, tools and permission schemes
differ and keep changing. The app holds still: one window, one transcript
format, one set of words, whichever harness a chat runs on. Everything in
this guide follows from wanting the app to be the still thing on the screen.

## Principles

1. **Still.** The chrome does not move, glow or ask for attention. Motion
   and strong color mean something is happening or something needs you.
   If neither is true, the window is at rest.
2. **Cold.** The app's own surfaces and ink share one hue, a blue-slate
   that runs from night to ice. Warm color in the window belongs to someone
   else (a harness's logo, an image a tool returned) or reports a problem.
3. **The transcript is the content.** Chrome is muted and narrow so that
   what the model wrote and what the tools did is the brightest and widest
   thing in view.
4. **Plain.** A state is a word in a color, not a badge with an icon. A
   control says what it does in the words a person would use. Nothing is
   decorated.
5. **Honest.** The window shows what the harness can do and no more, and
   says what happened in the harness's terms when something fails. Danger
   is written in red where the choice is made, never softened or tucked
   away.

## The mark

<p>
  <img src="crates/app/assets/brand/construction.svg" width="420" alt="How the mark is constructed">
</p>

A pole and two star trails. The pole is a filled dot. Each trail is an arc
centered on the pole.

The identity has two pieces. The mark is the small one: it goes in the
window, beside the name, and anywhere under about 64 px. The app icon is
the large one: a polar bear walking under the same pole star. The star and
its trails are what the two share.

### Geometry

Everything is measured in one unit, the stroke width.

| Part | Rule |
| --- | --- |
| Pole | A dot one stroke in radius. |
| Gaps | 0.7 of a stroke, between the pole and the inner trail and between the two trails. |
| Trails | One stroke wide with round ends, at radii 2.2 and 3.9 strokes. |
| Sweep | Both trails sweep 150°. In one exposure every star turns through the same angle. |
| Axis | Tilted 23.4° clockwise from vertical, the tilt of the Earth's axis. The trails sit on opposite sides of it, and it crosses neither. |
| Size | 4.4 strokes from the pole to the outer edge. |

On the 24-unit grid the icons use, the stroke is 2.5 and the pole is the
exact center, so the mark fills the box to within one unit. The outer trail
opens to the right and reads as a C.

### Files

All in `crates/app/assets/brand/`. They were drawn for this project and are
under its MIT license.

| File | Use |
| --- | --- |
| `mark.svg` | One color, on the 24 grid, in the same form as the icons in `assets/icons/`. The form drawn inside the app: `ui::mark` at rest and `ui::working` turning, tinted by `.text_color`. |
| `mark-dark.svg` | Two colors, for a dark background. |
| `mark-light.svg` | Two colors, for a light background. |
| `app-icon.svg` | The app icon, 1024 square: the bear under the pole star. The source for the two files below. |
| `app-icon.png` | The app icon rendered at 1024. |
| `AppIcon.icns` | The macOS icon, 16 to 1024. |
| `construction.svg` | The diagram above. |

### Color

| Where | Trails | Pole |
| --- | --- | --- |
| Dark background | `accent` `#7cc7f8` | `text` `#e4edf6` |
| Light background | `accent` `#10659f` | `text` `#15202b` |
| One color | the color of the text beside it | the same |

The two-color mark follows the palette. If `accent` or `text` changes in
`theme.rs`, change `mark-dark.svg` and `mark-light.svg` to match.

### The app icon

A polar bear in side profile, walking to the right across the top of the
world, under the pole star. It sits inside the macOS icon shape: an 824
square with a 186 corner radius, centered on a 1024 canvas.

- **The star** is the mark's pole: a dot in the same near-white, up and to
  the right, where the bear is heading. Seven faint trails turn around it,
  each sweeping the same 150° as the mark's. Some pass behind the bear.
- **The bear** is flat and has two tones: near-white for the body and the
  near legs, a cooler grey-blue for the far legs. Its only details are an
  eye and a nose. What makes it a polar bear and not another bear is the
  outline: the hips higher than the shoulders, the long neck carried low,
  and the long, blunt muzzle. Keep those if it is redrawn.
- **The snow** is the horizon of a very large circle in `accent`, darker
  toward the bottom. The feet sink into it a little, and a soft shadow lies
  under them.
- **The sky** is night, lightest around the star.

The gradients of the sky and the snow are the only ones in the product.

The bear appears in the app icon and nowhere else. It is not drawn in the
window, it has no other poses, and it does not speak. At 16 px it is a
white shape on blue, which is enough for an icon in a list; in the window
that size belongs to the mark.

To rebuild the raster files after changing `app-icon.svg`, render it at
2048 with a transparent background, scale it down to 1024 as
`app-icon.png`, and build the icon set:

```sh
cd crates/app/assets/brand
mkdir AppIcon.iconset
for size in 16 32 128 256 512; do
  sips -z $size $size app-icon.png --out AppIcon.iconset/icon_${size}x${size}.png
  sips -z $((size * 2)) $((size * 2)) app-icon.png --out AppIcon.iconset/icon_${size}x${size}@2x.png
done
iconutil -c icns -o AppIcon.icns AppIcon.iconset
rm -r AppIcon.iconset
```

### Using it

- Leave clear space of two strokes, the pole's diameter, on every side.
- Do not draw the mark smaller than 16 px.
- The name is "Polar Chat": two words, both capitalized. Beside the mark it
  is set in the UI font at Medium weight, 8 from the mark, as a label is
  from its icon. In the window both are in `text`. There is no drawn
  wordmark. `polar-chat` is the package and the binary, not the
  name.
- The app icon is used whole, in its rounded square. Do not lift the bear
  out of it.
- At rest the mark is never rotated, mirrored, outlined, given a speech
  bubble, or set on a warm or busy background. The one transformation it
  takes is turning about the pole to show work (see Motion).

## Color

Two palettes, dark and light, with the same roles. Read them through the
functions in `theme.rs`; never write a hex value in a view.

| Role | Dark | Light | What it is for |
| --- | --- | --- | --- |
| `sidebar` | `#0a1017` | `#edf3f8` | The deepest layer: the sidebar. |
| `background` | `#0f151d` | `#f7fafd` | The page: the transcript, the home screen, a modal panel. |
| `surface` | `#161f2b` | `#ffffff` | Something placed on the page: the composer, a tool card, a menu. |
| `border` | `#233041` | `#d3dfea` | Every hairline. |
| `text` | `#e4edf6` | `#15202b` | What is read. |
| `muted` | `#8496aa` | `#556779` | What is glanced at: labels, details, resting icons, tool input and output. |
| `hover` | `#131c27` | `#e3ecf4` | A row under the pointer. |
| `selected` | `#1a2838` | `#d6e5f2` | The current row. |
| `selection` | `#1f3a57` | `#cfe2f5` | Text you selected, in the composer and the terminal. |
| `button` | `#1f2c3c` | `#e3ecf4` | A resting button, a track, a control under the pointer. |
| `button_hover` | `#293a4f` | `#d3e0ec` | A button under the pointer. |
| `user_bubble` | `#1b3450` | `#d9ebf9` | What the user said. |
| `accent` | `#7cc7f8` | `#10659f` | Yours to act on. |
| `aurora` | `#a9b8ff` | `#4a5bbf` | The harness's own default. |
| `success` | `#6fcf97` | `#197840` | It worked. A reply not opened yet. Added lines. |
| `danger` | `#f2777a` | `#c0392b` | It failed, was denied, or is risky. Removed lines. |
| `added` | `#12291f` | `#e2f4e8` | Behind an added line. |
| `removed` | `#2e1a1f` | `#fbe5e5` | Behind a removed line. |
| `scrim` | black at 55% | black at 25% | Over the window, under a modal. |

### Rules

- **Accent means "yours".** It marks the one thing waiting on the user or
  chosen by them: the send button, the border of a request, "Needs your
  answer", "needs approval", the check beside the current choice, a link.
  It is never decoration, and never a heading or an icon at rest.
- **Aurora means "theirs by default".** It marks what a harness does when
  nothing is chosen: the word "Default" beside a model, and the stop for a
  model's default level on a slider. It is the one color beside accent
  that is not a status, so it is used for nothing else. It stays in the
  cold family: a periwinkle, a step toward violet from accent. On a fill
  of `text` (the filled part of a slider) use the other palette's aurora,
  `theme::aurora_on_text`, which is the one that shows there.
- **One accent fill per screen.** Only the primary round button is filled
  with accent. Everything else that uses accent is a line or a word: a
  switch that is on has an accent border and accent text, not a fill.
- **Layers are told apart by lightness, then by a border.** In the dark
  palette a higher layer is lighter. Neighbouring layers differ by very
  little, so a surface on the page always carries a 1 px border.
- **Status is a colored word.** `muted` for running and cancelled,
  `success` for done, `danger` for failed and denied, `accent` for waiting
  on you. No status gets a filled pill, and no status is shown by color
  alone: the word is always there.
- **Danger is for consequences.** Red text marks a failure, a choice that
  removes a safeguard, such as full access in the permission menu, or one
  that cannot be undone, such as Delete. A
  control showing a choice already made stays `muted`, full access
  included. It is not for emphasis.
- **Theirs keeps its color.** A harness's logo is drawn in its own colors
  through `ui::harness_logo`. It is the only saturated warm thing the app
  draws on purpose.
- **The terminal's 16 colors are theirs.** Programs choose them, so they
  are the one place warm hues appear in text on purpose. Each palette has
  its own set (`theme::ansi`), tuned to sit with the cold ground: the
  normal colors are soft, the bright ones lighter in the dark palette and
  darker in the light one, where lighter would wash out. Bright black is a
  touch lighter than `muted` in the dark palette and darker in the light
  one, because shells use it for dim text that must still read on a
  selection.

  | | Black | Red | Green | Yellow | Blue | Magenta | Cyan | White |
  | --- | --- | --- | --- | --- | --- | --- | --- | --- |
  | Dark | `#1f2c3c` | `#f58a87` | `#6fcf97` | `#e5c07b` | `#82aaff` | `#c3a6ff` | `#7cd5e6` | `#c5d1dd` |
  | Dark bright | `#96a7ba` | `#ff9c9e` | `#93e0b2` | `#f2d699` | `#a8c4ff` | `#d8c5ff` | `#a4e6f0` | `#e4edf6` |
  | Light | `#15202b` | `#ae3326` | `#176e3c` | `#7f5600` | `#1f5fbf` | `#8a3fb8` | `#0a6873` | `#c9d5e1` |
  | Light bright | `#4d5e70` | `#a12f23` | `#14633a` | `#744e00` | `#184f9f` | `#73339a` | `#095c66` | `#e3ecf4` |
- **A new color goes in both palettes** and gets a row in the table above.
  Before adding one, check that an existing role does not already say it.

### Contrast

Text meets 4.5:1 against whatever it sits on, in both palettes, including
`muted` on `button` and `selected`. Lines and shapes that carry meaning,
such as an accent border, meet 3:1. `border` is exempt: it separates, and
nothing depends on seeing it.

A test in `theme.rs` holds the palettes to the 4.5:1 floor. It lists which
role is drawn on which ground; a color that starts carrying text somewhere
new gets that pairing added there. Another holds every terminal color to
the floor on the page and on `selection`, apart from the ones that serve
as a ground in that palette: black in the dark one, white and bright white
in the light one.

## Type

Two families. The UI font is the system's (San Francisco on macOS); the app
names none and lets GPUI choose. The mono font is `theme::MONO_FONT`,
Menlo.

| Size | Weight | Used for |
| --- | --- | --- |
| 30 | Regular | The greeting on the home screen. Nothing else. |
| 20 | Medium | The title of a screen or panel, such as Settings. |
| 16 | Regular | The name of a setting. |
| 14 | Regular | Transcript prose, the user's messages, the composer, controls, menus, sidebar rows, steps of work, descriptions. `theme::TEXT_SIZE`. |
| 12 | Regular | The status line under a title, menu headings and descriptions, tool output, diffs, the terminal (on 16 px lines). |

- Two weights: Regular and Medium. Medium names a thing: the app, the open
  chat, a tool, the question in a request, "Thinking". Bold appears only
  where a model's markdown asks for it.
- Prose a person reads at length has a line height of 1.5. Controls keep
  the default.
- Mono is for what a machine wrote or will read exactly: commands, paths,
  tool input and output, diffs, code. It is never used for style.
- Text is left-aligned. Centering is for the home screen alone.
- Emphasis comes from color (`text` against `muted`) before weight, and
  from weight before size. No underlines except links, no capitals, no
  letter-spacing.

## Space and layout

Spacing is in steps of 4 px. The steps in use are 2, 4, 6, 8, 12, 16, 24
and 32.

| Step | Where |
| --- | --- |
| 2 | Between rows in a list. Around a segment inside its track. |
| 4 | Between controls in a group. Around the rows of a menu. |
| 6 | Above and below the text of a button or a card's header. |
| 8 | Between an icon and its label, between buttons, between stacked cards. Above and below a list row. |
| 12 | Left and right of text inside a button, a row or a card. |
| 16 | Between transcript rows. |
| 24 | The gutter either side of the transcript column. |
| 32 | The padding of a modal panel. |

Fixed measures:

| Thing | Size |
| --- | --- |
| Window | 620 by 480 at least: the narrowest sidebar beside the narrowest page |
| Sidebar | 260 wide by default; dragged from 200 to 480 |
| Panel | 480 wide by default; dragged from 320 to 960 |
| Title bar | 48 high |
| Transcript column | 760 at most and 90% of the page, centered; the composer shares it |
| Home column | 570 |
| The user's bubble | 80% of the column at most |
| Menu | 200 to 300 wide |
| Modal panel | 80% of the window, 860 by 640 at most |
| Confirmation | 380 wide |
| Attachment | 48 high, 240 wide at most |
| An attached image in the transcript | 320 by 240 at most, never enlarged |
| An image a tool returned | 480 by 320 at most, never enlarged |
| Round button | 32 |
| Icon | 16 |

The transcript column is the measure of the app. A new screen lines up with
it or with the home column rather than choosing a width of its own.

## Shape

**Round ends, plain lines.** The mark's trails end in round caps, and so do
the icons. Corners are rounded, never cut or squared.

**Radius grows with what a thing holds.**

| Radius | What |
| --- | --- |
| 6 | A control, a row, a tool card, a request. |
| 8 | A menu, the user's bubble, the track of a segmented control. |
| 12 | The composer, a modal panel. |
| Full | A round button, a dot. |

A thing never has a larger radius than the thing that holds it.

**Borders.** Always 1 px, always `border`, except the accent border of a
request. A 2 px rule down the left marks an aside: reasoning, a quotation.

**Depth.** Three layers rest on one another with no shadow: sidebar, page,
surface. Only what floats over the window casts one: a menu, a modal and
the hidden sidebar when it slides out, with `shadow_lg`, a border, and for
a modal the scrim. Nothing is
translucent or blurred, and no surface in the window carries a gradient.

**Dots.** The pole recurs as the app's smallest shape: a filled circle for
a position on a scale, such as the reasoning level, with the chosen one
larger. Use a dot where a quantity has a few fixed steps.

## Icons

- Drawn on a 24 grid with a 2-unit stroke, round caps and round joins, and
  no fill, apart from a dot where the drawing needs one. Keep the drawing
  within the middle 16 units.
- Shown at 16 px, beside 14 px text, with a gap of 8. The chevron that
  marks a picker is 12, and so is the mark on a 12 px status line.
- One color, taken from `.text_color`: `muted` at rest and `text` under the
  pointer or on a filled button.
- An icon accompanies a label or stands for an action with no room for
  one. It never decorates a heading or a status.
- A new icon is a new SVG file in `crates/app/assets/icons/`, listed in
  `ui/assets.rs`, named for what it shows.

## Motion

- Nothing moves unless something is happening. No entrance animations, no
  hover transitions: a color under the pointer changes at once.
- **The one spring is the hidden sidebar.** When the sidebar is hidden,
  the pointer at the window's left edge (the first 8 px) slides it out
  over the page as a card, inset 6 with radius 8 and a shadow, on a
  critically damped spring over 250 ms. It slides back in 150 ms on an
  ease, after the pointer has been off it for 150 ms. Leaving the window
  past the left edge keeps it out, because that is the pointer overshooting
  the edge, not leaving. Hiding it with the pointer already at the edge
  does not bring it straight back: the pointer must move away first. The
  timings are Zen browser's (compact mode), which is open source and
  tuned for this.
- Text from a model appears as it arrives. It is not typed out or faded in.
- A menu opens and closes at once.
- **Work is shown by the sky turning.** The one looping animation is
  `mark.svg` rotating about its center: the trails turn, the pole stays.
  It turns counter-clockwise, as the northern sky does, one turn in three
  seconds, at a constant rate. It appears beside the word "Responding…"
  while a harness is working: at the end of the transcript and on the
  chat's row in the sidebar. It also takes the place of a browser tab's
  icon while the agent is using that page. It is in `muted`, like the word. It is not
  shown while a request is open, because then the harness is waiting, not
  working, and the request's accent border says so.
- With reduced motion the mark stays still and the word beside it carries
  the meaning.

## Components

Each exists once, in `crates/app/src/ui/` or the file named, and is reused
rather than redrawn.

**Button** (`ui::button`). `button` fill, `button_hover` under the pointer,
radius 6, 14 px text, padding 12 by 6. Buttons are neutral: the answer to a
request is not colored by whether it allows or denies.

**Round button** (`ui::round_button`). A 32 px circle holding one icon.
The prominent form is filled with `accent` and its icon is drawn in
`background`; a screen has one, and it sends. The plain form uses `button`.

**Quiet button** (`ui::quiet_icon_button`). An icon and a label in `muted`
with no fill. Under the pointer it gains the `hover` fill and `text`. For
navigation in the sidebar.

**Picker** (`composer::picker`). A label, an optional detail in `muted`,
and a chevron, with no fill until the pointer is over it. It opens a menu.
The pickers under the composer sit outside its frame, right-aligned. The
model picker opens a wider panel, 400, built like a menu: models in a
list, and under a hairline the reasoning slider and the model's switches.

**Slider** (`ui::slider`). A 150 by 20 `button` track, filled with `text`
up to a 16 px knob, with a 4 px dot at each stop. The model's default level
is an 8 px `aurora` dot. When the knob rests on it, the knob itself is
filled with `aurora` inside a 2 px `background` ring; anywhere else the
knob is `background` with a 2 px `text` ring.

**Switch.** A small bordered chip with 12 px text and no fill, for an
option a harness declares that is on or off. Off, the border is `border`
and the text `muted`. On, both are `accent`.

**Menu** (`ui::menu`). `surface`, a border, radius 8, a shadow, 4 of
padding. A row has radius 6 and takes the `button` fill under the pointer.
The current choice carries an accent check at the right edge. A row may
have a one-line description in 12 px `muted`, and a menu may have a heading
in the same style. A risky row has `danger` text. A menu opened by a right
click has its top-left corner at the pointer.

**Confirmation.** Asked before a choice that cannot be undone. A modal: the
scrim, then a 380 wide panel in `background` with a border, radius 12, a
shadow and 24 of padding. The question in Medium names the thing and ends
with a question mark ("Delete “Second”?"); under it, one or two sentences in
`muted` say what will happen. The buttons sit at the bottom right: "Cancel",
then the action, which is `danger` text on the `button` fill and takes the
`removed` fill under the pointer. Escape or a press on the scrim cancels;
Return does the action.

**Segmented control.** A `button` track with radius 8 and 2 of padding. The
chosen segment is `surface` with `text`; the others are `muted`. For two to
four exclusive choices that fit on a line.

**Composer** (`composer::frame`). `surface`, a border, radius 12. The input
grows with its text up to eight rows. Its foot is one row, 32 high, with
a paperclip (`Icon::Paperclip`) at the left that opens the file picker and
the round button at the right. It shows no status: what the harness is
doing is shown in the transcript. What is attached sits above the text, in
a row that wraps; why something could not be attached is a line of `danger`
text under it. While files are dragged over the page, anywhere on it, the
frame's border is `accent` and "Drop to attach" in `accent` stands beside
the paperclip. Nothing else on the page changes.

**Attachment** (`ui::attachment_chip`). A `background` box with a border and
radius 6: a 38 px square of the image, cropped to fill it, or `Icon::File`
in `muted`; then the name, and under it the folder it is in, in 12 px
`muted`, both cut in the middle. A pasted image has no folder. In the
composer a 12 px close button takes it out again.

**User message.** Right-aligned in a `user_bubble` with radius 8. What was
attached stands above the bubble, right-aligned: images first, shown whole
with radius 8, then files as attachments. With no text there is no bubble.

**Assistant message.** Prose on the page with no box, at the full width of
the column, drawn by `ui::markdown`.

**Responding.** While a harness works, the transcript ends with the turning
mark at 16 and "Responding…" in 14 px `muted`, at the left of the column,
under whatever arrived last. It is there from the moment a message is sent
until the turn ends, and not while a request is open.

**Work.** Everything a harness does on the way to its answer is a step: one
`muted` line with a chevron (`ui::disclosure`), closed until clicked.

- *A thought* reads "Thought" ("Thinking" while it is being written) and
  opens to its text in `muted`.
- *A tool call* is the tool's name in Medium and the first line of its
  input in 12 px mono, cut short with an ellipsis. A status appears at the
  right only when it is not plain success: the turning mark while running,
  "needs approval" in `accent`, "failed" or "denied" in `danger`,
  "cancelled". It opens to a `surface` card, radius 6, in 12 px mono: the
  whole input, then a diff or the output under a hairline. Output is at
  most 240 px high and scrolls inside the card.
- *Steps in a row*, with no reply between them, share one line, closed
  until clicked: "Ran 2 commands, read 1 file". A lone step stands for
  itself. While the harness is on them the line names the current step
  instead ("Running" in Medium, then the command in 12 px mono) with its
  status at the right, and the latest thought stands above it in `muted`,
  at most three lines. Open, the steps hang from a 1 px rule.
- *An image* a tool returned is shown under its step, or under the line its
  step is behind, without opening either.
- *A finished turn's steps* fold under one line: "Worked for 1m 8s", then
  a count of what was done ("ran 2 commands, read 3 files"). Open, the
  steps hang from a 1 px rule, in their groups if replies divide them. The
  answer, an error and a running turn are never folded this way.

**Request.** A `surface` card with an accent border, placed directly above
the composer. The question is in Medium and ends with a question mark. The
answers are buttons in the order the harness gave them.

**Sidebar.** The button that hides and shows it (`Icon::Sidebar`, also
Cmd+S) sits just right of the window buttons and never moves, whether the
sidebar is shown, hidden or sliding out; titles to its right start after
it. The sidebar's right edge can be dragged; a 2 px `muted` line shows
under the pointer and while dragging, and a double click puts the width
back to 260.

**Search.** Under "New chat", a 32 px field with its icon and text in line
with that button's, reading "Search chats". At rest it is as quiet as the
button: no fill, no border, `hover` under the pointer. With the keyboard, or
with text in it, it is a `surface` box with radius 6 and a border, which is
`accent` while it has the keyboard; with text it also has a close button. Cmd+K goes to
it, and slides a hidden sidebar out for as long as the field has the
keyboard. While there is text, what it finds takes the place of the chats
and of the completed section, in the same rows: first the chats whose title
has every word, then the ones where a message does, each by latest change of
status, then completed chats in the same order under a 12 px `muted`
"Completed".
A chat found by a message shows it in place of its status line, cut to
start just before the match, in `muted` with the found words in `text`; it
opens at that message. Up and Down move a `hover` fill along the rows and
Return opens that chat, leaving the results to try another. Escape or the
close button brings the list back. With nothing to show it says "No chats
found".

**Sidebar sections.** The chats stand in three sections: "Ready", "Running"
and "Completed". A chat is running while its harness works. It is ready when
it is your turn: the harness finished, failed, was stopped, or needs your
answer. Each heading is 14 px `muted` with how many chats it has, and a
section with no chats is not drawn. In each, the chat whose status changed
last is on top, so one that just finished tops "Ready" whenever it was
started. "Running" follows right under "Ready" and never scrolls away: a long
"Ready" scrolls on its own above it, and "Running" scrolls on its own past
about half of the space the two share.

**Sidebar row.** A 14 px title cut short with an ellipsis two thirds of the way along (`ui::title_text`, as in the chat's header), so its start and end both show, with the time
since its status last changed at its right in 12 px `muted`: "now", then minutes, hours and days
("9m", "3h", "2d"). Below, a 12 px status line with the harness's logo at
its right. It is empty unless the chat is working, is waiting on an answer,
or finished a turn while it was not the open chat: then it says "New reply"
in `success`, or "Failed" in `danger`, until the chat is opened. A harness with no logo shows its name there. `hover` under the
pointer, `selected` when open.
Under the pointer, an open chat's age gives way to "Complete" with a check,
in 12 px `muted`. Under the pointer the button takes the `button_hover`
fill, and its word and check turn `text`: the row under it is already
`hover`, which in the light palette is the same as `button`, so the button
needs the darker step to stand apart. A right click opens a menu with
"Complete" ("Reopen" for a completed chat) and "Delete" in `danger`, which
asks for confirmation.

**Completed chats.** They leave "Ready" or "Running" for a section pinned to the
bottom of the sidebar, above Settings, under a hairline like the one under
"New chat": a disclosure, "Completed" and how many, closed when the app
starts. Open, it grows upward and lists them with the most recently
completed first, in the same rows; past half the sidebar's height it
scrolls on its own. A new message in a completed chat brings it back to
"Running", and "Reopen" to the top of "Ready".

**Chat header.** The title in Medium, then the harness's logo and what the
chat runs on in 14 px `muted`, over a hairline. The transcript scrolls
under the hairline with no fade. Its first message sits 24 below the
hairline (16 above the row's own 8), and the last row ends 16 above the
row's own bottom space, so scrolled to the end it clears the composer by
32. Both gaps belong to the end rows and scroll away with them.

**Panel** (`panel.rs`). What a chat opens beside itself, on the right,
on the page color behind a hairline. Each chat has its own. The button that
shows and hides it (`Icon::Panel`, also Cmd+J) sits at the window's top
right and never moves, so the panel's header and, while it is closed, the
chat's header leave room for it. Its left edge drags like the sidebar's,
and a double click puts the width back to 480. Empty, or after the `+`
at the end of its tabs, it lists what it can open under "Open beside this
chat": a row with the thing's icon, its name, a 12 px detail in `muted`
(in mono for the folder a terminal starts in) and its key at the right.

**Tabs.** The panel's 48 px header is a row of tabs, one for each thing
open, then the `+` that shows the list again. A tab is 28 high with radius
6: the thing's 14 px icon in `muted`, its name in 14 px cut short with an
ellipsis at 180 wide, and a 12 px close button. The current tab is
`selected` with `text`; the others are `muted`, with `hover` and `text`
under the pointer. A terminal is named by the title its shell sets, else
"Terminal"; a page by its title, else its host, else "New tab". The
current thing's actions sit at the header's right, before the panel's
button.

**Terminal** (`terminal_view.rs`). The shell's screen, drawn by the app
cell by cell in mono 12 on 16 px lines, 12 in from the panel's edges.
Colors come from `theme::ansi` and the page's `text` and `background`. The
cursor is a `text` block while the terminal has the keyboard and an
outline when it does not. A selection is `selection` behind the text; with
one, the header offers "Add to chat" (Cmd+L), which puts the text in the
composer as a fenced block and sends nothing.

**Browser** (`browser_view.rs`). A web page, drawn by macOS's own web view
under the app's content, so menus can still open over it. A 40 px toolbar
over a hairline holds back, forward and reload (stop while loading) as
28 px icon buttons, then the address field: a `surface` box with a border,
radius 6 and 14 px text, with the accent border while it has the keyboard.
A button that can do nothing has its icon in `border` and no hover. Before
the first page, the body says what can be typed, in `muted`; a page that
fails to load gets a problem banner under the toolbar, in WebKit's words.
While a page is catching up with a resize, the strip it has not drawn yet
takes the page's own background color. With a page open, the header offers
"Add to chat" (Cmd+Shift+L): the page's link, and under it whatever is
selected as a quotation. When the agent uses the browser, the panel opens
on its tab without taking the keyboard, and the tab's icon turns while the
agent works.

**Key hint** (`ui::key_hint`). The key that does a thing, in a 20 px
bordered chip with radius 6 and 12 px `muted` text, at the right of the
row it opens.

**Problem banner** (`ui::problem_banner`). One line of `danger` text over a
hairline. No fill and no icon.

**Modal.** A `background` panel with a border, radius 12 and a shadow, over
the scrim. It has a 20 px Medium title and a close button, and closes on
Escape or on a press outside it.

**Focus.** Where the keyboard is shows as an accent border in place of the
neutral one. No glow and no outer ring.

A new kind of transcript row follows the tool card or the assistant
message, whichever it is closer to, and goes into `fixtures/gallery.jsonl`.

## Words

- Sentence case everywhere: "New chat", "Accept edits", "Needs your answer".
  The one exception is the macOS menu bar, which follows the system's
  title case: "New Chat".
- A label has no full stop. A description is one or two full sentences
  with them.
- Short, plain and literal. Say what a thing does, in the present tense:
  "Looks and plans. Changes nothing." That line is the model for the rest.
- A button starts with its verb: "Allow", "Deny", "Allow for this session".
- A step's status is one lower-case word or two: "running", "done",
  "failed", "denied", "cancelled", "needs approval". A chat's status, in
  the sidebar or at the end of the transcript, is a short phrase in
  sentence case: "Responding…", "Needs your answer", "New reply".
- An error says what happened, then what to do if there is something to
  do: "The harness stopped before finishing the turn." No apology, no
  "oops", no exclamation mark, no error code alone.
- The app says "you" to the user. It says "we" once, on the home screen.
- The home screen's greeting is the one place with a little play in it. It
  is picked by the local hour from a few lines for each part of the day
  (`greeting.rs`), and the next one comes round each time a new chat is
  opened. Each is at most 39 characters so it stays on one line, ends in a
  full stop or a question mark, never an exclamation, and may borrow from
  the polar theme now and then.
  It does not say "I".
- A harness's things keep the harness's names: "Claude Code", a model's
  display name. The app's own ideas use the app's words, the same on every
  harness: the four permission modes and the reasoning levels.
- Use the ellipsis character, not three full stops. No emoji.
- Paths, commands and code are shown exactly as they are, in mono.
- What the panel offers is named for what it is: "Terminal", "Browser".
  The panel itself is not named in the window; the empty panel says "Open
  beside this chat". The menu bar says "Toggle Panel". The address field
  says "Search or enter an address".

## Where the app does not match yet

Known differences between this guide and the app as of 2026-12-21. Remove
an entry when it is fixed.

1. **The app is not bundled.** The Dock icon is set by the app when it
   starts (`dock_icon.rs`), so it appears only while the app runs, and
   Finder has no icon to show. `AppIcon.icns` is ready for a bundle.
2. **Reduced motion is not read from the system.** GPUI holds the turning
   mark still when `App::reduce_motion` is set, but nothing sets it from
   the macOS setting.
3. **Focus is not drawn.** The pickers and menus have no keyboard control
   yet, so there is nothing for the focus rule to show.
