# Google Drive and other cloud storage: plan

Written December 25, 2026, from reading the code and each service's documentation. Nothing is built yet, and no sign-in has been tried except Google's for Mail. The work is in epic #1380.

## Recommendation

Show Google Drive in Files, beside USB drives and network shares. You browse it, and import or open what you want. Nothing in Drive is changed.

Put the part that talks to cloud services in one new service, `cloudd`, with a small common interface. Drive is the first service behind it. The others follow in this order:

| Service | How | Why this place in the order |
| --- | --- | --- |
| Google Drive | Google's API, read-only | Asked for first, and Google's sign-in already works on the device |
| Nextcloud and other WebDAV servers | WebDAV | One protocol covers many servers, and there's no developer account to set up |
| Dropbox | Dropbox's API | A simple API, free to register for |
| OneDrive | Microsoft Graph | Has the easiest sign-in, but registering an app now needs a Microsoft directory |
| iCloud Drive | Through the Mac, with the Companion app | Apple's own service has no supported way in that we found |

After Drive the order is a guess. It should follow which services are really used.

## What it does at first

- **Settings** connects and disconnects accounts. More than one account can be connected, including two of the same service.
- **Files** gets a Cloud heading in its sidebar, with each account under it. Folders list as they do on a share.
- **Import** copies the chosen files and folders in, with the same progress, undo and skipping of files already here.
- **Open** and **Copy** work as they do on a share.
- **Google Docs, Sheets and Slides** come in as PDFs, which the Reader opens. They aren't ordinary files, so Google has to convert them.

Left out at first: writing to the cloud, keeping copies up to date, search, and files available offline without importing them.

## How it would work

```text
Files  <->  importd  <->  cloudd  <->  Google, Dropbox, OneDrive, a WebDAV server
                             |
                          secretsd: each account's sign-in
```

**`cloudd` is a new service, not part of importd.** importd runs as root, because it mounts drives. It shouldn't also hold cloud sign-ins and read answers from the internet. `cloudd` doesn't need root.

- `cloudd` keeps the accounts and their sign-ins, lists a folder, and downloads a file. It hands importd the file as a descriptor, as maild does with attachments.
- Files keeps talking to importd only. importd gets a new kind of source, `{"cloud": {service, account}}`, written like `gdrive://josh@example.com`.
- importd's sources are folders on a disk today: it mounts something, then walks it. A cloud source has no folder, so listing, walking and opening need to go through an interface that both kinds provide. This is the largest change to code that already works.
- Each service implements the same few things: sign in, list a folder, download a file, and say who the account is. Tests run against a pretend server, as maild's do.

**Names and paths.** Drive allows two files of the same name in one folder, and names with a `/` in them. `cloudd` gives each a distinct safe name and remembers which file it stands for. An imported document's `source` also keeps the service's own id for the file.

**Skipping files already here.** Drive gives a SHA-256 for ordinary files, which is what importd compares, so a file already here can be skipped without downloading it. Dropbox and personal OneDrive can't be relied on for one, so those files may be downloaded before they're skipped. A Google Doc has no checksum, and two PDFs of it may differ, so those go by the file's id and when it last changed.

**Large files.** A download goes to a temporary file first, so importd has to check there's room, and carry on where a dropped download stopped.

## Google Drive

### Sign-in

Mail, Contacts and Calendar share one Google sign-in, kept by maild. **Drive should have a sign-in of its own**, kept by `cloudd` and asking for Drive only:

- Mail keeps working untouched, with no need to sign in to it again.
- `cloudd` can't read mail, and maild can't read files.
- The Drive account can be a different one from the mail account.

The cost is one more trip through Google's page. Google also [doesn't support adding permissions to an existing sign-in](https://developers.google.com/accounts/docs/OAuth2InstalledApp) for installed apps, so sharing maild's would mean signing in again for everything anyway.

The sign-in code in `maild/src/login.rs` and `protocol/src/google_oauth.rs` can be shared. Its list of permissions is fixed today and becomes a parameter. Both services use the same Google client. maild already has its id and secret on the device, and would pass those, never its token, to `cloudd` only.

**Disconnecting Drive must not tell Google to revoke the sign-in.** Google [revokes everything the whole project was given](https://developers.google.com/accounts/docs/OAuth2InstalledApp), which would sign Mail out too. `cloudd` forgets its token instead, and Settings links to Google's page for removing access entirely.

### Which permission

| Permission | What it allows | Google's class |
| --- | --- | --- |
| `drive.readonly` | Read every file | Restricted |
| `drive.file` | Only files made by the app, or picked for it one at a time | Not sensitive |
| `drive` | Read and change every file | Restricted |

Use `drive.readonly`. Browsing needs it, and it can't damage anything. `drive.file` can't list your folders, but it fits saving to Drive later. The classes are from [Google's list](https://developers.google.com/workspace/drive/api/guides/api-specific-auth).

### What has to be set up in Google Cloud

1. Turn on the Google Drive API in the project Mail already uses, and add `drive.readonly` to its consent screen.
2. Check the project's [audience](https://support.google.com/cloud/answer/15549945):
   - **Internal** suits a Google Apps or Workspace domain that owns the project. No review is needed, and sign-ins don't end after a week. The domain's administrator may have to allow Drive access.
   - **External, in testing** ends each sign-in after seven days.
   - **External, in production** without review shows a warning, and allows 100 users over the project's life.
   - **Personal** is for the one account that made the project. An existing project can't be switched to it.

### Details to get right

- Google converts at most [10 MB](https://developers.google.com/drive/api/v3/reference/files/export?authuser=8) per document. A larger one fails with a message that says so.
- Shortcuts are followed to the file they point to, and never round in a circle.
- "Shared with me" and shared drives are separate lists in Drive, so each gets its own folder at the top.
- An owner can forbid downloading. Those files show, but can't be imported.
- [Google's limits](https://developers.google.com/workspace/drive/api/guides/limits) are far above what one person browsing uses. Being told to slow down is handled as maild does.

## The other services

### Nextcloud and WebDAV

- Nextcloud's [sign-in](https://docs.nextcloud.com/server/latest/developer_manual/client_apis/LoginFlow) opens a page in the browser and hands back a password made just for this device. Other servers take a user name and password.
- Many of these servers are at home, on a private address, sometimes without HTTPS. `cloudd` should refuse to send a password unencrypted unless you allow it for that server.
- The server's answers are XML from any server you name, so they're read in a sandboxed helper.

### Dropbox

- An app is free to register and [stays in development](https://docs.dropboxapi.com/dropbox-api/docs/developer-resources/developer-guide) without review. Dropbox reviews it only after 50 people have linked it.
- [Sign-in](https://docs.dropboxapi.com/dropbox-api/docs/oauth) needs no app secret. Its redirect address has to be registered exactly, so either a fixed port is used, or Dropbox shows a code to type in.
- Dropbox's sign-in page hasn't been tried in the Web app.

### OneDrive

- Sign-in can use a [short code entered on a phone or computer](https://learn.microsoft.com/en-us/entra/identity-platform/v2-oauth2-device-code). Personal and work accounts both work, and nothing has to run in the Web app.
- `Files.Read` is [enough](https://learn.microsoft.com/en-us/graph/api/driveitem-delta?view=graph-rest-1.0) for both kinds of account.
- A sign-in lasts [90 days, renewed each time it's used](https://learn.microsoft.com/en-ca/entra/identity-platform/refresh-tokens).
- Since June 2024 an app has to be [registered in a Microsoft directory](https://learn.microsoft.com/en-us/answers/questions/1663127/question-regarding-notification-about-being-requir). People report that getting one through Azure asks for a credit card. Settle this before writing code.

### iCloud Drive

We found no supported way for another system to read iCloud Drive. [rclone](https://rclone.org/iclouddrive/) does it by signing in as Apple's website does, with your real Apple password. It calls that experimental, and it needs a new sign-in every 30 days. We shouldn't build on that.

A Mac signed in to iCloud already has the files, and the Companion app already has an encrypted connection to the device. It could share chosen iCloud Drive folders the way it shares chosen conversations. The Mac has to be on and awake, and files that aren't downloaded to it have to be fetched first.

## Safety and privacy

- Read-only, and the permission asked for can't write.
- Sign-ins are kept in secretsd, outside the database and its backups, and never in a log.
- Apps reach cloud files only through importd. Files, Music, Photos and Passwords hold the `service:import` permission for that today, so importd lets only Files use a cloud account at first.
- Downloaded files are untrusted, and are read by the same sandboxed helper as other imports.
- A download address that Microsoft or another service redirects to never gets the account's token.
- What you import becomes part of your database, so it's in your backups.

## Steps

1. **`cloudd` and Google sign-in** (#1381): the service, accounts, the Drive sign-in, listing and downloading, tried from the command line.
2. **Cloud sources in importd** (#1382): browse, import, open and copy.
3. **Files and Settings** (#1383): the Cloud heading, and connecting an account. **Drive is usable here.**
4. **The rest of Drive** (#1384): Google Docs as PDFs, shortcuts, "Shared with me" and shared drives.
5. **Nextcloud and WebDAV** (#1385)
6. **Dropbox** (#1386)
7. **OneDrive** (#1387)
8. **iCloud Drive through the Companion app** (#1388)

1 to 3 go in order. 4 to 7 each need 3, and not each other. 8 needs 2 and 3.

## Later

- **Saving to Drive**, with `drive.file`: a file made by the app is the only kind it could change.
- **Search** across an account, from Files or the desktop assistant.
- **Refreshing an imported copy** when the original changes.
- **Two-way sync** is a much larger job, and belongs with the sync work in #142 if it's ever wanted.
- **Playing a video** without importing it.

Offering this to other people is separate too. `drive.readonly` needs Google's review, and also [a yearly security assessment](https://developers.google.com/identity/protocols/oauth2/production-readiness/restricted-scope-verification) if files can pass through a server of ours. In this plan they never do, but Google decides. Mail's permission has the same problem already.

## Open questions

- Does the Google Cloud project belong to the domain account, and what is its audience set to?
- Which of the other services are really used?
- Are PDFs the right form for Google Docs, or would Markdown that can be edited be more useful? Google offers both for Docs, but not Markdown for Sheets or Slides.
