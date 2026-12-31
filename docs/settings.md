# Settings

Settings has a panel for each part of the system, listed down its left side. A link
such as `settings:date-time` opens one directly: `settings:` and the panel's name in
lower case, with hyphens between words.

Everything in these pictures is made up: the networks, accounts, addresses and keys
belong to nobody. CI takes them again on every push to `main` (`make app-shots`), so
they follow the app.

## Network

The wired and Wi-Fi connections, with this device's addresses. Turn Wi-Fi on or off,
scan for networks, and join, disconnect from or forget one. On a Raspberry Pi 4, screen
sharing is here too.

![Settings' Network panel](screenshots/apps/settings.png)

## Bluetooth

Turn Bluetooth on or off, pair a device with **Add device…**, and connect, disconnect or
forget the ones already paired.

![Settings' Bluetooth panel](screenshots/apps/settings-bluetooth.png)

## Printers

The AirPrint and IPP Everywhere printers on the network, how each one is, and which is
the default. Every app's print jobs are listed here and can be cancelled.

![Settings' Printers panel](screenshots/apps/settings-printers.png)

## Apps

The apps on this device. One you added yourself has a Remove button: the app is
closed and removed, with its permissions and any changes made to its look, and the
documents it worked on stay. The apps that came with the system have none, since
its next start would install them again. `osctl app uninstall ID` does the same.

![Settings' Apps panel](screenshots/apps/settings-apps.png)

Remove asks first:

![Settings asking before it removes an app](screenshots/apps/settings-apps-remove.png)

## Permissions

What each app may do, with a button to take each permission back, and the latest
changes. [Permissions](sdk/permissions.md) in the SDK guide explains what apps can ask
for.

![Settings' Permissions panel](screenshots/apps/settings-permissions.png)

## Display

The dark theme, motion, window shadows and the minimize effect, Night Shift, when the
screen sleeps, and how windows are drawn.

![Settings' Display panel](screenshots/apps/settings-display.png)

## Desktop

The desktop's background, its grain, and whether the Apps menu opens as a pie.

![Settings' Desktop panel](screenshots/apps/settings-desktop.png)

## Colours

The palettes offered wherever a colour is chosen: Open Color, and any added here by
pasting their colours, a GIMP palette (`.gpl`) or JSON.

![Settings' Colours panel](screenshots/apps/settings-colours.png)

## Sound

Where sound plays, the volume, whether headphones take over when they connect, whether
alarms sound at zero volume, and evening out how loud songs are. The picture was taken
with no sound output.

![Settings' Sound panel](screenshots/apps/settings-sound.png)

## Mouse

The pointer's speed and acceleration, the scroll wheel's speed and direction, and which
of your other computers may control this one.

![Settings' Mouse panel](screenshots/apps/settings-mouse.png)

## Keyboard

Caps Lock, key repeat, a profile or macro pad setup for each keyboard, and the keymap.
Further down is every action with its keys, and a search. [Actions and the
keymap](keymap.md) explains them.

![Settings' Keyboard panel](screenshots/apps/settings-keyboard-top.png)

## Date & Time

The time zone for the clock and apps, found by city, region or country.

![Settings' Date & Time panel](screenshots/apps/settings-date-time.png)

## Language

How apps write dates and numbers and sort lists, with a sample of each. Menus and
buttons stay in English.

![Settings' Language panel](screenshots/apps/settings-language.png)

## Location

Where the device is, for the weather and Night Shift's sunset. Search online, pick a
city from the list, which works offline, or type in coordinates.

![Settings' Location panel](screenshots/apps/settings-location.png)

## Web

Whether Web and Web Lite leave adverts and trackers out of pages, which they do unless
it's turned off. It goes by a list of domains that comes with the system, so an advert a
site serves itself still shows.

![Settings' Web panel](screenshots/apps/settings-web.png)

## Mail

The mail account, how much of its mail is on this device, and how far back to keep it.

Below that, how the Mail app works: whether Gmail's keyboard shortcuts are on, whether web links in messages open in Web or Web
Lite, and the senders whose pictures from the web always show.

![Settings' Mail panel](screenshots/apps/settings-mail.png)

## Chat

The chat accounts signed in to on this device, each with how it is. Add one, sign in again,
or sign out. Some servers have you approve the sign-in on a page in a browser, on this
device or another computer, and others ask for a password here.

Below them, whether iMessage and SMS conversations from your Mac are shown in Chat, and
which Mac may send them. They're chosen in the Companion app on the Mac.

![Settings' Chat panel](screenshots/apps/settings-chat.png)

## Storage

How big the database is, and what each type of document takes. Pictures kept from the
web are counted here too.

![Settings' Storage panel](screenshots/apps/settings-storage.png)

## Backup

The last good backups, restore points on this device, backups to a USB drive or a
server, the recovery code, and what syncs with your other devices. [Backups](backups.md)
has the details.

![Settings' Backup panel](screenshots/apps/settings-backup.png)

## Servers

The computers whose files the Editor can open over SSH, and this device's public key,
which lets it in.

![Settings' Servers panel](screenshots/apps/settings-servers.png)

## About

The version, the hardware, and each of the system's programs with the build it came
from.

![Settings' About panel](screenshots/apps/settings-about.png)
