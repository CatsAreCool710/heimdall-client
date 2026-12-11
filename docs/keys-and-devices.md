# Keys and devices

Everything said in Heimdall is encrypted on the talker's device and
decrypted only on the listeners' devices. This page covers the parts of
that you deal with yourself: checking a contact's keys, your recovery key,
your devices, and what to do when a device is lost. How it works
underneath is in [how Heimdall encrypts talk](../protocol/docs/encryption.md),
especially [devices and recovery](../protocol/docs/encryption.md#devices-and-recovery)
and [safety words](../protocol/docs/encryption.md#safety-words).

Commands below are for the terminal client and the terminal UI's command
line. The desktop app's menus are covered in [its guide](desktop-app.md);
its shortcuts for the most common ones are given here.

## Your keys on this computer

Each account has an identity key, and each of its devices carries a
certificate signed by it. This computer keeps its keys for an account in a
small database in the app's data folder:

| System | Folder |
|--------|--------|
| Windows | `%APPDATA%\Heimdall\keys` |
| Linux | `~/.local/share/heimdall/keys` |
| A portable copy | `data\keys` beside the program |

The key files, and the history kept beside them, are encrypted with
SQLCipher. The key that opens them is kept in the system's credential
store, so the files alone, in a backup or on a disk taken out of the
computer, cannot be read. Where there is no credential store (a computer
without a desktop), and in a portable copy, that key is in a file beside
the key files that only your user can read: that keeps other users of the
computer out, but someone who can read all your files can read it too.

Logging out for good deletes this computer's keys and history for the
account.

## Verifying contacts

Adding someone trusts the keys their server gives you then. To be sure
nobody sits between you, compare safety words: two rows of twelve words,
one for each of you, which you both see in the same order. Read them to
each other in person or on a phone call, then mark the contact verified.

| What | Command | Desktop app |
|------|---------|-------------|
| Show the safety words | `contact words [NAME]` | Ctrl+Shift+V on the selected contact |
| Mark verified | `contact verify [NAME]` | Yes when Ctrl+Shift+V asks whether the words match |
| Take the mark away | `contact unverify [NAME]` | No when Ctrl+Shift+V asks |
| Accept a contact's new keys | `contact accept [NAME]` | Yes when Ctrl+Shift+V asks, after their keys changed |

Each command acts on the chosen conversation unless you name one.
Marking verified and accepting new keys are done in the program running
Heimdall, not through the control socket, so a script cannot vouch for
anyone. With Heimdall running in the background, stop it, run
`heimdall-cli` on its own for these, then start it again.

Verifying is optional. If a contact's keys change later, perhaps because
they started over:

- for a contact you had not verified, you get a gentle notice;
- for a contact you had verified, you get a warning, and their audio is
  held until you accept the new keys. Compare safety words again before
  you do.

The `keys_changed` sound plays either way.

## Your recovery key

A new account gets a recovery key: twelve words that restore the account
on a new device without another one. Write them down and keep them
private. The server keeps your account's keys sealed with them and cannot
open that copy.

The desktop app shows them once, numbered, in a box you can read word by
word. "Copy to clipboard" copies the twelve words, one space apart, as
restoring takes them, to paste into a password manager. Copy something
else over them afterwards: clipboard history may keep a copy.

- `account recovery` makes a new recovery key, after asking. The old one
  stops working. The words are shown once, in the program running
  Heimdall.
- `account recover` restores the account, with its lists, on a device
  that is not linked yet. In `heimdall-cli`, type it alone and it asks for
  the twelve words without showing them. In the terminal UI, type
  `account recover` followed by the words; that line is not kept for Up
  to bring back. Recovery words are never taken as a one-shot command or
  through the control socket.

## Linking a new device

On its first login a new device shows an 8-digit code. Type it on a device
you already have:

- terminal clients: `account link CODE`;
- desktop app: Ctrl+Shift+L, Link a device.

The keys go across encrypted with that code, so the server cannot read
them. Your lists and status follow you across devices, and audio reaches
all of them. Linking is done in the program running Heimdall, not through
the control socket or a one-shot command. More on new devices is in
[logging in](logging-in.md#on-a-new-device).

## Devices that stay logged in

- `account devices` lists the devices and browsers that stay logged in as
  you, numbered, this one marked.
- `account forget-device N` logs out number N, after asking. It must log
  in, and be linked, again to be used. It is not offered for this device;
  `account logout` is for that.

The server's account web page shows the same list, with the apps you gave
a token, and logs them out too.

## A lost or stolen device: changing keys

Logging a device out stops it logging in, but it still holds the keys it
had. To shut it out of what is said from now on, change the account's
keys from a device you still have:

```text
account changekeys
```

After asking, this makes new keys, seals your lists again with them, logs
out every other device and browser, and makes a new recovery key, shown
once. Your lists are kept. Your contacts are told your keys changed. Link
your other devices again afterwards.

## Starting over

With no other device and no recovery key, the only way back in is to start
over with new keys:

```text
account startover
```

This is on a device that is not linked. Your contacts are told your keys
changed, your contact and channel lists start empty, and every other
device must be linked again.

## Login security

These change how you log in, not your encryption keys. In the terminal
clients:

| Command | What it does |
|---------|--------------|
| `account password` | Changes your password: asks for the current one and the new one twice, unseen. Your other devices and browsers are logged out; this one stays. |
| `account security` | Shows which second factors are on, your passkeys, and backup codes left. |
| `account totp on` | Shows a secret, as text and an `otpauth://` link, to add to an authenticator app. |
| `account totp confirm CODE` | Turns it on with a code the app shows. Your backup codes are shown then, once. |
| `account totp off CODE` | Turns it off, with a code from the app or a backup code. |
| `account backup-codes CODE` | Makes new backup codes, replacing the old. |
| `account passkeys` | Lists passkeys. They are added on the server's account web page. |
| `account passkey remove N` | Removes passkey N, after asking. |
| `account approve CODE` | Logs in a browser whose "log in with the app" page shows that code. |

Changing the password and forgetting a device are done in the program
running Heimdall, not through one-shot commands or the control socket.
