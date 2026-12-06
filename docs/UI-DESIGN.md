# UI design language

One look for the web UI's menus, dialogs and secondary panels, so that each new screen
follows these rules instead of making its own. The main window's layout, the header bar,
the canvas and the Scenes and Sources panels keep their own styling, but for the shared
menu style of their right-click menus. This page governs everything
those panels open, and every other panel. Where OBS has an answer that fits, follow it.
Where JStream works differently, or has a better answer, these rules win.

<a id="colour"></a>
## Colour roles

The palette is near-black surfaces and one blue accent. Each colour has
one job, and a screen uses only these tokens from `style.css`.

| Role | Token | Use |
|---|---|---|
| Accent | `--accent` | Primary buttons, focus rings, checked controls, the selected tab's underline |
| Selected | `--selected` | A selected row, list item or segment |
| Button | `--button`, `--button-hover` | A secondary button's flat fill and its hover |
| Hover | `--menu-hover` | A hovered menu line or row: neutral, so it never looks selected |
| Danger | `--danger-text`, `--danger-solid` | Red text on a secondary button or menu line that deletes, and the solid button that confirms a delete |
| On air | `--danger` | Go Live, the program tag, live badges and live outputs only |
| Warning | `--warn` | Dropped frames and degraded health, and a source that shows its file only in part |
| Problem | `--problem` | Text saying what failed and needs fixing: a refused change, a source whose file failed to load |
| Success | `--ok` | Healthy and connected |
| Text | `--text`, `--muted`, `--dim`, `--faint` | Body text, labels, help and section headers, disabled |

Don't use the on-air red for errors or warnings that aren't live.

A QR code (a Phone camera's Connect a phone) is black modules on a white quiet zone in
either theme, the one place colours aren't tokens: a phone's camera reads it only so.

The one exception is a series: the Sequence panel's lanes take `--accent`, `--ok`,
`--warn` and `--code-keyword` in turn (`.seq-lane.lane-N`), only to tell the lanes
apart. A sequence's own mark is teal, `--code-type`: its icon in the Scenes panel and the
edge of an event chip, as a keyframe's is its purple diamond.

A source's kind has a mark too, a dot on its chip in the Mappings panel: MIDI
`--code-keyword`, JTunnel and other live data `--code-type`, a channel `--accent`, a key
`--warn` and an audio level `--code-number`, only to tell the kinds apart.

The Show panel's timeline is the other: its `--show-*` tokens tell its elements apart,
each with one job. Bookmarks are yellow (`--show-bookmark`), loops and
keyframes violet (`--show-loop`, `--show-keyframe`), the armed spot light blue
(`--show-armed`) and the play head white (`--show-head`); program clips take five dark
colours in turn (`--show-clip-c0` to `c4`, and the Run view's strip `--show-seg-0` to
`4`), and overlay, sequence and audio clips have their own (`--show-overlay`,
`--show-seq`, `--show-audio`). A stack of keyframes or cues counts the rest of it on a
tint of its own colour (`--show-keyframe-count`, `--show-event-count`). A pausing
bookmark's line is dashed and one that plays through is solid, so the difference isn't colour alone.

<a id="buttons"></a>
## Buttons

- **Primary** (`button.primary`): solid accent, white text. At most one per view, and
  the rightmost button of a dialog's footer.
- **Secondary** (a plain `button`, or `.secondary`): a flat fill with no border, so it
  never reads as a text field.
- **Danger** (`.danger.secondary`): a secondary button with red text, for an action that
  deletes. **Danger confirm** (`.danger`): solid red, only on the button that confirms a
  delete.
- **Ghost and link**: no fill, for light actions such as "Clear" or "+ Add filter". In a
  dialog, `button.link` is link-coloured text beside a field ("Edit…", "New…"), shown
  only when it can act rather than drawn disabled.
- **Small** (`button.sm`): 24 px tall with 12 px text, for a row of actions inside a
  panel (the Arrange panel's Fit, Match, Rotate and Crop rows, Set key). Its label can be
  short when a heading above says the rest ("Width" under Match); its tooltip and
  accessible name stay whole ("Match width").
- **Icon** (a panel row's or card's Start, filters funnel, Hear, + or ⋯): 28 px square,
  no fill until hovered, `--muted`, and link-coloured while on (a funnel whose chain holds
  filters shows their count beside it). Its accessible name says what it acts on
  ("output-1 filters", "More for this preset"); a ⋯ opens the [menu](#menus) of what the
  row's icons don't show.
- A dialog that only informs (About, Settings) ends with a secondary "Close", not a
  primary one.
- Focus is a 2 px accent ring outside the button.

<a id="menus"></a>
## Menus

The header's menus and the right-click menus are one family:

- A header menu drops straight from its button's foot, with no gap, and the open button
  takes the menu's colour, square at the foot, so button and menu read as one shape, as a
  desktop menu bar's do. A right-click menu opens at the pointer.
- 28 px lines. A 20 px leading slot is always kept, so labels line up in every menu.
  The slot holds a check for a shown panel, a checked option or the current layout.
  Toggle state is never shown as words.
- The trailing slot holds a shortcut in sans, or a submenu's current value followed by
  a `›`.
- Section heads are the [eyebrow](#type) style.
- A value stepped in place is one line, as a browser's zoom row is: View › UI scale has
  its label, then −, the value and + as compact items at the trailing end. A step leaves
  the menu open, so its effect shows as it changes, and a click on the value resets it.
- An item that deletes is marked with `Entry::danger`, reads red, and sits in the last
  group. The Scenes and Sources panels' right-click menus share this menu style, but
  their delete items aren't marked.
- Menus hold commands. Information belongs in dialogs and status UI: the File menu's
  connection details are a dialog of their own, and the open project's name is the
  menu's head.
- A long menu is in groups, as OBS's source menu is: open it (Properties, then Edit
  filters, which opens Properties on its Filters segment, first in the menu);
  its state (Visible, Lock, Labels); the clipboard (Copy, Paste, Duplicate); its
  arrangement (an Order submenu for the layer order, Transform, Blending, Crop);
  other views (Pop out, Screenshot); then removal. A command that adds something new
  (Add source, New group) is in the menu of an empty spot, not an item's, with two
  exceptions that act on the item itself: a nested scene's Add source… adds into that
  scene, and the menu for several items has Group selection.
- A submenu opener is off when every line in it is, rather than open on lines that are
  all off. A command this build can't run is off with a tooltip that says where it
  works (Check for updates, in a browser: "Available in the desktop app"), rather than
  opening a dialog that says so.

<a id="type"></a>
## Type

- IBM Plex Sans throughout ([D-027](DECISIONS.md#D-027)): 15 px
  semibold for dialog and page titles, 13 px for body text and controls, 12 px for
  labels and help, 11 px for eyebrows.
- **Eyebrow**: every section header inside a dialog, a panel body or a menu is 11 px,
  semibold, upper case, tracked 0.06 em, in `--dim`. A count or a note beside it is
  sentence case.
- **Monospace** only for code, file paths and URLs shown read-only, codes a person
  types (pairing), and counters that tick. Shortcuts, summaries and log details are sans.
- Numbers that change in place (stats, gains, counters) use tabular figures.

<a id="controls"></a>
## Controls and lists

- Selects, checkboxes and radios are drawn by `style.css`, never by the platform:
  a select with its own chevron, a 14 px checkbox with a 4 px radius that fills with
  the accent when checked.
- Toggles (`.switch`) are for settings that apply at once. Checkboxes are for options
  that a dialog commits with OK. A toggle outside a form is a toggle row
  (`.toggle-row`): its label, then the switch on the right.
- A hovered row is neutral (`--menu-hover`), and a selected row is `--selected`. The two
  never look the same.
- A row's summary or meta text gives way before its name: the name truncates last.

<a id="tabs"></a>
## Tabs

Two levels, and never two rows of underlined tabs one under the other:

- **A panel strip** (the dock's tabs): uppercase, with the accent underline on the
  panel shown.
- **Inside a panel or dialog**: a segmented control (`.segmented`): a 2 px inset track
  with a border, 24 px segments in sentence case, the chosen one filled with
  `--selected`. `.full` spreads it over its row, as the Inspector's Transform, Motion and
  Behaviour do; a segment may end with a count ("Source 3", the Properties dialogs'
  "Filters 2"). The same control picks
  between a few values, as Align to's Selection and Canvas.
- **A dialog's pages** (Settings): a rail on the left of 32 px items in sentence case,
  the page shown filled with `--hover`, with no border.
- Two things don't share a name across the levels: the panel the prototype calls
  Transform is Arrange, so Transform is only the Inspector's tab.

<a id="dialogs"></a>
## Dialogs

- Three widths: small (`--dialog-s`, 440 px) for a question or a short form, medium
  (`--dialog-m`, 600 px) for a one-column form, and large (`--dialog-l`, 860 px) for two
  panes. A two-pane dialog has a fixed height, so its panes don't jump.
- **Header**, 56 px: an optional icon, the title, and a subtitle that names the object
  or target ("Into scene “Main”", "output-1 · Stream · Stopped"). The title names the
  dialog in sentence case ("Output settings"), never with a raw ID first. A tagline is
  not a subtitle. The × is a 28 px target.
- **Body**: what scrolls fades out above the footer, so content never ends cut off
  under it.
- **Footer**, 56 px with 32 px buttons, one per dialog: Defaults, Delete… and similar on
  the left (`.footer-left`), Cancel and the primary on the right.
- **Commit model.** A setting that applies at once leaves a Close footer, as the
  Filters window's does, with a note on its left that Ctrl+Z undoes. One that is
  heavy to change waits in a draft for Save, with Cancel beside it; Save closes the
  dialog, and no dialog has Apply. In Settings only the Video page is a draft: the
  footer reads Cancel and Save while it is shown or holds a change, and Close otherwise.
- **A picker** (Add source, Add filter) is one layout: a 320 px list on the left, its
  search on top (it takes the focus) and its groups under eyebrows, an icon on each row;
  on the right the pick's 40 px icon tile (`.picker-tile`), name and one line, then
  what the pick needs, and where it lands as a callout. A double-click on a row adds it.
- **A library** (Encoders & mixes) is a 240 px rail of grouped rows, each its name and a
  right-aligned summary, an icon + beside each group's eyebrow and an empty text for a
  group with none; the picked one is edited on the right under its name and summary.
  The open form's Delete, Cancel and Save are the dialog's footer, which reads Close
  while nothing is open.
- **A code to read out** (Pair a device): 28 px mono, letter-spaced, on an inset card
  (`--app` with a `--line` border) with the time it has left under it, then the steps
  as a numbered list.
- **A code to scan** (a Phone camera's Connect a phone): the QR code, 220 px at most,
  then the same code in mono inside a sentence for a phone that can't scan, the time it
  has left, and the links it leads to as a list; inline in the dialog, not over it.

<a id="forms"></a>
## Forms

The property grid, as OBS's Properties lay a source's settings out:

- In a dialog, labels sit in a 120 px column on the left, top-aligned with the first line
  of their control, in 12 px `--muted`.
- Controls are at most 360 px wide. A number field is 132 px with its unit and its − and
  + inside its box; a slider fills the row with a 112 px number after it.
- A setting's reset (↺) sits in a 20 px column of its own and shows only once the value
  differs from its default, so the right edges line up.
- A setting a controller can drive (live, a number, a switch or a list) has a
  learn button (`button.learn`, the MIDI icon) after its reset, in a third column that
  takes only its width: `--muted` and borderless at rest, `--accent` with a border when
  bound (with its control's short name, `CC 7` or `Mod 20`) or while it is learning. A
  click on it, or a right-click anywhere on the setting's row, opens its one menu (Map
  control…, Learn, and for a mapped setting what drives it, a learned control's
  smoothing, Edit mapping…, Open channel for one that follows a channel, Bypass and
  Remove; then Copy value and Paste value, which carry a value between settings, and Add
  to sequence). A list maps by the place of an option, from the first to the last. A
  setting that follows a channel shows the channel's name as a `--selected` chip in `--link`
  instead. In mapping mode the button shows the armed source's amount on that setting
  in `--accent`: a share of the range (`+15 %`, or `±15 %` for a centred amount from an
  Alt-drag), or for a number with no range of its own, a difference in its unit
  (`+2.5 dB`). Along the button's foot, a 2 px `--border` track holds an `--accent` band
  over the part of the range the mapping reaches. A bar under the header in `--selected`
  with an `--accent` edge names the armed source; the same bar asks for a setting after
  "+ Mapping", and the next click on one opens its Map control dialog. An Inspector
  number that takes mappings has no button:
  its mappings' offset is a 10 px `--accent` tag on a `--selected` pill over the
  field's top right corner, its border turns `--accent`, and a right-click on the number
  opens its menu. A scene camera's numbers in Scene properties take mappings the same way,
  sent at once as camera motion; a right-click opens the Map control dialog over the
  Scene properties. Its Autofocus checkbox does too, on at one half or more, and names
  what its mapping does (`mapped: on`) beside the box. A mapping is an Offset or an
  Override, chosen on a segmented control beside the chosen source, and switched on its
  row in the Mappings panel. With several items
  selected, a mapping made on one item's property is made on each, and the Map control dialog says so under its title. A
  bypassed mapping stays where it is, dimmed and struck through, in its row and on the
  control button; the row's Bypass is a small pill, outlined in `--warn` while it is on.
- The settings forms built from a kind's descriptor (`.field.prop`) get this layout by
  themselves; any other dialog form uses `.prop-grid` with `.prop-row`s.
- Booleans: a toggle (`input.toggle`) for a setting that applies at once, a checkbox for
  one that waits for OK. Both sit in the control column. A toggle's label is a `<label for>`, so a click on it
  flips the toggle.
- A file reads its path, then Browse… where the app can open a file dialog, then a
  short select of where the path starts.
- Related rows are grouped under [eyebrow](#type) headings.
- A panel's rows follow the same rule in less room: the Inspector's labels sit in an
  88 px column, its controls 28 px tall.
- A number field is one box: − on its left, then the number and its unit, then + on its
  right. A drag across the number, the arrow keys, typing or a press on − or + change it,
  so a single step needs no keyboard. In a row of fields under one label (Position's X
  and Y), each field's short caption sits just before its box, and a drag on the caption
  scrubs too. A pair leaves a 20 px gap between its fields, where Size's link sits, so
  every pair lines up; in an Inspector narrower than 440 px the row's label sits above
  its pair, so each field keeps room for a four-digit number. Every numeric input, in a
  panel, Settings, a dialog, a trigger form or a kind's settings form, is this field, never a browser number input;
  a slider keeps one beside it. A choice among a few fixed values (a frame rate divisor,
  the UI scale's steps) stays a select or a stepped control of its own.

<a id="copy"></a>
## Copy

- A setting has at most one helper line: 12 px `--dim`, under its control, saying what
  the person needs to decide. The rest goes behind an (i) beside the label or control
  (the `Info` component), which shows on hover or focus, opens on the side with room
  inside the body that would clip it, takes no room while hidden, and is the mark's
  accessible name.
- Say what it does for the person, not how the engine does it.
- A warning or a consequence that needs reading is a one-line callout (`.callout`, with
  the info icon; `.warn` when it stops something), not a paragraph.
- An empty list says so in a few words ("No motion yet.") next to the action that fills
  it. A whole panel with nothing to show is an empty state (`.empty-state`): an icon, a
  short title ("No chat to show") and one line saying what will show there.
- Everything in a chain is a filter: a source's, a scene's, an output's or one item's.
  An item's own are "item filters", never "effects".
