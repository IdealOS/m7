# Apps

Every app that comes with Moxon, grouped as the Apps menu groups them, with the ones it
gives no group first.

The accounts, messages and documents in these pictures are made up.
CI takes them again on every push to `main` (`make app-shots`), so they follow the apps.
[More pictures of each app](https://github.com/moxonhq/moxon-os/tree/main/docs/screenshots/apps)
are in the repository, and its history shows how each has changed.

<!-- Each picture's width and height keep its place while it loads, so links to an app land
right. If an app's window changes size they needn't be updated: the picture still shows in
its own shape. -->

## Main apps

### Assistant

Press the launch key (Command-Space) anywhere and type: Assistant finds apps, documents and things the window behind it can do, and Enter opens the one selected.

<img src="screenshots/apps/assistant.png" alt="Assistant" width="1188" height="1028" loading="lazy">

### Calendar

The Google account's calendars, as a month, a week, a day or an agenda of what's ahead. Events can be made, changed and deleted here.

<img src="screenshots/apps/calendar.png" alt="Calendar" width="2308" height="1602" loading="lazy">

### Chat

Conversations from every chat network in one place, with direct messages and spaces down the left and a timeline on the right.

<img src="screenshots/apps/chat.png" alt="Chat" width="2308" height="1602" loading="lazy">

### Contacts

The Google account's contacts, each shown as a card. Changes made here are written back to Google.

<img src="screenshots/apps/contacts.png" alt="Contacts" width="2028" height="1482" loading="lazy">

### Draw

A vector drawing app and whiteboard, on a canvas with no edges.

<img src="screenshots/apps/draw.png" alt="Draw" width="2428" height="1642" loading="lazy">

### Editor

A place to write text, Markdown and code. There's no Save button: every keystroke is kept, with every version. It also opens files on [servers](settings.md#servers).

<img src="screenshots/apps/editor.png" alt="Editor" width="2268" height="1522" loading="lazy">

### Notes

The same notes as the Mac's Companion app, with search and tags. What's typed on two devices is merged. A Markdown note has a preview, and a deleted note can be put back.

<img src="screenshots/apps/notes.png" alt="Notes" width="2028" height="1482" loading="lazy">

### Reader

PDFs, opened from the library or from Files, Mail or search.

<img src="screenshots/apps/reader.png" alt="Reader" width="1788" height="1082" loading="lazy">

### Tasks

To-dos sorted into lists, projects and areas, with what's due today and what's coming up.

<img src="screenshots/apps/todo.png" alt="Tasks" width="2308" height="1562" loading="lazy">

### Widgets

The built-in desktop widgets: clocks, weather, today's tasks, now playing, unread news and more. Place them from the Apps menu's Widgets submenu, as many of each as you like.

<img src="screenshots/apps/widgets.png" alt="Widgets" width="420" height="420" loading="lazy">

### Sheets

Spreadsheets, each with as many sheets as you like: formulas can use cells on another, as in `=Costs!B4`, and follow it when it's renamed. They're written as Excel writes them, and changes from another device come in cell by cell. Sort & Filter puts a table's rows in order by the column you're in, or shows only those that match; a filter is only for the window it's in, and changes nothing in the sheet. Rows & Columns can freeze the first rows and columns, so headings stay in view while the rest scrolls. Excel and CSV files open in it from Files and Mail, and it says what of an Excel file it left out. Save as Excel makes a file of all the sheets, and Save as CSV one of the sheet that's shown. Both are kept in the database, for Mail to attach.

<img src="screenshots/apps/sheets.png" alt="Sheets" width="2428" height="1642" loading="lazy">

### Writer

A word processor, with documents laid out on real pages. It underlines misspelled words, and a right-click suggests what was meant. Links open with a Command-click, and work in the PDFs it makes. It makes business cards, labels and folded greeting cards too, put together on the sheet when they're printed. A Word file opened from Files or Mail becomes a document of its own here, which says what of the file it left out. Save as Word makes one, kept in the database, for Mail to attach.

<img src="screenshots/apps/writer.png" alt="Writer" width="2508" height="1762" loading="lazy">

## Internet

### Feeds

News feeds, with unread and starred items. Subscriptions are kept fresh whether the app is open or not.

<img src="screenshots/apps/feeds.png" alt="Feeds" width="2428" height="1642" loading="lazy">

### Mail

The Gmail account's mail: mailboxes and labels, threads, and each message in full. Reading, archiving and sending work without a network, and Gmail catches up later. Attach sends files along: documents and pictures from the database, or files from a USB drive or a network share.

<img src="screenshots/apps/mail.png" alt="Mail" width="2428" height="1856" loading="lazy">

### Social

Write a post and send it to Bluesky, now or at a time you choose, with up to four pictures, each with a description, and read the account's Following timeline, pictures and all.

<img src="screenshots/apps/social.png" alt="Social" width="2028" height="1442" loading="lazy">

### Web

The web browser, with pages drawn by Servo. It has bookmarks, history, and sign-in forms filled from Passwords.

No picture: CI's screenshots don't run the browser engine.

### Web Lite

Simple web pages drawn without a browser engine. Scripts don't run and nothing that needs signing in works, but **Open in Web** shows a page in the full browser.

<img src="screenshots/apps/web-lite.png" alt="Web Lite" width="2068" height="2004" loading="lazy">

### Wiki

Offline Wikipedia, and any other wiki packed as a ZIM archive.

<img src="screenshots/apps/wiki.png" alt="Wiki" width="2268" height="1642" loading="lazy">

## Media

### Lolcat Maker

Captions over a cat, or over any picture from Photos or the clipboard, with a button that puts them into lolspeak. The lolcat is saved to Photos, or copied to paste into another app.

<img src="screenshots/apps/lolcat.png" alt="Lolcat Maker" width="2228" height="1522" loading="lazy">

### Markup

A simple editor for pictures, screenshots above all: crop one, draw arrows, boxes and words on it, highlight it, and blur what's private. It's saved as a new picture in Photos, copied to paste into another app, or put on a post in Social.

<img src="screenshots/apps/markup.png" alt="Markup" width="2268" height="1604" loading="lazy">

### Music

The music library by album, artist, genre, year or song, with playlists. Music keeps playing when the window closes.

<img src="screenshots/apps/music.png" alt="Music" width="2308" height="1602" loading="lazy">

### Photos

Imported pictures by month, and albums made by hand. A camera's card plugged in is offered for import.

<img src="screenshots/apps/photos.png" alt="Photos" width="2428" height="1642" loading="lazy">

### Video Editor

Trims a screen recording and cuts parts out of it, then saves what's left as a new video. What's kept is copied without compressing it again, and the original stays as it was.

<img src="screenshots/apps/video-editor.png" alt="Video Editor" width="2428" height="1602" loading="lazy">

### Videos

The videos on this device, and a Jellyfin server's films and shows.

<img src="screenshots/apps/videos.png" alt="Videos" width="2268" height="1562" loading="lazy">

## Games

### Cards

Single-player card games. The game in progress and the statistics are kept.

<img src="screenshots/apps/cards.png" alt="Cards" width="2228" height="1362" loading="lazy">

### Mahjong

Tile solitaire: clear the table by taking away matching pairs of free tiles.

<img src="screenshots/apps/mahjong.png" alt="Mahjong" width="2268" height="1522" loading="lazy">

### Mandelbrot

The Mandelbrot set, to look around in.

No picture: it shows how long it took to draw, so every picture would differ.

### Mines

Open every cell that hides no mine, on boards of several shapes.

<img src="screenshots/apps/mines.png" alt="Mines" width="1868" height="1362" loading="lazy">

## Utilities

### Ask

Questions for a language model that runs on this computer. Nothing leaves it.

<img src="screenshots/apps/ask.png" alt="Ask" width="1788" height="1402" loading="lazy">

### Clipboard

What's been copied, newest first and searchable, kept across restarts. Copied passwords are never kept.

<img src="screenshots/apps/clipboard.png" alt="Clipboard" width="1788" height="1322" loading="lazy">

### Clock

Alarms, timers and a stopwatch. Alarms and timers go off with the app closed.

<img src="screenshots/apps/clock.png" alt="Clock" width="988" height="1322" loading="lazy">

### Database

Browse every document in the database by type or smart list, with its fields, its links and its earlier versions.

<img src="screenshots/apps/browser.png" alt="Database" width="2028" height="1362" loading="lazy">

### Files

Browse a USB drive, or a share on another computer, and import from it.

<img src="screenshots/apps/files.png" alt="Files" width="1868" height="1322" loading="lazy">

### History

Every change made to the documents, in any app, and the way back: undo one change, or put a document back as it was.

<img src="screenshots/apps/history.png" alt="History" width="1948" height="1362" loading="lazy">

### Magnifier

A window that stays over the others and shows what's under it, enlarged.

<img src="screenshots/apps/magnifier.png" alt="Magnifier" width="896" height="918" loading="lazy">

### Passwords

The website logins in the password vault, which is locked until you type its passphrase.

<img src="screenshots/apps/passwords.png" alt="Passwords" width="1948" height="1402" loading="lazy">

### Tables

Any type of document as a table, to sort, filter, edit and add computed columns to.

<img src="screenshots/apps/tables.png" alt="Tables" width="2228" height="1402" loading="lazy">

## System

### Activity Monitor

How busy the device is: processor, memory, GPU, disk, database and network, with the busiest processes, background work and scheduled wakeups.

<img src="screenshots/apps/monitor.png" alt="Activity Monitor" width="2268" height="1562" loading="lazy">

### Settings

Every part of the system in one window. The [Settings page](settings.md) shows each panel.

<img src="screenshots/apps/settings.png" alt="Settings" width="1588" height="1322" loading="lazy">

### Terminal

A shell in a window.

<img src="screenshots/apps/terminal.png" alt="Terminal" width="1508" height="1002" loading="lazy">

## Developer

### Inspector

See any app's window as a tree of nodes and change how it looks while it runs, as a web browser's developer tools do. It also shows the app's logs, data, bus messages and source.

<img src="screenshots/apps/inspector.png" alt="Inspector" width="2528" height="1322" loading="lazy">

### Shader Lab

Try the compositor's window effects and tune their settings.

<img src="screenshots/apps/shader-lab.png" alt="Shader Lab" width="2708" height="1948" loading="lazy">

### Style Editor

Edit a style sheet and see the whole screen follow as you go.

<img src="screenshots/apps/styles.png" alt="Style Editor" width="2308" height="1562" loading="lazy">

### Synth Lab

Design voices and short sounds for apps to play.

<img src="screenshots/apps/synth-lab.png" alt="Synth Lab" width="1788" height="1442" loading="lazy">

### Type Lab

See how the compositor draws large text, and what it costs.

<img src="screenshots/apps/type-lab.png" alt="Type Lab" width="2428" height="1682" loading="lazy">

### Voice Lab

Try the voices the system speaks with and the recognizers it listens with.

<img src="screenshots/apps/voice-lab.png" alt="Voice Lab" width="1348" height="1242" loading="lazy">

### Widget Gallery

Every widget the compositor draws, to try by hand. The picture is the top of a long window: click it for the rest. The [widget reference](sdk/widgets.md) has the code for each.

<a href="screenshots/apps/gallery.png"><img src="screenshots/apps/gallery.png" alt="Widget Gallery" width="1108" height="5458" loading="lazy" style="width: 100%; height: 36rem; object-fit: cover; object-position: top"></a>
