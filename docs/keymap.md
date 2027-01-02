# Actions and the keymap

Keys ask for **actions**: `undo`, `new-document`, `next-window`. A **keymap** says
which keys ask for which action, and only the system reads it. An app is sent the
action and never sees the keys, so a menu, the launcher, a macro pad, an
accessibility device or a test script can ask for the same thing in the same way.

> **Status** (epic [#935](https://github.com/moxonhq/moxon-os/issues/935)). The
> compositor does the editing, window, navigation and system actions, and apps do
> the ones they declare.

The vocabulary and chords are in `crates/protocol/src/keymap.rs`, the default keymap in
`crates/protocol/src/keymap.json`, and what each action does in
`crates/desk/src/desktop/actions.rs`.

## Chords

A chord is keys held together, written with abstract modifiers, in this order:

| Written | Is | Mac-style (the default) | PC-style |
|---|---|---|---|
| `Mod` | the key of every app command | Command | Ctrl |
| `Sys` | with Mod, the key of windows and workspaces | Ctrl | Super |
| `Alt` | variants, and words in text | Option | Alt |
| `Shift` | variants, and selecting | Shift | Shift |

No rule, widget or app names Command or Ctrl: the user picks which keys Mod and Sys
are, in Settings > Keyboard or a profile's `mod_key` and `sys_key` (`command`, `ctrl` or `alt`;
`command` is Super on a PC keyboard). The two always differ, and `Alt` is the key
neither uses. Until the user chooses, the keys are Mac-style on every keyboard.

Moving the caret is typing, not a chord. Text takes a Mac's and a PC's keys at once
whatever Mod is: Option or Ctrl with the arrows goes by words, and Command to the ends.

After the modifiers comes the key, by what it types without Shift (`Mod+Shift+/`,
not `Mod+?`), or by name: `Tab`, `Enter`, `Escape`, `Backspace`, `Delete`, `Left`,
`Right`, `Up`, `Down`, `Home`, `End`, `PageUp`, `PageDown`, `Space`, `Plus`, `PrintScreen`. A
letter's case doesn't matter, and a Mac's Option characters (`π` for Option-P) count
as their key. Shifted signs are a US keyboard's.

## Where a chord holds

| Context | When |
|---|---|
| `global` | always |
| `text` | a text field or area has the focus |
| `terminal` | a terminal has the focus |
| `surface` | a view that an app or web page draws itself has the focus |
| `app:<id>` | that app's window is on top |

The focus's own context is asked first. A chord bound to `null` there is unbound: it's
typing, even if `global` has it. So `Mod+Up` maximizes a window, but in text it moves
the caret, and a terminal gets `Tab` and `Escape`. Apart from that a chord means one
thing: a test fails if two contexts that can hold at once give it two actions.

A text area that types indents (code, with its `tabs` prop) takes `Tab` and `Shift+Tab`
as typing, to indent and outdent; `Sys+Tab` and `Sys+Shift+Tab` still move the focus.

The Emacs keys of text fields are `Sys` and a letter, unbound in `text`
(`Sys+A`, `Sys+B`, `Sys+D`, `Sys+E`, `Sys+F`, `Sys+H`, `Sys+K`, `Sys+N`, `Sys+P`, `Sys+T`, `Sys+Y`,
and with `Shift`).

In a terminal, Ctrl and a letter is always the shell's, even where Ctrl is Mod. Use
`Shift` with it for Copy and Paste.

**Mod or Sys.** A chord with Sys and not Mod that nothing binds is tried again with
Mod, for an app or editing action. So with the Mac-style keys both Command-N and
Ctrl-N are `new-document`, except where Ctrl-N is typing.

**Hosted on a Mac,** macOS keeps some chords for itself (Command-Space, Command-Tab,
Command-Q). The system's chords have a second one with `Sys+Alt` (Ctrl-Option).

## Profiles

A **profile** is a keymap the user can choose: which keys Mod and Sys are, and what it
changes in the default keymap. Every device has `Default` (Mac-style) and `PC-style`,
which can't be changed, only copied. The user's own are settings, backed up with the rest:

| Setting | Holds |
|---|---|
| `input.keymap` | the name of the profile in use |
| `input.keymaps/<name>` | a profile: `{mod_key, sys_key, keys: {context: {chord: action}}, pointer: {name: modifier}}` |

```json
{"mod_key": "ctrl", "sys_key": "command",
 "keys": {"global": {"Mod+K": "undo", "Mod+W": false}, "app:org.moxon-os.mail": {"Mod+W": "mail.archive"}}}
```

`false` unbinds a chord (the database drops a `null`). A line that can't be read is left
out and logged, and the rest holds. A letter or sign needs Mod, Sys or Alt.

The layers, the top one first: the profile's keys, the app's own, the default keymap. A
chord the profile binds in `global` means that in every app and text field too, whatever
they had it for, but `terminal` and `surface` keep theirs. The system's own chords still
never reach an app, so to give `Mod+W` to one, unbind it in `global` as above. Settings
does that when it replaces keys.

`next-keymap` uses the next profile, and `switch-keymap:<name>` the one named. Either says
so on screen and is kept as the setting. Keys a profile gives these two work in every other
profile too, unless it binds them itself, so the keys that leave a profile come back to it.
They're the same keys on the keyboard, whatever Mod and Sys are there.

Settings > Keyboard lists every action with its keys and where they come from. It asks
the compositor what a profile comes to (`describe_keymap`) and for the next keys pressed
(`capture_chord`), which do nothing else.

## Pointer modifiers

A modifier held as the pointer clicks or drags asks for something by name too:

| Name | Asks | Default |
|---|---|---|
| `constrain` | a drag keeps to one direction, a shape or even steps | `Shift` |
| `add-to-selection` | a click adds to what's selected, or takes away from it | `Shift` |
| `duplicate` | a drag moves a copy, and leaves what was there | `Alt` |

A profile's `pointer` changes them. Each is one modifier (`Mod`, `Sys`, `Alt` or `Shift`),
or `false` for none, and one it doesn't name keeps its default:

```json
{"pointer": {"constrain": "Alt", "duplicate": "Mod"}}
```

An app hears the names in its [click and track events](sdk/ui.md#modifiers-on-clicks-and-drags),
never the keys. The compositor goes by them too where it does the dragging: on a canvas
that's [edited](api.md). The keys that go with the arrows there (`Shift` for further, `Alt`
to resize), and those that select rows in lists and text, are still fixed. `Mod` or `Sys`
held also stops what's dragged there from snapping, so if one of them asks for something
here, it does both.

Settings > Keyboard sets them under "While Dragging and Clicking". It shows `Mod` and `Sys`
with the keys they are now, and leaves out of the profile what has its default.

## Devices

A keyboard can have a profile of its own, and a macro pad a map of its own. Each is a
setting, `input.devices/<id>`, where the id is the USB vendor and product with the serial
number (`feed:6060:A1`), or else the port it's in (`feed:6060@usb-0000:01:00.0-1.2`), so
it's the same each time it's plugged in. The parts of one device, such as a keyboard and
its volume knob, have one id.

```json
{"name": "PC Keyboard", "profile": "PC-style"}
{"name": "Desk Pad", "pad": {
  "Base": {"global": {"183": "undo", "184": ["copy", "next-window", "paste"], "185": "switch-layer:Music"},
           "app:org.moxon-os.photos": {"183": "photos.rotate"}},
  "Music": {"global": {"183": "media-play-pause", "185": "switch-layer:Base"}}}}
```

- **A keyboard's `profile`** is used while it's typed on, in place of `input.keymap`. A
  keyboard without one uses that.
- **A `pad`'s keys are buttons**, by the kernel's number for each. They're never chords
  and type nothing, and one that's not in the map does nothing. A button asks for an
  action, a list of them in order, or another layer of the pad (`switch-layer:<name>`).
- **A button is looked up** in the pad's layer, for the app on top and then `global`, and
  then in `Base` the same way. A pad starts in `Base`, and stays in a layer until a
  button switches it or the desktop restarts.

Only devices that Linux sees as keyboards are here: most pads send keys. One that only
has joystick buttons isn't. The hosted desktop on a Mac doesn't know its keyboards
apart, but a script can press a pad's buttons anywhere (`pad_button` in
`inspect_input`).

Settings > Keyboard lists the devices. While it's on top, a pad's button pressed is shown
there and does nothing else (`watch_devices`).

## Actions

An app's own actions are written with its namespace: `mail.archive`.

An app says which actions it does in its window's `actions` (see the
[SDK guide](sdk/ui.md#actions)), each with a label and whether it can be done now. An
editing action goes to the focused widget first, and to the app if the widget has no
use for it. While a dialog is open, only the dialog's own actions count. A chord whose
action nothing does goes on to the app's `onKey` as a key.

## An app's own keys

A `keymap.json` beside an app's `package.json` gives its actions their first keys:

```json
{ "Mod+R": "mail.reply", "Mod+Shift+A": "mail.archive" }
```

Installing the app puts them in its `App` document, where the compositor reads them;
the app's code never does. They hold while the app's window is on top (`app:<id>`),
after the focus's own context and before `global`. An app can't bind a chord the
system uses for windows, navigation or itself, nor give a key to one of those
actions, and can't unbind a chord.

A key alone, or with `Shift` (no `Mod`, `Sys` or `Alt`), may ask only for one of the
app's own actions, named after the last part of its id (`videos.` for
`org.moxon-os.videos`), such as a player's keys:

```json
{ "Space": "videos.play-pause", "K": "videos.play-pause", "J": "videos.skip-back" }
```

Such a key is typing first: it does nothing where the focus is in a text field or
area, a terminal or a view an app draws itself, and a focused widget that uses the
key keeps it (a button its `Space` and `Enter`, a slider its arrows and `Home`, a
list the ones that move through it). Only a key the focused widget passes on asks for the action,
before the app's `onKey` hears it. Menus show it beside the action while that's so.

### Held actions

An app may say one of its own actions is held (`"held": true`): it's done for as long as
the keys for it are down, like a hand tool while `Space` is. The app hears it `begin`
as they go down and `end` as they come up. A key that repeats doesn't begin it again.
It also ends, whatever keys are still down, when:

- a modifier its chord needs is let go;
- another window comes to the top, or the desktop's own window loses the keyboard;
- a dialog, a menu or a prompt opens, or the screen sleeps;
- the focus goes somewhere typing goes, for a key alone;
- the app turns the action off, or stops declaring it.

After that the key does nothing until it's let go and pressed again. Two keys for the
same action hold it until both are up. Only a key can hold one: in a menu it's dimmed,
the assistant isn't told of it, and a script that asks for it gets `none`.

## Menus

An item of an app menu or a context menu can be an action (`{"action": "print"}`).
It has the action's label, is dimmed when it can't be done, and shows the keys that ask
for it where the focus is: `⇧⌘Z` where Mod is Command, and `Ctrl+Shift+Z` otherwise.
With several, it's the simplest one. The Edit menu's items are the editing actions.

### App

The focused app's, if it has them. One it doesn't have does nothing. `find` goes to the
search field in every app that has one. In the Editor it finds words in the document, and
`Mod+Shift+F` searches the list of documents; in Web, Settings and the Inspector it works
while a part with a search shows.

| Action | Does | Keys |
|---|---|---|
| `new-document` | New | `Mod+N` |
| `new-window` | New Window | `Mod+Shift+N` |
| `new-tab` | New Tab | `Mod+T` |
| `open` | Open… | `Mod+O` |
| `save` | Save | `Mod+S` |
| `save-as` | Save As… | `Mod+Shift+S` |
| `print` | Print… | `Mod+P` |
| `find` | Find… | `Mod+F` |
| `find-next` | Find Next | `Mod+G` |
| `find-previous` | Find Previous | `Mod+Shift+G` |
| `app-settings` | Settings… | `Mod+,` |
| `refresh` | Refresh | `Mod+R` |
| `zoom-in` | Zoom In | `Mod+=`, `Mod+Shift+=`, `Mod+Plus` |
| `zoom-out` | Zoom Out | `Mod+-` |
| `zoom-reset` | Actual Size | `Mod+0` |
| `back` | Back | `Mod+[` |
| `forward` | Forward | `Mod+]` |
| `go-to-location` | Go to Location… | `Mod+L` |
| `get-info` | Get Info | `Mod+I` |
| `submit` | Send | `Mod+Enter` |
| `delete` | Delete | `Mod+Backspace` |
| `show-view-1` | View 1 | `Mod+1` |
| `show-view-2` | View 2 | `Mod+2` |
| `show-view-3` | View 3 | `Mod+3` |
| `show-view-4` | View 4 | `Mod+4` |
| `show-view-5` | View 5 | `Mod+5` |
| `show-view-6` | View 6 | `Mod+6` |
| `show-view-7` | View 7 | `Mod+7` |
| `show-view-8` | View 8 | `Mod+8` |
| `show-view-9` | View 9 | `Mod+9` |

### Editing

The focused widget's, if it can, or else the app's.

| Action | Does | Keys |
|---|---|---|
| `undo` | Undo | `Mod+Z` |
| `redo` | Redo | `Mod+Shift+Z` |
| `cut` | Cut | `Mod+X` |
| `copy` | Copy | `Mod+C`, `Mod+Shift+C` (terminal), `Sys+Shift+C` (terminal) |
| `paste` | Paste | `Mod+V`, `Mod+Shift+V` (terminal), `Sys+Shift+V` (terminal) |
| `select-all` | Select All | `Mod+A` |
| `speak` | Speak Selection: say the selected text aloud, or stop saying it | none |

In code (a text area with `tabs`), and nowhere else: in other text the keys go on as
typing, so `Alt+Up` and `Alt+Down` still go by paragraphs there. `Mod+/` would be
the usual key for comments, but it shows the shortcuts everywhere.

| Action | Does | Keys |
|---|---|---|
| `toggle-comment` | Comment out the selected lines, or uncomment them | `Mod+;` (text) |
| `move-line-up` | Move the selected lines up one | `Alt+Up` (text) |
| `move-line-down` | Move the selected lines down one | `Alt+Down` (text) |
| `duplicate-line` | Copy the selected lines below themselves | `Mod+Shift+D` (text) |
| `go-to-bracket` | Move the caret to the bracket that pairs with the one by it | `Mod+Shift+\` (text) |

In Markdown (a text area whose `syntax` is `markdown`):

| Action | Does | Keys |
|---|---|---|
| `toggle-checkbox` | Check the selected lines' tasks (`- [ ]`), or uncheck them; lines without one become tasks | `Mod+Shift+U` (text) |

### Windows and workspaces

The compositor's. `close-window` and `quit-app` ask the app first, as the close button
does; `quit-app` asks each of its windows. The app closes the window, or answers that
it's `holding` on (it's asking about unsaved changes, say) or `refuse`s. If it does none
of those within the setting `window.close_grace_ms` (1000 unless set, from 100 to 60000),
the system closes the window, and ends the app if that was its last. A window that holds
on is brought forward, so what it asks can be seen. A floating window is only hidden.

| Action | Does | Keys |
|---|---|---|
| `close-window` | Close Window | `Mod+W`, `Sys+Alt+W` |
| `quit-app` | Quit | `Mod+Q`, `Sys+Alt+Q` |
| `minimize-window` | Minimize Window | `Mod+M`, `Sys+Alt+Down` |
| `restore-window` | Restore Last Minimized Window | `Mod+Shift+M` |
| `maximize-window` | Maximize Window | `Mod+Sys+F`, `Mod+Sys+Up`, `Mod+Up`, `Sys+Alt+Up` |
| `tile-left` | Tile Window to the Left | `Mod+Sys+Left`, `Sys+Alt+Shift+Left` |
| `tile-right` | Tile Window to the Right | `Mod+Sys+Right`, `Sys+Alt+Shift+Right` |
| `center-window` | Center Window | `Mod+Sys+C`, `Sys+Alt+C` |
| `next-window` | Next Window | `Mod+Tab`, `Alt+Tab` |
| `previous-window` | Previous Window | `Mod+Shift+Tab`, `Alt+Shift+Tab` |
| `next-window-same-app` | Next Window of This App | `Mod+``, `Sys+Alt+`` |
| `next-workspace` | Next Workspace | `Sys+Alt+Right` |
| `previous-workspace` | Previous Workspace | `Sys+Alt+Left` |
| `switch-workspace-1` | Workspace 1 | `Mod+Sys+1`, `Sys+Alt+1` |
| `switch-workspace-2` | Workspace 2 | `Mod+Sys+2`, `Sys+Alt+2` |
| `switch-workspace-3` | Workspace 3 | `Mod+Sys+3`, `Sys+Alt+3` |
| `switch-workspace-4` | Workspace 4 | `Mod+Sys+4`, `Sys+Alt+4` |
| `move-to-next-workspace` | Move Window to Next Workspace | `Mod+Sys+Shift+Right` |
| `move-to-previous-workspace` | Move Window to Previous Workspace | `Mod+Sys+Shift+Left` |
| `move-to-workspace-1` | Move Window to Workspace 1 | `Mod+Sys+Shift+1`, `Sys+Alt+Shift+1` |
| `move-to-workspace-2` | Move Window to Workspace 2 | `Mod+Sys+Shift+2`, `Sys+Alt+Shift+2` |
| `move-to-workspace-3` | Move Window to Workspace 3 | `Mod+Sys+Shift+3`, `Sys+Alt+Shift+3` |
| `move-to-workspace-4` | Move Window to Workspace 4 | `Mod+Sys+Shift+4`, `Sys+Alt+Shift+4` |

`show-shortcuts` lists what the top window's app does and everything else that has keys,
with the keys as they are now. Escape, the same keys or a click puts it away; any other
key puts it away and does what it does. The launcher finds the top window's actions by
name too (type `arch` over Mail for Archive) and runs the one chosen.

A script asks for any action with `osctl inspect action ID`, or an `action` event to
the compositor's `inspect_input`, which answers with who did it (`widget`, `app`,
`system` or `none`) and how a close ended: `done`, `holding`, `refuse` or `timeout`.

### Navigation

The compositor's, so a switch device or a dial can move through a window. Enter and
Space press the focused control, and Page Up and Page Down scroll, as keys that the
focused widget takes, so those actions have no chords of their own.

| Action | Does | Keys |
|---|---|---|
| `next-control` | Next Control | `Tab`, `Sys+Tab` |
| `previous-control` | Previous Control | `Shift+Tab`, `Sys+Shift+Tab` |
| `activate-control` | Press the Focused Control | – |
| `next-group` | Next Part of the Window | `Mod+Alt+Tab` |
| `previous-group` | Previous Part of the Window | `Mod+Alt+Shift+Tab` |
| `scroll-up` | Scroll Up | – |
| `scroll-down` | Scroll Down | – |
| `cancel` | Cancel, or clear the search field being typed in | `Escape` |

### System

The compositor's. A keyboard's media keys aren't chords, and need no binding.

| Action | Does | Keys |
|---|---|---|
| `show-launcher` | Open the Launcher | `Mod+Space`, `Sys+Alt+Space` |
| `show-shortcuts` | Show Keyboard Shortcuts | `Mod+/`, `Sys+Alt+/` |
| `open-inspector` | Open the Inspector | `Mod+Alt+I` |
| `toggle-inspector-hover` | Inspector: Outline What's Pointed At | `Sys+Alt+I` |
| `toggle-inspector-outlines` | Inspector: Outline Everything | `Sys+Alt+O` |
| `toggle-inspector-flash` | Inspector: Flash Redraws | `Sys+Alt+P` |
| `open-activity-monitor` | Open Activity Monitor | `Mod+Alt+Escape`, `Sys+Alt+Escape` |
| `sleep-screen` | Turn the Screen Off | `Mod+Sys+Q`, `Sys+Alt+L` |
| `screenshot-area` | Screenshot of a Window or Area: choose it with the pointer | `Mod+Sys+S`, `Sys+Alt+S`, `PrintScreen` |
| `screenshot` | Screenshot of the Whole Screen | `Mod+Sys+Shift+S`, `Sys+Alt+Shift+S`, `Shift+PrintScreen` |
| `record-area` | Record a Window or Area: choose it with the pointer; or Stop | `Mod+Sys+R`, `Sys+Alt+R` |
| `record-screen` | Record the Whole Screen, or Stop | `Mod+Sys+Shift+R`, `Sys+Alt+Shift+R` |
| `next-keymap` | Next Keymap | – |
| `media-play-pause` | Play or Pause | – |
| `media-next` | Next Track | – |
| `media-previous` | Previous Track | – |
| `volume-up` | Volume Up | – |
| `volume-down` | Volume Down | – |
| `brightness-up` | Brighter Screen | – |
| `brightness-down` | Dimmer Screen | – |
| `volume-mute` | Mute | – |

While a screenshot is being chosen, a drag takes that area, a click the window under the
pointer, and Enter or a click on the desktop the whole screen. Escape takes nothing. The
picture has no cursor in it and is in the desktop's own colours, even at night. It goes to
Photos and on the clipboard, and opens in a Markup window of its own to crop, draw on or blur.

What to record is chosen the same way as a screenshot: a drag, a click on a window, or Enter
or a click on the desktop for the whole screen. An area has a red line around it while it's
recorded, which isn't in the recording. A window is followed as it moves. A video can't change
its size, so when the window is made larger the recording shows it smaller, and when it's made
smaller, some of what's around it. Enlarged to a shape that doesn't fit, it has black beside
it; on a Raspberry Pi, whose video hardware can't add that, only its middle is recorded. What's in front of the window is recorded too. While it's
minimized, or on another workspace, the picture stands still, and when it closes the recording
ends.

A recording has the pointer in it, and the sound of whatever the
computer plays, at full volume however low the speakers are turned; the microphone isn't in
it. The top bar says "Recording" meanwhile, and a click there stops it too. It goes to Videos. It looks as
the screen does, so Night Shift's tint is in it. Turning the
screen off stops it, and so does a nearly full disk. The Raspberry Pi
can record, and so can the desktop in a window on a Mac and a PC with Intel graphics (in an
image built with `INTEL_VIDEO=1`), all with their video hardware; a screen larger than 1920
by 1080 is recorded smaller.
