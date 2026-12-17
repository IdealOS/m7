# Shipping

## Installing on a device

```sh
idealos install ~/code/reading-list --device 192.168.1.50
```

This builds the app, copies `dist/` to the device over ssh (as `root`, unless
`--user` says otherwise), and runs `osctl app install` there, which stores the
sources and assets in the database, grants the manifest's permissions, and
launches the app. The copy on disk is removed afterwards: an installed app is
its `App` document. Run it again to update; an unchanged app is left as it is.

It needs ssh access to a developer image; `--port` and `--key` pass through to
ssh. On a device you're logged in to, the same is `osctl app install DIR`,
where `DIR` holds `sources.json` and `manifest.json`.

## Versions

Give the app a version in `package.json` (`"version": "1.2.0"`) and raise it
when you ship a change. It shows in the window's About item, so people (and
you) can tell what's installed. Installing a new version replaces the old one
in place, and the app's documents, settings and grants stay: they belong to the
app's id, not its version. So keep the id, and keep reading the documents
older versions wrote.

The SDK's own version is in `sdk/package.json`. At 0.x, a release may change
the API. An installed app carries its own copy of the library, so what an app depends
on from the system is the services it calls on the bus. There's no
compatibility promise between SDK and system releases yet: build with the SDK
that matches the system you're installing on.

## Removing an app

There's no uninstall command yet. Stop the app with `osctl app stop ID`; to
remove it, delete its `App` document (`osctl db query '{"type": "App", "where":
{"id": "ID"}}'` finds it, `osctl db delete DOC` deletes it) and revoke its
grants with `osctl perm revoke` or in Settings > Permissions. Its own documents
stay, as anyone's do.

## Apps that come with the system

The system's own apps live in the repository's `apps/` folder and are built
into the device image (`make apps`, then the image build copies each
`dist/`). An app that should ship with every device goes there, by pull
request; see the repository's README. Apps there are laid out exactly as in
this guide, with a `check` script and a tsconfig pointing at `../../sdk`.

## What's not here yet

- **Signing and an app store.** The manifest has room for a signature, but
  nothing signs apps or checks signatures yet, and installing grants what the
  manifest asks for without a prompt. Install only apps you trust.
- **A downloadable desktop for the Mac.** Running apps on a Mac means building
  the desktop from the repository (see [Getting started](getting-started.md#on-a-mac)).
- **App icons.** The manifest schema has an `icon`, but the Apps menu doesn't
  show one yet.
