# Polar Code design language

How Polar Code looks, moves and speaks, and why. Use it when adding or
changing anything a person sees.

It sits beside two other files. `AGENTS.md` holds the rules of the code
(where widgets live, how colors are read, what a test enforces). This file
holds the taste those rules serve. `crates/app/src/theme.rs` holds the color
values the app draws with; the tables here record their roles, and when a
value differs, `theme.rs` is right and this file needs updating.

The app follows it, apart from the few places the last section lists.

<p>
  <img src="crates/app/assets/brand/app-icon.png" width="128" alt="The Polar Code app icon">
</p>

## The idea

Most of an iceberg is under the water. What shows is small, still and easy
to read; what holds it up is out of sight, and there whenever you look.

Polar Code treats a harness's work the same way. The answer stands above the
line. The thoughts, commands and files that made it are folded beneath it,
one click away. Harnesses, models and tools differ and keep changing; what
is above the line keeps one form, whichever harness a chat runs on.

## Principles

1. **Still.** The chrome does not move, glow or ask for attention. Motion
   and strong color mean something is happening or something needs you.
   If neither is true, the window is at rest.
2. **One light.** The app's own surfaces and ink are neutral grays with a
   trace of blue, never cream or brown, so the window looks crisp and the
   light one airy. Amber is the one strong color
   the app owns, like a lit window, and it means something wants you. A link is
   blue, because that is what people know a link by. Any
   other strong color belongs to someone else (a harness's logo, an image a
   tool returned) or reports a status.
3. **The transcript is the content.** Chrome is muted and narrow so that
   what the model wrote and what the tools did is the brightest and widest
   thing in view.
4. **Plain.** A state is a word in a color, not a badge with an icon. A
   control says what it does in the words a person would use. Nothing is
   decorated, apart from the one scene behind the home screen.
5. **Honest.** The window shows what the harness can do and no more, and
   says what happened in the harness's terms when something fails. Danger
   is written in red where the choice is made, never softened or tucked
   away.

## The mark

<p>
  <img src="crates/app/assets/brand/construction.svg" width="420" alt="How the mark is constructed">
</p>

An iceberg. The tip is a solid peak. Below the waterline the ice is lines of
text, each shorter than the last.

The mark and the app icon are the same drawing at two sizes. The mark goes
in the window, beside the name, and anywhere under about 64 px. It has three
lines; the icon has room for four.

### Geometry

On the 24-unit grid the icons use.

| Part | Rule |
| --- | --- |
| Tip | A peak left of center and a lower shoulder to its right, 13 wide and 7.5 high, with corners rounded by a 1-unit stroke. |
| Waterline | Empty space at 10.5. It is never drawn. |
| Lines | 2.25 thick with round ends, 1.5 apart: 21, 14.25 and 7.5 long. |
| Offset | The second line sits a little left of center, so the lines read as text and not as a funnel. |

Every vertical measure is a multiple of 0.75, which is one device pixel at
16 px on a Retina display, so the lines stay sharp there.

### Files

All in `crates/app/assets/brand/`. They were drawn for this project and are
under its MIT license.

| File | Use |
| --- | --- |
| `mark.svg` | One color, drawn by `ui::mark` and tinted by `.text_color`. |
| `mark-tip.svg`, `mark-lines.svg` | The same mark in two parts, stacked by `ui::working` so that only the lines pulse. Together they must match `mark.svg`. |
| `mark-dark.svg` | Two colors, for a dark background. |
| `mark-light.svg` | Two colors, for a light background. |
| `app-icon.svg` | The app icon, 1024 square. The source for the two files below. |
| `app-icon.png` | The app icon rendered at 1024. |
| `AppIcon.icns` | The macOS icon, 16 to 1024. |
| `construction.svg` | The diagram above. |

### Color

| Where | Lines | Tip |
| --- | --- | --- |
| Dark background | `accent` `#f2b84b` | `text` `#eeeef0` |
| Light background | `accent` `#865400` | `text` `#1c1c1f` |
| One color | the color of the text beside it | the same |

The two-color mark follows the palette. If `accent` or `text` changes in
`theme.rs`, change `mark-dark.svg` and `mark-light.svg` to match. In the
window the mark is one color, because there accent means something.

### The app icon

The iceberg at night, inside the macOS icon shape: an 824 square with a 186
corner radius, centered on a 1024 canvas.

- **The tip** is flat and has two tones, a lit side and a shaded one.
- **The lines** are amber, as if lit from inside, and darken with depth.
- **The sky and the water** are two flat neutral charcoals. Where they meet is
  the waterline.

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

- Leave clear space of 3 units, an eighth of its size, on every side.
- Do not draw the mark smaller than 16 px, apart from `ui::working` on a
  12 px status line, where a word always stands beside it or the row says
  what is running.
- The name is "Polar Code": two words, both capitalized. Beside the mark it
  is set in the UI font at Medium weight, 8 from the mark, as a label is
  from its icon. In the window both are in `text`. There is no drawn
  wordmark. `polar-code` is the package and the binary, not the
  name.
- The app icon is used whole, in its rounded square.
- The mark is never rotated, mirrored, outlined, given a speech bubble or
  a drawn waterline. The one change it takes is its lines pulsing to show
  work (see Motion).

## Color

Two palettes, dark and light, with the same roles. Read them through the
functions in `theme.rs`; never write a hex value in a view.

| Role | Dark | Light | What it is for |
| --- | --- | --- | --- |
| `sidebar` | `#0f0f10` | `#f5f5f6` | The deepest layer: the sidebar. |
| `background` | `#161617` | `#fcfcfd` | The page: the transcript, the home screen, a modal panel. |
| `surface` | `#1e1e20` | `#ffffff` | Something placed on the page: the composer, a tool card, a menu. |
| `border` | `#333336` | `#e0e0e3` | Every hairline. |
| `text` | `#eeeef0` | `#1c1c1f` | What is read. |
| `muted` | `#9c9ca1` | `#626267` | What is glanced at: labels, details, resting icons, tool input and output. |
| `hover` | `#1b1b1d` | `#ededef` | A row under the pointer. |
| `selected` | `#28282b` | `#e3e3e6` | The current row. |
| `selection` | `#3f3524` | `#f0dfb8` | Text you selected, in the composer and the terminal. |
| `button` | `#2a2a2d` | `#ededef` | A resting button, a track, a control under the pointer. |
| `button_hover` | `#353539` | `#dedee1` | A button under the pointer. |
| `user_bubble` | `#2e2e32` | `#f0f0f2` | What the user said. |
| `bubble_selection` | `#6e5526` | `#e2c27c` | Text you selected in your own message, where `selection` would not show. |
| `accent` | `#f2b84b` | `#865400` | Yours to act on. |
| `aurora` | `#b4b8f0` | `#5556b0` | The harness's own default. |
| `link` | `#6cb2ff` | `#0a5fce` | A link in a reply or a document, and a path that opens a file. |
| `success` | `#8ccb86` | `#2b6e2f` | It worked. A reply not opened yet. Added lines. |
| `danger` | `#f47f75` | `#b83227` | It failed, was denied, or is risky. Removed lines. |
| `added` | `#1c2a1a` | `#e6f2df` | Behind an added line. |
| `removed` | `#331d1a` | `#fae4df` | Behind a removed line. |
| `scrim` | black at 55% | black at 25% | Over the window, under a modal. |
| `image_scrim` | black at 80% | black at 80% | Over the window, under a full image. What stands on it is white (`on_image_scrim`). |
| `image_highlight` | `text` at 8% | `text` at 8% | Over an image under the pointer. |

The scene behind the home screen has five shades of its own, read through
`theme::scene_glow()` and its siblings and used for nothing else. `glow` is
the moon in dark and the sun in light. The sun is
the one warm shade among them. A tall message can push the pickers down over the
scene, so a test holds the text drawn there to the contrast floor on all
five.

| Scene | Dark | Light |
| --- | --- | --- |
| `glow` | `#2f2f31` | `#f5ecdb` |
| `range` | `#1b1b1c` | `#f3f3f4` |
| `water` | `#111112` | `#f7f7f8` |
| `ice` | `#2a2a2c` | `#e9e9eb` |
| `shade` | `#222224` | `#e0e0e3` |

On the sidebar's glass, four roles use a stronger shade, because the desktop
can be any color. Read them through `theme::sidebar_muted()` and its
siblings, which give the usual color when there is no glass. A test holds
them to the contrast floor over the lightest and darkest the glass gets,
measured over plain white, black, yellow and blue desktops.

| Role on glass | Dark | Light |
| --- | --- | --- |
| `muted` | `#b6b6bc` | `#47474c` |
| `accent` | `#f2b84b` | `#6b4300` |
| `success` | `#8ccb86` | `#205524` |
| `danger` | `#f89a91` | `#8f241b` |

### Rules

- **Accent means "yours".** It marks the one thing waiting on the user or
  chosen by them: the send button, the border of a request, "Needs your
  answer", "needs approval", the check beside the current choice.
  It is never decoration, and never a heading or an icon at rest.
- **Aurora means "theirs by default".** It marks what a harness does when
  nothing is chosen: the word "Default" beside a model, and the stop for a
  model's default level on a slider. It is the one color beside accent
  that is not a status, so it is used for nothing else. It is a soft
  periwinkle, far from amber, so it cannot be taken for accent. On a fill
  of `text` (the filled part of a slider) use the other palette's aurora,
  `theme::aurora_on_text`, which is the one that shows there.
- **Link means "this opens something".** It is for words inside text that a
  model or a file wrote. The app's own controls, such as the title of a chat's
  parent, are not drawn in it.
- **One accent fill per screen.** Only the primary round button is filled
  with accent. Everything else that uses accent is a line or a word: a
  switch that is on has an accent outline and knob, not a filled track.
- **Layers are told apart by lightness, then by a border.** In the dark
  palette a higher layer is lighter. Neighbouring layers differ by very
  little, so a surface on the page always carries a 1 px border.
- **Status is a colored word.** `muted` for running and cancelled,
  `success` for done, `danger` for failed and denied, `accent` for waiting
  on you. No status gets a filled pill, and no status is shown by color
  alone: the word is always there.
- **Danger is for consequences.** Red text marks a failure, a choice that
  removes a safeguard, such as full access in the permission menu, or one
  that cannot be undone, such as Delete or editing a sent message. A
  control showing a choice already made stays `muted`, full access
  included. It is not for emphasis.
- **Theirs keeps its color.** A harness's logo is drawn in its own colors
  through `ui::harness_logo`. Claude's orange
  is near accent, so a logo never stands where accent would mean something.
- **The terminal's 16 colors are theirs.** Programs choose them, so in
  a terminal a color carries none of the meanings above. Each palette has
  its own set (`theme::ansi`), tuned to sit with the neutral ground: the
  normal colors are soft, the bright ones lighter in the dark palette and
  darker in the light one, where lighter would wash out. Bright black is a
  touch lighter than `muted` in the dark palette and darker in the light
  one, because shells use it for dim text that must still read on a
  selection.

  | | Black | Red | Green | Yellow | Blue | Magenta | Cyan | White |
  | --- | --- | --- | --- | --- | --- | --- | --- | --- |
  | Dark | `#2a2a2d` | `#f58a80` | `#8fcf8a` | `#e5c07b` | `#8fb4f5` | `#d0a6f0` | `#7fd0cc` | `#cbcbd0` |
  | Dark bright | `#a4a4aa` | `#ff9f96` | `#acdfa6` | `#f2d699` | `#b0caff` | `#e0c5fa` | `#a6e3df` | `#eeeef0` |
  | Light | `#1c1c1f` | `#ae3326` | `#2f6b2c` | `#7a5200` | `#2a5bb0` | `#863f9e` | `#0b6668` | `#d2d2d6` |
  | Light bright | `#55555a` | `#a12f23` | `#2a5f27` | `#704b00` | `#24509c` | `#743688` | `#0a5a5c` | `#ededef` |
- **A new color goes in both palettes** and gets a row in the table above.
  Before adding one, check that an existing role does not already say it.

### Contrast

Text meets 4.5:1 against whatever it sits on, in both palettes, including
`muted` on `button` and `selected`. It does not on `button_hover`, so `muted`
text on a button turns `text` under the pointer. Lines and shapes that carry
meaning, such as an accent border, meet 3:1. `border` is exempt: it separates,
and nothing depends on seeing it.

A test in `theme.rs` holds the palettes to the 4.5:1 floor. It lists which
role is drawn on which ground; a color that starts carrying text somewhere
new gets that pairing added there. One holds the focus border to 3:1 on every
fill a control can have. Another holds every terminal color to
the floor on the page and on `selection`, apart from the ones that serve
as a ground in that palette: black in the dark one, white and bright white
in the light one.

## Type

Two families. The UI font is the system's (San Francisco on macOS); the app
names none and lets GPUI choose. The mono font is `theme::MONO_FONT`,
Menlo. The Quran's Arabic alone is set in quran.com's fonts, which
`ui::mushaf_text` draws. The greeting was in a serif for a while and looked
cheap: it is in the UI font like everything else, only larger.

| Size | Weight | Used for |
| --- | --- | --- |
| 28 | Regular | The greeting on the home screen. Nothing else. `theme::GREETING_SIZE`. |
| 17.5 | Medium | The title of a screen or panel, such as Settings. How much of a limit is left, on the usage screen. |
| 15 | Regular | Replies, the user's messages and the composer, all on 21 px lines. `theme::PROSE_SIZE`, `theme::PROSE_LINE_HEIGHT`. |
| 14 | Regular | Thoughts, steps of work, a plan, a document in the panel, a request's question, the title of the open chat, the name of a setting. `theme::TEXT_SIZE`. |
| 13 | Regular | Controls, menus, fields of one line, sidebar rows, descriptions. `theme::LABEL_SIZE`. |
| 12 | Regular | The status line under a title, menu headings and descriptions, tool output, diffs, the terminal (on 16 px lines). `theme::SMALL_SIZE`. |

Text is drawn with the strokes the font has. macOS can thicken them ("font
smoothing"), and GPUI does so by default, more the lighter the text. On a dark
ground and a display that is not Retina that lays down almost a quarter more ink
and makes the page glare, though the colors are the same. `ui::init` turns it
off. If text feels too heavy or too faint, look there before changing `text`.

Nothing is smaller than 12. GPUI's own `text_sm` and `text_xs` are 12.25 and
10.5 px here (see Space and layout), so a test keeps them out of the app.

- Two weights: Regular and Medium. Medium names a thing: the app, the open
  chat, a tool, the question in a request, "Thinking". Bold appears only
  where a model's markdown asks for it.
- The conversation is a step larger than what surrounds it, and that size, not
  letter-spacing, is what makes it feel open. Its paragraphs are 11 px apart.
  Thoughts have a line height of 1.5. Controls keep the default.
- Mono is for what a machine wrote or will read exactly: commands, paths,
  tool input and output, diffs, code. It is never used for style.
- Text is left-aligned, and Arabic right-aligned. Centering is for the home
  screen and the basmala alone.
- Emphasis comes from color (`text` against `muted`) before weight, and
  from weight before size. No underlines except links, no capitals, no
  letter-spacing.

## Space and layout

Spacing is in steps of 4 px. The steps in use are 2, 4, 6, 8, 12, 16, 24
and 32.

The steps and the size of round buttons are GPUI's own
(`px_3`, `size_8`), which it counts in rems. The app's rem is
`theme::TEXT_SIZE`, 14 px and not 16, so the window shows them at seven eighths
of the number in this guide: a step of 8 is 7 px, a round button of 32 is 28 px. Text
sizes, icon sizes, radii, and measures the code gives with `px(..)`, are as written.

| Step | Where |
| --- | --- |
| 2 | Between rows in a list. Around a segment inside its track. |
| 4 | Between controls in a group. Around the rows of a menu. |
| 6 | Above and below the text of a button or a card's header. |
| 8 | Between an icon and its label, between buttons, between stacked cards. Above and below a list row. |
| 12 | Left and right of text inside a button, a row or a card. |
| 16 | Between transcript rows. |
| 12 | The gutter either side of the composer. The transcript is 20 further in. |
| 32 | The padding of a modal panel. |

Fixed measures:

| Thing | Size |
| --- | --- |
| Window | 660 by 480 at least: the narrowest sidebar beside the narrowest page |
| Sidebar | 260 wide by default; dragged from 240 to 480 |
| Panel | 480 wide by default; dragged from 320 to 960 |
| Title bar | 48 high |
| Composer in a chat | 768 at most, centered; on a narrower page, all of it but the gutters. Requests, subagents, background work and waiting messages share it |
| Transcript column | 728 at most, centered: 20 narrower than the composer on each side |
| Home column | 570 |
| The user's bubble | 80% of the column at most |
| Menu | 200 to 300 wide |
| Menu with a search | 320 or 380 wide, and as high as the longest list of models |
| Menu of chats to mention | 360 wide |
| A subagent's row in the sidebar | 28 high |
| Modal panel | 80% of the window, 860 by 640 at most |
| The Quran, enlarged | 80% of the window's width, 860 at most, and 90% of its height |
| Confirmation | 380 wide |
| Attachment | 48 high, 240 wide at most |
| An attached image in the transcript | 320 by 240 at most, never enlarged |
| An image a tool returned | 480 by 320 at most, never enlarged |
| An image in a reply | As wide as the column at most, never enlarged |
| A full image | As large as the window allows with 48 on every side, enlarged if it is smaller |
| Round button | 32 |
| Icon | 20, or 16 and 14 where [Icons](#icons) says so |

The transcript column is the measure of the app. A new screen lines up with
it or with the home column rather than choosing a width of its own.

## Shape

**Round ends, plain lines.** The mark's lines end in round caps, and
so do the icons. Corners are rounded, never cut or squared.

**Radius grows with what a thing holds.**

| Radius | What |
| --- | --- |
| 5 | What sits inside a control: a key hint, a tab's close button, an attachment's image, a path in a reply. `theme::SMALL_RADIUS`. |
| 8 | A control, a row, a field, a tab. `theme::CONTROL_RADIUS`. |
| 10 | A card in the page: a tool card, a request, an attachment, a code block, an image. The track of a segmented control. `theme::CARD_RADIUS`. |
| 14 | The composer, a menu, a modal panel, the user's bubble, the sidebar's card. `theme::PANEL_RADIUS`. |
| Full | A round button, a dot. |

A thing never has a larger radius than the thing that holds it.

**Borders.** Always 1 px, always `border`, except the accent border of a
request. A 2 px rule down the left marks an aside: reasoning, a quotation.

**Depth.** Three layers rest on one another with no shadow: sidebar, page,
surface. Only what floats over the window casts one: a menu, a modal,
a tooltip and the hidden sidebar when it slides out, with `shadow_lg`, a
border (but for the tooltip), and for a modal the scrim. No surface in the window carries a gradient, and nothing
is translucent or blurred except the sidebar's glass.

**Glass** (`glass.rs`). On macOS 26 and later the sidebar, while it is
shown, is a card of the system's Liquid Glass (`NSGlassEffectView`) that the
desktop shows through: inset 6 in the page's `background`, radius 14, with
`sidebar` over it at 55%. It follows the app's theme, not the system's. It
is the only glass in the app. The sidebar is plain `sidebar` with a hairline
instead when it slides out over the page, because the glass cannot blur the
page; when "Reduce transparency" is on; and on an older system.

**Dots.** The app's smallest shape is a filled circle, for
a position on a scale, such as the reasoning level, with the chosen one
larger. Use a dot where a quantity has a few fixed steps.

## Icons

- Drawn on a 24 grid with a 1.75-unit stroke, round caps and round joins, and
  no fill, apart from a dot where the drawing needs one. Keep the drawing
  within the middle 16 units. A narrow one, such as the microphone, may be 18
  high, or it looks smaller than the icons beside it.
- Three sizes, in real pixels. `theme::ICON_SIZE`, 20, is the usual one:
  alone in a button, or beside 13 or 14 px text with a gap of 8.
  `COMPACT_ICON_SIZE`, 16, is for a 24 px button, a panel tab, a check in a
  menu and a file's path in a step. `SMALL_ICON_SIZE`, 14, is for a chevron,
  a close button inside something else, and an icon beside 12 px text.
- A harness's logo is 16, and 14 on a chat's row. The mark on a 12 px status
  line is 12.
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
  over the page as a card, inset 6 with radius 14 and a shadow, on a
  critically damped spring over 250 ms. It slides back in 150 ms on an
  ease, after the pointer has been off it for 150 ms. Leaving the window
  past the left edge keeps it out, because that is the pointer overshooting
  the edge, not leaving. Hiding it with the pointer already at the edge
  does not bring it straight back: the pointer must move away first. The
  timings are Zen browser's (compact mode), which is open source and
  tuned for this.
- Text from a model appears as it arrives. It is not typed out or faded in.
- A menu opens and closes at once.
- **Work is shown under the water.** The one looping animation is the mark
  with its lines dimming to a quarter and back, every 1.8 seconds, eased at
  both ends. The tip stays still. It appears while a harness
  is working: before what it is doing now at the end of the transcript, and
  beside the word "Diving…" on the chat's row in the sidebar. It also takes the place of a browser tab's
  icon while the agent is using that page, and marks the step a plan is on. It is in
  `muted`, like the word, but in a plan in `text`, like the step.
  It is not shown while a request is open, because then the harness is
  waiting, not working, and the request's accent border says so.
- With reduced motion the mark stays still and the word beside it carries
  the meaning.

## Components

Each exists once, in `crates/app/src/ui/` or the file named, and is reused
rather than redrawn.

**Button** (`ui::button`). `button` fill, `button_hover` under the pointer,
radius 8, 13 px text, padding 12 by 6. Buttons are neutral: the answer to a
request is not colored by whether it allows or denies.

**Round button** (`ui::round_button`). A 32 px circle holding one icon.
The prominent form is filled with `accent` and its icon is drawn in
`background`; a screen has one, and it sends. The plain form uses `button`.
While a harness works, Stop is alone. With something written, Send stands at
its left, and Stop keeps its place, so it never moves under the pointer. Send does
with the message what the setting says. At its left stands a button with a word, as
high as the round ones and with round ends, that does the other for this one
message: "Queue" where messages are steered, "Steer" where they are queued. It is
there only while a turn runs that can take a message, and its tooltip names
Cmd+Return.

**Quiet button** (`ui::quiet_icon_button`). An icon and a label in `muted`
with no fill. Under the pointer it gains the `hover` fill and `text`. For
"New chat" in the sidebar and for what the panel can do with the thing open
in it.

**Sidebar's bottom row.** Settings, Usage and Quran, in that order, are 28 px
icon buttons on one line, 8 apart, from the left. They have no label; the
tooltip names them. Their icons line up with the one of "New chat". Updates comes
last and is there only while a harness has a newer version, so nothing else moves
when it appears. It stays `muted`: an update can wait.

**Picker** (`composer::picker`). A label, an optional detail in `muted`,
and a chevron, with no fill until the pointer is over it. It opens a menu.
The pickers under the composer sit outside its frame, right-aligned.

**Menu with a search** (`search_menu.rs`). What the model and the repo picker
open: a panel built like a menu, whose size stays the same while it is searched
or another harness is looked at, so nothing moves. The model picker's is 380 wide
and as high as the longest list of models any harness has, up to six rows, past
which the list scrolls. The repo picker's is 320 wide and as high as the model
picker's, so the two next to each other open alike, and at least three rows high. A 36 px search field,
"Search models" or "Search repos", stands over a hairline, and the list under
it takes the room that is left and scrolls. It opens at the current choice with
the keyboard in the field, which has no accent border because nothing else in
the panel takes typing. A model is found by the words in its name or its id, a
repo by its name. An empty list says "No models found" or "No repos found". Up
and Down move the `button` fill, Return picks and closes, Escape closes, and the
composer has the keyboard again. The model picker has the reasoning slider and
the model's switches on one line of 36 px under another hairline; the switches go
on a line of their own when they do not fit. With more than one harness their logos stand in a
rail at its left, on the home screen and in a chat alike. A model's coding score, a
number from 0 to 100, stands in 12 px `muted` at the right of its row, before the
check; a model without a known score has nothing there. The row's tooltip says what
the number means. While any model in the menu has a score, "Coding scores by Artificial
Analysis" stands in a 24 px line of 12 px `muted` under the list, at the right, and
opens their site. Looking at another
harness changes nothing until one of its models is picked. The model that names
chats is picked in the same menu in Settings: every harness that can name one is in
the rail, whatever the chats run on, with no reasoning levels or scores, and "Off" stands
at its foot, under a hairline, with what it means in `muted`.

With other machines in Settings, the machine picker comes before all the others:
"Any machine", then "This Mac", then the machines by name, in `text`. "Any machine"
has "Starts where there is the most room." under it. A machine's row says how busy
it was when the menu opened: "3 of 8 cores busy, 11 GB of memory free." Until that
is known for the first time it says "Measuring how busy it is…", so that the rows do
not move under the pointer. One that
cannot be reached says why instead and can still be picked. The line under the
greeting then says so too, in the interface font and not in mono, since it is no
path. "Add a machine…" ends the menu. Without other machines there is no such picker.

With "Any machine" the picker says only that, never the machine it will be, because
that is settled when the message is sent. The repo picker then offers "No repo" and the
repos in the base folder of every connected machine, and nothing that only one machine
has: not a base folder itself, no folder elsewhere and no "Choose folder…". The other
pickers and the line under the greeting show one machine that has the repo. In the menu, a machine that cannot take the chat as
it is chosen says what is missing instead of how busy it is: "radio is not there."
While the machines are asked, "Looking for the machine with the most room…" stands
under the pickers in 13 px `muted`, as "Starting on pc…" does after it.

A repo picked in the base folder stays when another machine is picked by name. If the other machine lacks it, the
line under the greeting says "Will be copied to pc". If it has it, a switch, "From
this Mac", stands where "New worktree" does, and the line says "New worktree from main
on this Mac". The repo menu lists this Mac's repos that the machine lacks after its
own, with "Copied from this Mac" beside them in 12 px `muted`. While a repo is copied,
"Copying radio to pc…" stands under the composer in `muted`, with "Cancel" beside it.

**What goes along.** Asked only if there are uncommitted changes or files that
`.worktreeinclude` names, in the frame of the other questions: "Send radio to pc?",
what the machine gets, the files by name, and a switch for each kind. Uncommitted
changes are off and ignored files on. Nothing is destroyed, so "Send" is an ordinary
button and not a `danger` one.

On the home screen the repo picker comes first after it: "No repo" in `muted`, or the
folder's name in `text`. It starts on the last chat's choice. "No repo" tops its
menu, with "A folder of its own" beside it in 12 px `muted`. The base folder is next,
with "The folder that holds them all", and then every other folder by name. One that
is not in the base folder has the folder it lies in beside it, of which only the end
is shown if it is long. "Choose folder…" is last and opens macOS's own dialog; a
menu for another machine has no such row. A long repo name is cut short so that the row stays as wide as the
composer. The path under the greeting
follows the choice, and with no repo it says where the chat's folder will be made:
"New folder in ~/polar-code". With nothing but "No repo" to offer, which only
another machine can have, the picker is not drawn.
A repo that uses git has the switch "New worktree" after its picker, off for
every new chat. On, the line under the greeting says where the worktree starts
instead of the path: "New worktree from main", and ", without the uncommitted
changes" if there are any. Sending opens the chat at once and leaves the home
screen free for another one. If starting fails, the reason stands under the
pickers in 13 px `danger`, as wide as the composer.

**Slider** (`ui::slider`). A 150 by 20 `button` track, filled with `text`
up to a 16 px knob, with a 4 px dot at each stop. The model's default level
is an 8 px `aurora` dot. When the knob rests on it, the knob itself is
filled with `aurora` inside a 2 px `background` ring; anywhere else the
knob is `background` with a 2 px `text` ring. The arrow keys move it a stop.
A model whose own level the harness has no name for, as with OpenCode, has a first
stop that leaves the level to the model: "Auto". It carries the `aurora` dot, being
what the harness does when nothing is chosen, and the picker then names no level.

**Switch** (`ui::switch`). A 12 px label, then a 26 by 16 track with a 1 px
outline and no fill, holding a 10 px knob, for an option that is on or off:
one a harness declares, or "New worktree". Off, the knob is at the left and
label, outline and knob are `muted`. On, the knob is at the right, outline and
knob are `accent` and the label is `text`.

**Menu of chats to mention** (`chat_menu.rs`). Typing `@` at the start of a word
opens a menu above the composer, 360 wide, with up to eight chats: those whose
title has the words typed after the `@`, the ones that are not completed first,
then by their last activity. A row is `Icon::Chat` in `muted`, the title, and "completed" in 12 px `muted`
where that is so. Up and Down move the `button` fill, Return, Tab and a click
pick, Escape closes it until the next `@`, and the keyboard never leaves the
text. A picked chat's title stands in the text in quotation marks, and the chat
is attached. With no match there is no menu.

**Menu** (`ui::menu`). `surface`, a border, radius 14, a shadow, 4 of
padding. A row has radius 8 and takes the `button` fill under the pointer.
The current choice carries an accent check at the right edge. A row may
have a one-line description in 12 px `muted`, and a menu may have a heading
in the same style. A row may start with a 16 px icon, and end with its shortcut in
12 px `muted`. A row of another kind than those above it has a hairline over it. A
risky row has `danger` text. A menu opened by a right
click has its top-left corner at the pointer. Past 320 high its rows scroll
under the heading.

**Permission mode.** Each mode has an icon, in its menu and on the picker: a question
mark for "Ask for approval", a pencil for "Accept edits", a shield for "Approve for
me", a list of steps for "Plan only" and an open lock for "Full access". In the menu
the lock is `danger` like its word. On the picker it is `muted` like the others, here
and in Settings, because there it shows a choice already made. Where a harness still
asks in full access, the row's description says when. A chat in full access says it
too, above its first message: the lock at 14, then "Full access." and the harness's
sentence, in 12 px `muted` on 18 px lines. It scrolls away with the transcript and
goes when the chat leaves full access. The home screen does not say it.

**Confirmation.** Asked before a choice that cannot be undone. A modal: the
scrim, then a 380 wide panel in `background` with a border, radius 14, a
shadow and 24 of padding. The question in Medium names the thing and ends
with a question mark ("Delete “Second”?", "Edit this message?"); under it,
one or two sentences in `muted` say what will happen. The buttons sit at the bottom right: "Cancel",
then the action, which is `danger` text on the `button` fill and takes the
`removed` fill under the pointer. Escape or a press on the scrim cancels;
Return does the action until Tab has moved to a button, and from then on
presses that button. The keyboard stays in it, as in a modal. Deleting a
chat with a worktree adds a paragraph on what happens to the worktree and why, and "Keep worktree" between the two buttons
unless it stays anyway. If the worktree was put away already, the
paragraph is there only when its branch stays, and there is no "Keep worktree". Deleting a chat with subagents says that they stay, as
chats of their own. Deleting a chat with a folder of its own names the folder and
says that it goes too only if it is empty.

**Renaming a chat.** "Rename…" opens the panel of a confirmation, titled "Rename this
chat". In place of the sentences is a field of one line, 32 high, with the name it has,
selected. The buttons are "Cancel" and "Rename", neither in `danger`, because nothing
is lost. Return in the field renames, Escape or a press on the scrim cancels, and with
an empty field nothing happens.

**Polar scene** (`ui::polar_scene`). The one picture in the app, along the
bottom of the home screen: a low sun or a crescent moon, a far range, three
icebergs and still water. It tells the idea above: under the waterline the
ice is lines, each shorter than the last. The dark palette has the moon,
clear of the range, and the light one the sun, half behind it. It is flat,
with a lit and a shaded side to the ice and corners rounded a little, and it
never moves. It takes the bottom 34% of the page, 360 at most, and the page's
`background` is its sky. The icebergs and the sun or moon keep their share of
the width, so a wider page spreads them out and does not stretch them. It
stays fainter than anything written on it, uses no accent, and takes no
clicks. A chat has no scene, because the transcript is the content there. It
is not the mark, and the mark is never cut from it.

**Segmented control.** A `button` track with radius 10 and 2 of padding. The
chosen segment is `surface` with `text`; the others are `muted`. For two to
four exclusive choices that fit on a line. In a toolbar the segments can be 16 px
icons with their names in tooltips (`ui::icon_segments`).

**Composer** (`composer::frame`). `surface`, a border, radius 14. The input
grows with its text up to eight rows. In a chat it starts as a single line,
46 high: the paperclip, the text, the microphone and the round button. Once the
text does not fit between them, or has a line break, an attachment, or a line
about dictation, the text takes the full width and the buttons move to a foot
under it. It goes back to one line when that is over. The buttons keep their
places as it grows. On the home screen it always has its foot. The foot is one row, 32 high, with
a paperclip (`Icon::Paperclip`) at the left that opens the file picker, and
at the right the microphone and then the round button. It shows no status
of the harness: what that is doing is shown in the transcript. What is attached sits above the text, in
a row that wraps; why something could not be attached is a line of `danger`
text under it. While files are dragged over the page, anywhere on it, the
frame's border is `accent` and "Drop to attach" in `accent` stands beside
the paperclip, in place of the text while the composer is one line. Nothing else on the page changes.

**Mark of a pasted image.** An image that is pasted into a text that has already
begun leaves "Image 1" where the cursor was: one piece in the text, in a hairline
border, that the cursor steps over and Delete takes out whole. The number is the
image's place among those attached, and follows when one is taken away. Taking out
the image takes out its mark; taking out the mark leaves the image. With nothing
written there is no mark, because the image is then not about a place. In the sent
message it reads "[Image 1]".

**Dictation.** The microphone (`Icon::Microphone`, `ui::icon_switch`) is a 28
px switch, not a second round button: `muted` with no fill when off, `accent`
on the `button` fill when on. It keeps its icon and its place, because the
round button beside it may be showing Stop for the harness. While it is on, one
line of `muted` text under the message says what is happening: first how to
end it, then the words as they are heard, the newest 240 characters of them.
They become `text` when they are in the message. Nothing pulses or shows a
sound level. What went wrong is a line of `danger` text in the same place.

**Waiting messages.** What was sent while a harness works and has not been
read stands between any request and the composer: one `surface` box with a
border and radius 10, a 32 px row for each message, cut to one line. Past 178
high it scrolls. A small `Icon::Paperclip` in `muted` leads a message with
attachments. A message on its way into the turn says "steering" in `muted`. A harness
reads it between two steps; where a shell command is in the way, Claude Code is asked
to let it run on as background work, so the message is not kept waiting for it.
Any other has a small button, "Steer" while the harness works and "Send" when
it does not, then edit and remove as 24 px icon buttons. Edit puts the
message back in the composer. When the queue is paused, a first line in
`muted` says so and how to go on. A message leaves the box when it appears in
the transcript, where it looks like any other.

**Background work.** What a harness left running after its turn, in a box
like the waiting messages', above it. A row has the harness's own name for the
work, cut at the end, "running in background" in `muted`, and a small "Stop"
button. There is no working mark: the harness is not working, and what runs
may be a server that never ends. The row goes when the work ends. A click on
it opens the panel's "Background" tab.

**Subagents** (`family::subagents_box`). The chats this one started, while it
still waits for their reports, in a box like the waiting messages', above the
background work and in the order they were started. A row has the harness's logo,
the chat's title, what it runs on in `muted`, cut at 220, and how it stands: the working
mark, "needs your answer" in `accent`, "done", "stopped" or "cut off" in
`muted`, or "failed" in `danger`. Where there is no room for all of it, what it
runs on gives way first. One that works or asks has a small "Stop". A click on a
row opens that chat in the panel. The box goes when the reports arrive.

**Report** (`family::reported_back`). What subagents report is no message of
yours, so it has no bubble. It is one line in `muted`, a disclosure like a step's,
closed until clicked: "“Parser with Opus 5.6” reported back", or "2 chats
reported back". Open, it shows what the agent was told, as markdown, with each
chat's title as a link to it. The turn it starts is drawn like any other.

**Attachment** (`ui::attachment_chip`). A `background` box with a border and
radius 10: a 38 px square of the image, cropped to fill it, or `Icon::File`
in `muted`; then the name, and under it the folder it is in, in 12 px
`muted`, both cut in the middle. A pasted image has no folder; if the
text has marks of images, each image says there which one it is: "Image 1". In the
composer a 14 px close mark takes it out again. Another chat is attached the
same way, with `Icon::Chat`, its title as it is now, and "Chat" under it. In the
transcript a click on it opens that chat.

**User message.** Right-aligned in a `user_bubble` with radius 14. What was
attached stands above the bubble, right-aligned: images first, shown whole
with radius 10, then files as attachments. With no text there is no bubble.
The text can be selected by dragging. Under the message, at its right edge,
is a row of 24 px icon buttons that shows only while the pointer is over the
message or the keyboard is on one of them: copy, which turns into a check for two seconds, and edit
(`Icon::Pencil`). The row always takes its space, so nothing moves when it
appears. Edit is in `border` and does nothing while a turn runs, and is left
out where the chat cannot go back. It asks for confirmation, then the message
returns to the composer, under anything already typed there. A message that
another chat sent has the same bubble, and over it, right-aligned in 13 px
`muted`, a link to that chat: `Icon::Chat` and "From Compare the two parsers".

**Assistant message.** Prose on the page with no box, at the full width of
the column, drawn by `ui::markdown`. A block of code in it is a `surface` box
with a border and radius 10, in 12 px mono on 16 px lines, with 12 of padding.
At its top right is a 24 px copy button, always shown, which turns into a
check for two seconds. A block of shell commands has a second one at its left, "Run
in terminal" (`Icon::Play`). A single line stands level with the buttons, and no
line runs under them. The language is not named.
Under a finished turn's answer, at its left edge, is a row like the one under a
user message: copy, which takes the reply as it was written, in markdown, and
when the turn ended in 12 px `muted`: "Just now", "5 minutes ago", "3 hours
ago", "Yesterday", then days, weeks, months and years. Its tooltip is the date
and time ("Dec 21, 2026, 7:10 PM"). A time under 12 hours old is told in hours,
also across midnight. A reply in a turn that still runs has no row, and one
whose turn was cut off has no time.

**What is happening now.** While a harness works, the transcript ends with one
line in 14 px `muted` that begins with the working mark at 16. It is there from
the moment a message is sent until the turn ends, and not while a request is
open. It never says a thing twice, so what follows the mark depends on what
there is to say:

- *A step*: the line of the running steps itself, under "Work" below. The last
  step stays until the next one starts, because most take less time than
  the thinking between them.
- *A reply being written*: nothing, since the reply is right above it.
- *Neither yet*: "Diving…", so only between a message or a reply and what comes
  next.

After two seconds the time follows: "12s", "1m 4s". It is the time of the whole
turn and does not start again with a step or a reply.

**Plan** (`plan_card.rs`). While a turn runs, the steps the harness means to take
stand as a card under the line that says what is happening now, at the very end
of the transcript: `surface`, a border, radius 10, 14 px text on 20 px lines. A
step that is done has a 16 px check, the one it is on the working mark at 16, and one
still to come an empty 8 px dot, so the state is told by shape and not by color alone.
While a request is open the harness waits, and a filled dot takes the mark's place.
Only the step it is on is in `text`; the others, their marks too, are `muted`. A long step runs on
to more lines. Nothing else in the card moves, and nothing can be pressed. It is there only if the
harness sent a plan, stays while a request is open, and goes when the turn ends:
then the answer is what counts. The call that sent it is not a step of the work.

**Making a worktree.** While a chat's worktree is made, "Making the worktree…"
stands in Diving's place under the message, and in the chat's sidebar row. After
Stop it says "Removing the worktree…". The mark is left out, because no harness
is working. If it is stopped or fails, the message goes back into the chat's
composer, and a failure is told in the problem banner. When a chat's worktree was
put away, its next message says "Making the worktree again…" in the same places.
That it was put away is not announced: only opening a terminal there says so, in
the panel's banner.

**Switching harness.** A pick in a chat shows in the picker at once. Until it
has taken effect a line of 13 px `muted` at the left of the pickers says when it
will: "Codex takes over when this turn ends", then "Codex reads this chat with
your next message". In the transcript a row between two hairlines, in 13 px
`muted` with the new harness's logo, says "Switched from Claude Code to Codex"
above the first message that went to it. It is not there before that message.

**Work.** Everything a harness does on the way to its answer is a step: one
`muted` line with a chevron (`ui::disclosure`), closed until clicked.

- *A thought* reads "Thought" ("Thinking" while it is being written) and
  opens to its text in `muted`.
- *A tool call* is the tool's name in Medium and the first line of its
  input in 12 px mono, cut short with an ellipsis. If the harness sent a
  description of the call ("List the changed files"), that line stands there
  alone instead, in the regular text and as the harness wrote it; the name and
  the input are not shown beside it. A status appears at the
  right only when it is not plain success: the working mark while running,
  "needs approval" or "needs your answer" in `accent`, "failed" or "denied" in `danger`,
  "cancelled". It opens to a `surface` card, radius 10, in 12 px mono: the
  whole input, then a diff or the output under a hairline. Output is at
  most 240 px high and scrolls inside the card. Above a diff stands the path
  of its file with a 16 px `Icon::File` in `muted`; it is underlined under the
  pointer, and a click opens the file in the panel. When the input is that
  same path, it is not written twice.
- *Steps in a row*, with no reply between them, share one line, closed
  until clicked: "Ran 2 commands, read 1 file". A lone step stands for
  itself. While the harness is on them the line names the current step
  instead ("Running" in Medium, then the command in 12 px mono, or the
  description if there is one). At the end of the transcript that is the line
  that says what is happening now: the working mark stands where the chevron
  was, and the time and the chevron follow the words. Otherwise its status is
  at the right. The latest thought stands above it in `muted`,
  at most three lines. Open, the steps hang from a 1 px rule.
- *An image* a tool returned, like one that was attached or is in a reply, opens
  as a full image when it is clicked. It is shown under its step, or under the line its
  step is behind, without opening either.
- *A finished turn's steps* fold under one line: "Worked for 1m 8s", then
  a count of what was done ("ran 2 commands, read 3 files"). Open, the
  steps hang from a 1 px rule, in their groups if replies divide them. The
  answer, an error and a running turn are never folded this way.

**Request.** A `surface` card with an accent border, placed directly above
the composer. The question is in Medium and ends with a question mark. The
answers are buttons in the order the harness gave them. A question's choices
are full-width rows on `button`, one above the other, each with its
description under it in `muted`, which turns `text` under the pointer; a click
answers. When several may be picked,
a click puts an `accent` check at the row's right, and an "Answer" button
under the rows sends them. It is there from the start, at half strength until
something is picked, so that no row moves under the pointer. When the question
also takes typing, a last line in `muted` says so: "Or type your own answer
below."

**Sidebar.** The button that hides and shows it (`Icon::Sidebar`, also
Cmd+S) sits just right of the window buttons and never moves, whether the
sidebar is shown, hidden or sliding out; titles to its right start after
it. The sidebar's right edge can be dragged; a 2 px `muted` line shows
under the pointer and while dragging, and a double click puts the width
back to 260. Wherever it holds nothing to press, it is a title bar: a drag
there moves the window, and a double click does what one on a title bar does.

**Back and forward** (`workspace/visits.rs`). Cmd+[ and Cmd+], "Go Back" and "Go
Forward" in the View menu, and a mouse's side buttons go through the chats, drafts
and blank pages that were on the page, as in a web browser. The window has no
buttons for it: the sidebar's top is "New chat" and the search alone.

**Search.** Under "New chat", a 32 px field with its icon and text in line
with that button's, reading "Search chats". At rest it is as quiet as the
button: no fill, no border, `hover` under the pointer, on glass too, where
its placeholder takes the glass's `muted`. With the keyboard, or
with text in it, it is a `surface` box with radius 8 and a border, which is
`accent` while it has the keyboard; with text it also has a close button. Cmd+K goes to
it, and slides a hidden sidebar out for as long as the field has the
keyboard. While there is text, what it finds takes the place of the chats
and of the snoozed and completed sections, in the same rows: first the chats whose title
has every word, then the ones where a message does, each by latest change of
status, then snoozed and completed chats, found the same way, each under a
12 px `muted` heading, "Snoozed" and "Completed". Snoozed chats keep their own
order.
A chat found by a message shows it in place of its status line, cut to
start just before the match, in `muted` with the found words in `text`; it
opens at that message. Up and Down move an accent border, over a `hover`
fill, along the rows and Return opens that chat, leaving the results to try
another. Escape, the
close button, or a press anywhere but on the field and what it found brings the
list back and gives the keyboard to the composer, or to what was pressed if that
takes it. Once a result is open and the field has let go of the keyboard, only
the close button and Escape in the field do. With nothing to show it says "No chats
found".

**Drafts** (`workspace/drafts.rs`). What was written on the home screen and not
sent stands above "Ready" under "Drafts" and their count, newest first. A row is
28 high: the first line of the text, or the name of what is attached, and its age;
`Icon::Paperclip` in `muted` leads one with attachments. Under the pointer the age
gives way to a close button, "Discard", which asks first, as does "Discard" in the
menu of a right click. A draft gets its row when you leave it, not while it is
first written, so the sidebar does not move under your typing. One that was opened
from its row keeps it, `selected`. Past about a third of the room the list scrolls.
With no drafts nothing is drawn.

**Sidebar sections.** The chats stand in four sections: "Ready", "Running",
"Snoozed" and "Completed". A chat is running while its harness works, and after
that for as long as work it left in the background goes on. It is
ready when it is your turn: the harness finished with nothing left running, failed
with nothing left running, was stopped, or needs your answer. Each heading is 13 px `muted`, all but "Ready" with how many chats
they have, and a section with no chats is not drawn. In each but "Snoozed", the
chat whose status changed last is on top, so one that just finished tops "Ready" whenever it was
started. A chat whose subagent works is running too, and one whose subagent asks
something is ready, because that also waits for you. "Running" is pinned to the bottom, just above "Snoozed" and
"Completed" and under the same hairline, and a long "Ready" scrolls on its own above it. It shows
the two chats that started working last. With more than two its heading is a
disclosure, like "Completed", closed when the app starts: the count tells how
many there are, and open it lists them all, scrolling on its own past about
half of the space it shares with "Ready".

**Sidebar row.** A 13 px title cut short with an ellipsis two thirds of the way along (`ui::title_text`, as in the chat's header), so its start and end both show, with the time
since its status last changed at its right in 12 px `muted`: "now", then minutes, hours and days
("9m", "3h", "2d"). Below, a 12 px status line with the harness's logo at
its right. It is empty unless the chat is working, is waiting on an answer,
or finished a turn while it was not the open chat: then it says "New reply"
in `success`, or "Failed" in `danger`, until the chat is opened. One whose
snooze ran out says "Woke up" in `accent`, because you asked for it back, also
until it is opened. So does one you marked as unread, with "Unread"; if it was open
then, the word stays until you open it again. A harness with no logo shows its name there. `hover` under the
pointer, `selected` when open.
Under the pointer, an open chat's age gives way to a clock (`Icon::Clock`),
which opens the choices for snoozing it, and "Complete" with a check, in 12 px
`muted`. Under the pointer a button takes the `button_hover`
fill, and its word and icon turn `text`: the row under it is already
`hover`, which in the light palette is the same as `button`, so the button
needs the darker step to stand apart. A right click opens a menu with
"Complete", "Snooze…", "Mark as unread", "Rename…", "Copy link" and "Delete" in `danger`,
which asks for confirmation. A snoozed chat's has "Wake" first and no "Snooze…"; a
completed chat's has "Reopen", "Rename…", "Copy link" and "Delete". "Mark as unread" is
left out while the chat works or asks, and when its row already says something new. The keyboard on a row, or on a button in it, shows the
same buttons as the pointer does. A chat that does nothing itself while its
subagents do says so on its status line: "2 subagents working", or "A subagent
needs your answer" in `accent`.

**Subagent's row** (`workspace/families.rs`). A chat that another one started
stands under it, 28 high, on one line: its logo, its title in 13 px and, at the
right, the working mark, one word about it, or its age. The line starts 24 in, and 12 more for each
generation after the first. The words are the shortest that will do, because the title
needs the room: "Asks", "Starting…", "Failed". Under the pointer they give way to
"Complete"; the menu is the one of any row. A subagent is there while it works, asks or has something you
have not seen, and all that are not completed are there while a chat of their
family is open. Otherwise the sidebar lists only the chat you started. If that one is
snoozed or completed, a subagent that wants attention has a row of its own.

**Snoozed chats.** For a chat to come back to later. The clock on its row, or
"Snooze…" in its menu, opens a menu at the pointer: "In 1 hour", "In 3 hours",
"This evening" (6 PM), "Tomorrow" and "Next week" (Monday), both at 9 AM, and
"Until you wake it". Under each is the time it means, with the day when that is
not today. They come soonest first, and one that has passed or means the same
minute as another is left out. The chat then stands in "Snoozed", above
"Completed" and drawn like it: a disclosure with a count, closed when the app
starts. The next to wake is on top. At a row's right is how long it still
sleeps, rounded up to one unit ("in 45m", "in 3h", "in 2d"), or nothing when it
sleeps until woken; under the pointer that gives way to "Wake". It stays there
while its harness works and when a reply comes. It wakes at its time, or sooner
when the harness asks something new, a turn fails, or you write to it or answer
it, and then stands on top of its section. Opening it does not wake it.

**Completed chats.** They leave "Ready" or "Running" for a section pinned to the
bottom of the sidebar, above the row of Settings, Usage and Quran, under a hairline like the one under
"New chat": a disclosure, "Completed" and how many, closed when the app
starts. Open, it grows upward and lists them with the most recently
completed first, in the same rows. "Snoozed" and "Completed" take half the
sidebar's height together at most, and past that each scrolls on its own. A new
message in a completed chat brings it back to "Running", and "Reopen" to the
top of "Ready".

**A chat on another machine.** It looks like any other. Its row has the machine's
name in 12 px `muted` before the harness's logo, and its header has it before the
repo. When the machine cannot be reached, the row says "Not connected" where its
status was, and the header says "pc, not connected". That is a state and not
an error, so it is `muted`. A message that is being sent stands with the queued ones
above the composer, with "sending" in `muted` at its right.

**Settings.** A modal with four sections, one under the other and 24 apart:
"General", "Chats", "Machines" and "Dictation". A section has its name in 13 px
`muted` Medium and, 8 under it, a `surface` card with radius 10 that holds a row for
each setting, with hairlines between the rows. A row has the setting's name in 14 px,
what it does in 13 px `muted` under it, and its control at the right: a segmented
control for two or three choices, a picker with a border for more. "Dictation" has
its field under the words instead, on `background`, as wide as the card. There are
too few settings for tabs, which would show a nearly empty panel each.

**Machines in Settings.** The section has one sentence in 13 px `muted` and then, in
place of one card of rows, a `surface` card with radius 10 for each machine: its name in
Medium with its ssh name and folder in `muted`, then "Install" or "Update" if Polar
Code there is missing or another version, "Try again" if it cannot be reached, and
"Remove". Under it is how it stands, in `danger` with the reason when
there is a problem, and the switch that lets its chats use this Mac's browser. "Add a
machine…" stands below the cards.

**Add a machine.** A dialog that shows one step at a time, with "Back" beside each
step's own button. First a field for the ssh name with "Connect", over the machines in
the user's SSH settings, in a bordered list with radius 10. Then, only where they are
needed: the machine's key in mono on `surface`, with "Trust and connect", and a
question before another version there is replaced. While it works, one `muted` line
says what it does, with "Cancel". Last the folder with the repos: its path in mono, the
folders in it as rows with a folder icon, the agents found there in `muted`, and "Use
this folder". A problem is told in `danger` and leads back to the first step.

**Chat header.** The title in Medium, then a 28 px icon button, `Icon::More`, "More",
which opens the menu of the chat's row in the sidebar right under itself and has the
`button` fill while it is open; then the chat's machine if it is another
one, the chat's repo if it has one, the
branch of its worktree if it has one, and
the harness's logo and what the chat runs on, all in 13 px `muted`, over a
hairline. A chat with a repo on a machine that is connected ends it with a download
icon, "Bring back as a branch". The repo and the branch are each cut short at 200. In a chat that
another one started, that one's title comes first, in `muted` and cut short at
200 too, then a 14 px chevron. It turns `text` under the pointer, and a click goes back
to that chat. The transcript scrolls
under the hairline with no fade. Its first message sits 24 below the
hairline (16 above the row's own 8), and the last row ends 16 above the
row's own bottom space, so scrolled to the end it clears the composer by
32. Both gaps belong to the end rows and scroll away with them.

**Moving through a chat.** Once a chat is longer than the page, a capsule stands at
the transcript's left edge, halfway up: `surface` with a border and round ends, 28
wide, holding two round 22 px buttons one above the other, `Icon::ChevronUp` and
`Icon::ChevronDown` at 14, "Your previous message" and "Your next message". Each
puts one of your own messages at the top of the page, counted from what is at the
top now. What another chat sent and reports are passed over. A button takes the
`button` fill under the pointer, and one with nowhere to go has its icon in
`border`. The capsule is 12 from the edge where the page is wide, and centered in
the gutter beside the column where it is not, so it never covers what is read. A
chat in the panel has the same.

A scrollbar is always shown along the right edge of the transcript. It can be dragged, and
reaches both ends of a chat however little of it has been drawn. More than 240 above
the end, a round button with `Icon::ArrowDown`, "Jump to the end", stands centered 8
above the composer: `surface` with a border. It goes back to the end, which the
transcript then follows again.

**Panel** (`panel.rs`). What a chat opens beside itself, on the right,
on the page color behind a hairline. Each chat has its own. The button that
shows and hides it (`Icon::Panel`, also Cmd+J) sits at the window's top
right and never moves, so the panel's header and, while it is closed, the
chat's header leave room for it. Its left edge drags like the sidebar's,
and a double click puts the width back to 480. Empty, it lists what it can open
under "Open beside this
chat": a row with the thing's icon, its name, a 12 px detail in `muted`
(in mono for the folder a terminal starts in) and its key at the right. The `+` at
the end of its tabs opens a menu, "New tab", with the same things in the same order
and the shortcuts that open them from anywhere: "Changes", "Browser", "Files",
"Terminal", "Background work", "Subagents" and, under a hairline, "Side chat". What
is in front stays there until something is picked.
Background work is offered only for a harness that reports it, with how much
runs and how much has finished. Subagents are offered only in a chat that has
some, with how they stand: "1 working, 1 done".
Under "Changed in this chat" come the files the agent changed last, at most
five: the name, then its folder in 12 px mono `muted`. The whole list is
centered and scrolls when it does not fit.

**Panel in place of the chat.** `Icon::Expand` at the header's right, "Fill the
window", gives the panel the whole page beside the sidebar. The chat is not closed:
it goes on, and its row in the sidebar stays `selected`. In the button's place then
stands one with a word, `Icon::Shrink` and "Show session", which brings the chat back
with the panel at its side, as wide as before. So does choosing the chat in the
sidebar. Hiding the panel shows the chat alone. "Add to chat" brings the chat back
too, because that is where the text went. It is not kept from one chat to the next.

**Tabs.** The panel's 48 px header is a row of tabs, one for each thing
open, then the `+` that opens another. A tab is 28 high with radius
8: the thing's 16 px icon in `muted`, its name in 13 px cut short with an
ellipsis at 180 wide, and a 14 px close mark. The current tab is
`selected` with `text`; the others are `muted`, with `hover` and `text`
under the pointer. A terminal is named by the title its shell sets, else
"Terminal"; a page by its title, else its host, else "New tab"; a file by
its name; a chat by its title, cut in the middle, because subagents often differ
only at the end. The working mark takes the place of a chat's icon while it works.
The current thing's actions sit at the header's right, before the panel's
button.

**Terminal** (`terminal_view.rs`). The shell's screen, drawn by the app
cell by cell in mono 12 on 16 px lines, 12 in from the panel's edges.
Colors come from `theme::ansi` and the page's `text` and `background`. The
cursor is a `text` block while the terminal has the keyboard and an
outline when it does not. A selection is `selection` behind the text; with
one, the header offers "Add to chat" (Cmd+L), which puts the text in the
composer as a fenced block and sends nothing. A command from a reply runs in a tab
of its own, which the chat's next commands use again once it is free. A terminal the
user opened is never typed into.

**Changes** (`changes_view.rs`). How the chat's folder differs from its last commit,
or, in a worktree of its own, from where that began. A 40 px toolbar says how many
files and lines, in 13 px `muted`, with added lines in `success` and removed ones in
`danger`. In a worktree it has a segmented control, "All in this worktree" and "Not
committed". Under it is one list: a 36 px row for each file with a chevron, its path
cut in the middle, "new", "deleted" or "renamed" in 12 px `muted`, its lines, and a 24 px
button that opens the file; then its diff, drawn like a step's, with line numbers in
`muted`. A file starts open unless more than 400 lines changed. What cannot be shown
says so in one `muted` line, and so does the whole view: "Nothing has changed since
the last commit." It follows the files while it is in view and keeps its place.

**Files** (`files_view.rs`). The chat's folder as a tree, folders first. A row is 28
high and 16 further in for each folder it is in: a chevron and `Icon::Folder`, or
`Icon::File`, and the name. A click opens a folder in place and a file in a tab of
its own. The 40 px toolbar has the folder's path in 12 px mono `muted` and "Open
another", which picks a file from anywhere.

**Browser** (`browser_view.rs`). A web page, drawn by macOS's own web view
under the app's content, so menus can still open over it. A 40 px toolbar
over a hairline holds back, forward and reload (stop while loading) as
28 px icon buttons, then the address field: a `surface` box with a border,
radius 8 and 13 px text, with the accent border while it has the keyboard.
A button that can do nothing has its icon in `border` and no hover. Before
the first page, the body says what can be typed, in `muted`; a page that
fails to load gets a problem banner under the toolbar, in WebKit's words.
While a page is catching up with a resize, the strip it has not drawn yet
takes the page's own background color. With a page open, the header offers
"Add to chat" (Cmd+Shift+L): the page's link, and under it whatever is
selected as a quotation. When the agent uses the browser, the panel opens
on its tab without taking the keyboard, and the working mark takes the place of
the tab's icon while the agent works.

**File** (`file_view.rs`). A file, to be read and not edited. A 40 px toolbar
like the browser's starts with where it is, in 13 px: the folders in `muted` with
slashes between them, from the chat's folder if it is inside, then its name in `text`.
When there is no room the folders are cut in the middle first. At the right are 28
px icon buttons: "Copy contents" (`Icon::Copy`), which turns into a check for two
seconds, and "More" (`Icon::More`), a menu with "Copy path", "Copy path in the
chat’s folder" and "Show in Finder". Markdown has a segmented control of icons before them,
"Preview" (`Icon::Eye`) and "Source" (`Icon::Code`), and "Outline"
(`Icon::Outline`) between them if it has headings: a menu of the headings, each
12 further in than the level above, that puts the one picked at the top in Preview and
selects its line in Source. Preview is drawn like an assistant message, 24 in from the sides, 12
from the toolbar and at most 720 wide. Source and every other text are mono 12
on 16 px lines with line numbers in `muted`. A line that was asked for is
`selected` from edge to edge and stands in the upper third. A picture is
centered, 24 in, and never larger than it is. What cannot be shown says why in
one centered `muted` sentence, and then the toolbar has only the path and a "More" that copies it. A file
that changes on disk changes here within a second and keeps its place. "Add to
chat" (Cmd+L) puts the path in the composer, with the selection under it if
there is one: a quotation from Preview, a fenced block from Source. When the
agent opens a file, the panel opens on its tab without taking the keyboard; if
the user is typing in the panel, the file waits in a tab behind.

**Background** (`background_view.rs`). What the harness left running, under
"Running", then what ended, under "Finished" with the latest first, both
headings in `muted` Medium. A row is 32 high: a chevron, the work's name in
`text`, how long it has run in `muted`, and a small "Stop" button while it runs.
Success is not written; "failed" is in `danger` and "stopped" in `muted`, before
the time. A row opens to a `surface` card like a step's: the command in 12 px
mono, at most 96 high, then under a hairline "Output", or "Latest output" when
the start is left out, with "Open as a file" at the right, and the output in
`muted` mono, at most 240 high. It follows the end unless the reader has
scrolled up. A run is open from the start while it runs, and stays as it is
when it ends; one that had ended before the tab was opened is closed. Work with
nothing to open has no chevron. The tab never opens by itself. Opened from a chat
in the panel, it shows that chat's work and is named after it: "Background of
Parser with Opus 5.6".

**Subagents in the panel** (`family::subagents_list`). Every chat this one
started, and under each, 20 further in, the ones it started, in the order they
were started. The first line sums them up in `muted` Medium: "1 needs your answer,
2 done". A row has two lines: the harness's logo, the title, and at the right how
it stands, as in the box, with the time its last turn has taken; then in 12 px
`muted` what it runs on and how its last reply begins, without headings and marks,
cut at the end. The row has `hover` under the pointer, and a click opens the chat
in a tab of its own. One that works or asks has a small "Stop" beside the row.

**A chat in the panel** (`ThreadView::render_header_beside`). A subagent beside the
chat that started it. It is the whole chat, with its requests and its composer, and
the same one that opens on the page: a draft and the place in the transcript go
along. In place of the page's header it has a 40 px toolbar like the browser's:
back to the list ("All subagents"), the harness's logo, the title in Medium, how it
stands with the time, and "Open in main view" (`Icon::ArrowUpRight`). The link to
the parent is left out, because the parent is in view. Whatever names a subagent of
the chat on the page opens it here, except its row in the sidebar, which opens it on
the page like any row. The panel never opens on a subagent by itself.

**Side chat.** A chat beside the one on the page, for a question that should not end
up in it: "What does this flag do?". It starts on the same harness, model and
permission mode, in the same folder, and is told what was said so far. The chat it
stands beside hears nothing of it. Empty, it says so in one centered `muted`
sentence, and is not kept: it gets its row in the sidebar, among the chats and not
under one, with its first message. Until it has a title its tab and header say "Side
chat". Its header is the one of any chat in the panel, without the way back to a
list.

**Path in a reply.** Inline code that names a file that exists is drawn like
any inline code, in `link`, and is underlined under the pointer. A click
opens the file in the panel, and so does a link to a file on this machine.

**Quran** (`quran_view.rs`). The Quran beside the chat, for reading while a
harness works. `Icon::Book` at the bottom of the sidebar opens
and closes it, as does Cmd+Shift+R. There is one for the whole window: it
stands where the panel does, at the panel's width, over the home screen or
any chat, and stays open from one chat to the next. A chat's own panel is
under it and comes back when it closes. The button at the window's top right
closes it, as it would the panel.

It always opens at the side. The button at its header's right, `Icon::Expand`,
"Enlarge", shows it over the scrim as wide as a modal but taller, 90% of the
window however high that is, because a page is read from top to bottom. It has
its own header in place of a modal's title. There the button is `Icon::Shrink`, "Show at the
side". It, Escape and a press outside put the Quran back at the side, at the same
verse; Cmd+Shift+R closes it altogether. Its place at the side stays empty
meanwhile, so nothing behind the scrim moves. Escape closes the list of surahs or
the key to the colors first.

Its 48 px header has the icon and the surah's number and name in Medium,
which open the list of surahs in place of the page: a search field, then a
row for each with its number, its name over where it was revealed and how
many verses it has, and its Arabic name at the right. Under the header a
44 px bar has a segmented control, "Both", "Arabic" and "English", and at its
right "Tajweed", which opens the key to the colors. The key is left out in
English, which has none.

The text is a column at most 720 wide with 24 of padding, over hairlines.
"Both" gives each verse a row: its number in 12 px `muted`, the Arabic, then
the English. "Arabic" and "English" run the verses together, one row per page
of the printed mushaf with its number in 12 px `muted`. A translator's notes
are folded under the verse or page they belong to, and numbered from 1 in each. A surah ends with a button
to the next one and the sources in 12 px `muted`.

Arabic is 28 px on lines of 2, aligned right. The "Arabic" reading keeps the
lines of the printed page, each reaching both edges, wherever they fit at 22
to 34 px; in a narrower column the words flow at 28 px. The basmala is
centered, as it is in print.

**A word under the pointer** (`ui::word_hint`) takes a `selected` fill with
radius 5 behind it, and its meaning stands over it at once, without a
tooltip's wait: a tooltip's colors and shape, with 14 px text because it is
there to be read. Pressing the word plays its recording. If that cannot be
fetched, a 12 px line in `muted_on_text` under the meaning says why. The number
at the end of a verse does nothing. Scrolling or a key takes the meaning away.

*Without keys* there is nothing to read yet, so the page is the form that
takes them: what they are for in `muted`, two 32 px fields, the second
hiding what is typed, and "Save keys" beside "Get keys". Keys that are
refused are said to be in `danger` under the fields. If there is still a copy
to read, the page stays and a strip under the bar, in `surface` over a
hairline, says that the keys are missing and for how many more days the copy
can be read, with "Add keys" at its right.

*While something is on its way*, one line in `muted` says what: "Getting the
Quran from quran.com…", or the same for a page whose font is not here yet.
When it fails, the line says why, over "Try again".

**Tajweed.** The colors are quran.com's and part of its fonts, so the app
neither chooses nor changes them. Like the terminal's, they carry none of the
app's own meanings. `theme::TAJWEED` repeats them for the key, as a 10 px dot
beside each rule's name: the names stay in `text`, because not every one of
these colors could be read as text.

| | Dark | Light |
| --- | --- | --- |
| Lengthened 2 counts | `#ffc1e0` | `#ce9e00` |
| Lengthened 2, 4 or 6 counts | `#ff8e3b` | `#ff7b00` |
| Lengthened 4 or 5 counts | `#ff5e8e` | `#f40000` |
| Lengthened 6 counts | `#e30000` | `#b50000` |
| Nasal sound (ghunnah) | `#26b55d` | `#09b000` |
| Echoing sound (qalqalah) | `#00deff` | `#2fadff` |
| Heavy sound (tafkhim) | `#3c84d5` | `#3f48e6` |
| Not pronounced | `#999999` | `#a5a5a5` |

**Key hint** (`ui::key_hint`). The key that does a thing, in a 20 px
bordered chip with radius 5 and 12 px `muted` text, at the right of the
row it opens.

**Shortcut under the pointer** (`ui::shortcut_on_hover`). "New chat" and
"Search chats" show their shortcut at the right of the row while the pointer
is over it, in 12 px `muted` with no chip. The search field shows none once it
is in use.

**Tooltip** (`Control::hint`, `Control::hint_with_shortcut`). For every button
that is only an icon, and for a control whose label does not say all of it: the
repo picker, "New worktree" and the model picker. The time under a reply has one
too (`ui::hinted_label`). After half a second under the
pointer, one line of 12 px `background` text on a `text` fill, with radius
8 and `shadow_lg`, so it stands out from every surface in both palettes. Its
shortcut follows in `theme::muted_on_text`, the other palette's `muted`. It
says what a click will do ("Attach files", "Hide sidebar", then "Show
sidebar"), names what is chosen ("Model"), or gives what the label leaves out, such as the repo's path.
A control with its menu open has none. Shortcuts are read from the key
bindings, never written out.

**Notice.** What came of something that was asked for and shows nowhere else, such as
the branch that work was brought back as. It sits where the problem banner does, in
13 px `muted` with a close icon at its right, and stays until it is closed.

**Problem banner** (`ui::problem_banner`). One line of `danger` text over a
hairline. No fill and no icon.

**Usage** (`usage_view.rs`). A modal opened from the sidebar, beside
Settings in its row; the button is there only if a harness reports usage. Each such
harness has its logo and name in Medium, then a `surface` card with radius 10
for each limit: its name, and how much is left as a 17.5 px figure. Beside
them is a 24 px bar with radius 8: what is left in `muted`, what is used as
a slanted hatch of `button_hover` on `button`, the app's only pattern. A
2 px `text` line, with 3 of `surface` either side to cut it out of the bar,
stands at how much time is left. A fill that ends before the line is being
used faster than time passes. The 12 px line under the bar says so in
words, never by a color or an arrow alone: "Lasts until it resets" in
`muted`, "Runs out in 2h 56m at this pace" in `text`, or "Used up" in
`danger`. At its right is when the limit resets. The bar is never
`accent`: it is a quantity, not a warning or a choice.

**Updates** (`updates_view.rs`). A modal opened from the sidebar. One line in `muted`
says what happens to chats that are working. Under it each harness that has a
newer version is a `surface` card with radius 10: its logo, its name in Medium, the
two versions in `muted` ("2.1.352 → 2.1.357") and "Update" at the right. In the
button's place stands "updating" in `muted` and then "updated" in `success`, and the
card stays until the list is opened again. If it failed, the button says "Try again",
and under the line is what happened in `danger`, then what the installer said in 12 px
mono. A harness the app does not update itself has no button, but the command to run,
in mono with a copy button. The list can be closed while an update runs. With other
machines in Settings, the cards stand 8 apart under the machine's name in 12 px
`muted`, "This Mac" first, and 16 between machines. A machine that cannot be reached
has a line at the end: "pc is not connected and was not looked at".

**Modal** (`ui::modal`). A `background` panel with a border, radius 14 and a shadow, over
the scrim. It has a 17.5 px Medium title and a close button, and closes on
Escape or on a press outside it, along the window's top edge too, where a drag
still moves the window. The keyboard stays in it while it is open: Tab
goes round its controls, and a shortcut that would move the keyboard elsewhere
does nothing. A body taller than the panel scrolls under
the title.

**Full image** (`ui::full_image`). An image in a chat takes `image_highlight` and
a `muted` border under the pointer, also through its transparent parts. A click
shows it over the whole window, on `image_scrim`, with a white close button at the
top right. It closes on that button, on Escape and on a press beside the image,
and is a modal in every other way.

**Focus.** Everything that can be pressed can be reached with Tab. Where the
keyboard is shows as an accent border inside the control's edge, in place of
the neutral one if it has one, so nothing moves. No glow and no outer ring. It
shows once a key has been pressed and never after a press with the mouse, which
leaves the keyboard where it was. A control with neither a fill nor a border has
4 px of room around its words for it. On the accent fill, where accent would not
show, the send button has 2 px of `background` within its border. The composer
and the terminal show the keyboard by their cursor alone.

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
- Every control has a name, also one that is only an icon. VoiceOver reads it,
  and a tooltip shows it on an icon. It is the word the screen already uses, if
  there is one, and says what the control does or picks, not how it looks:
  "Attach files", "Permission mode". The button of one thing among several says
  which: "Remove route.csv", "Close report.md".
- A step's status is one lower-case word or two: "running", "done",
  "failed", "denied", "cancelled", "needs approval", "needs your answer". A
  waiting message's is "steering", and background work's is "running in
  background", then "failed" or "stopped". A subagent's is "working", "needs
  your answer", "done", "failed", "stopped" or "cut off". A chat's status, in
  the sidebar or at the end of the transcript, is a short phrase in
  sentence case: "Diving…", "Needs your answer", "New reply", "Woke up", "Unread",
  "Running in background", "2 subagents working".
- What the user starts and reads is a "chat", also when an agent started it.
  "Subagent" says how two chats are related, so it is only used where the other
  one is in view. "Thread" is a word of the code.
- An error says what happened, then what to do if there is something to
  do: "The harness stopped before finishing the turn." No apology, no
  "oops", no exclamation mark, no error code alone.
- The app says "you" to the user. It says "we" once, on the home screen.
- "Diving…" is the one status that is not literal. It names what the mark
  beside it shows: the work going on under the water. The other statuses
  stay plain, because they ask for something or report a result.
- The home screen's greeting is the other place with a little play in it. It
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
- What the panel offers is named for what it is: "Terminal", "Browser",
  "File", "Files", "Changes", "Side chat", "Background work" ("Background" on its tab).
  The panel itself is named only by its button, "Show panel" or "Hide panel",
  and by the menu bar, "Toggle Panel"; the empty panel says "Open beside this
  chat". "Show session" is the one place a chat is called a session. The address field says "Search or enter an address".

## Where the app does not match yet

Known differences between this guide and the app as of 2026-12-25. Remove
an entry when it is fixed.

1. **The app is not bundled.** The Dock icon is set by the app when it
   starts (`dock_icon.rs`), so it appears only while the app runs, and
   Finder has no icon to show. `AppIcon.icns` is ready for a bundle.
2. **Reduced motion is read only when the app starts.** A change to the macOS
   setting while the app runs takes effect the next time it is opened.
3. **Menus are only half usable from the keyboard.** Tab reaches their rows,
   but the keyboard does not move into a menu when it opens, and Up, Down and
   Escape do nothing in it, apart from the menus with a search. For a chat that is
   not open, "Delete", "Reopen", "Rename…" and "Mark as unread" are only in the menu
   that a right click opens; the open chat has them behind "More" in its header.
4. **A long screen does not follow the keyboard.** Tab can reach a control that
   is scrolled out of view, in Settings for example.
