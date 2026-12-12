# Keys and devices

Everything said in Heimdall is encrypted on the talker's device and
decrypted only on the listeners' devices. The server never has the keys.
This page covers the parts of that you deal with yourself: checking a
contact's keys, your recovery key, linking your devices, logging devices
out, what to do when a device is lost, and the security of your login.

How it works underneath is in
[how Heimdall encrypts talk](../protocol/docs/encryption.md), especially
[devices and recovery](../protocol/docs/encryption.md#devices-and-recovery)
and [safety words](../protocol/docs/encryption.md#safety-words).

In the desktop app, most of this is in **File** > **Account...**, on the
**Security** and **Keys and devices** tabs. See
[the Account dialog](desktop-app.md#the-account-dialog). In the terminal
clients, the commands are in the `account` and `contact` groups. See
[the terminal clients](terminal-clients.md#account).

Questions that change keys or log devices out have **No** as their
default answer in the desktop app. In the terminal clients, they end with
"Type yes to go ahead".

## Your keys on this computer

Each account has its own keys, and each of its devices is signed with
them. This computer keeps its keys for an account in a small database in
the app's data folder, named after your address, such as
`kim@example.org.db`. Your history is saved beside it.

| System | Folder |
|--------|--------|
| Windows | `%APPDATA%\Heimdall\keys` |
| Linux | `~/.local/share/heimdall/keys` |
| A portable copy | `data\keys` beside the program |

The key and history files are encrypted with SQLCipher. The key that
opens them is kept in the system's credential store (Windows Credential
Manager, or the Secret Service keyring on Linux), so the files alone, in a
backup or on a disk taken out of the computer, cannot be read.

Where there is no credential store, such as a computer without a desktop,
and in a portable copy, that key is in a file beside the key files that
only your user can read. That keeps other users of the computer out, but
someone who can read all of your files can read it too.

Logging out of a computer that stays logged in deletes its keys and
history for the account. See [logging out](logging-in.md#logging-out).

Only one Heimdall program can have an account's keys open at a time.
Another one says "This account is open in another Heimdall app on this
computer. Close that one first".

## Verifying contacts

When you add someone, Heimdall trusts the keys their server gives it at
that moment. To make sure nobody is listening in between you, compare
safety words: two rows of twelve words, one row for each of you. You both
see the same two rows, in the same order. Read them to each other in
person or on a phone call, then mark the contact verified. Verifying is
optional.

In the desktop app:

1. Select the contact.
2. Choose **Conversations** > **Verify contact...** (Ctrl+Shift+V).
3. A dialog named **Verify** and the contact's name shows both rows and
   asks "Do they match?"
   - **Yes** marks the contact verified. The app says "Marked" the
     contact "as verified."
   - **No** removes the verified mark, and the app says "The words did not
     match, so" the contact "is not verified. If you expected them to
     match, someone may be listening in between."

In the terminal clients:

| Command | What it does |
|---------|--------------|
| `contact words [NAME]` | Shows the safety words. |
| `contact verify [NAME]` | Marks the contact verified. |
| `contact unverify [NAME]` | Removes the verified mark. |
| `contact accept [NAME]` | Accepts a verified contact's new keys. |

Each command acts on the selected conversation unless you name one.
Marking contacts verified and accepting new keys are done only in the
program running Heimdall, never through the control socket, so a script
cannot vouch for anyone. See
[what only the program running Heimdall does](#what-only-the-program-running-heimdall-does).

### When a contact's keys change

A contact's keys change when they start over, or change their keys after
losing a device. The `keys_changed` sound plays either way (see
[sounds](sounds.md)).

- For a contact you had not verified, the new keys are used, and the app
  says the contact's "keys changed, perhaps because they set up the app
  again. Compare safety words with them if you want to be sure."
- For a contact you had verified, the app says "Warning:" the contact's
  "keys changed since you verified them. Their audio is held until you
  accept the new keys. Compare safety words with" them "first, in person or
  by phone."

To accept a verified contact's new keys:

- In the desktop app, choose **Verify contact...** again. The dialog says
  the contact's keys changed. **Yes** accepts the new keys and marks the
  contact verified again.
- In the terminal clients, type `contact accept`. The contact is no longer
  marked verified: compare safety words again, then type `contact verify`.
  Until you accept, `contact verify` says "Accept" the contact's "new keys
  first."

## Your recovery key

Your recovery key is 12 words that restore your account's keys on a new
device, with your contacts and channels, without another device. The
server keeps your account's keys encrypted with them, and cannot open
that copy. Anyone who has the words can do the same, so keep them
private.

A new account gets a recovery key when it is made. Starting over and
changing keys make a new one too.

The desktop app shows a new recovery key once, in a dialog named **Your
recovery key**:

- **Recovery key**: the twelve words, numbered, one on each line.
- **Copy to clipboard**: copies the twelve words, one space apart, the way
  restoring takes them, such as to paste into a password manager. Copy
  something else afterwards: clipboard history may keep a copy.
- **Close**.

The terminal clients show the words once, in the program running
Heimdall.

### Creating a new recovery key

- In the desktop app, choose **File** > **Account...** > **Keys and
  devices** > **Create a new recovery key...**. It asks "Create a new
  recovery key? Your current one stops working."
- In the terminal clients, type `account recovery`.

The old recovery key stops working. Only a device that is linked can
create one.

### Restoring with your recovery key

This is for a device that is not linked yet. See
[on a new device](logging-in.md#on-a-new-device).

- In the desktop app, choose **Restore with recovery key** in the **Link
  this device** dialog, then type the twelve words, in order, with spaces
  between them.
- In `heimdall-cli`, type `account recover` alone, and it asks for the
  words without showing them.
- In `heimdall-tui`, type `account recover` followed by the words. That
  line is not kept in the command history.

Recovery key words are never taken as a one-shot command or through the
control socket.

When it works, the app says "Your account's keys are restored. This
device is ready." If the words are wrong, it says "Could not restore:"
and why, then "Check the words and try again."

## Linking a new device

The first time you log in on a new device, it shows an 8-digit code. To
give it your account's keys, type the code on a device you already use:

- In the desktop app, choose **File** > **Link a device...**
  (Ctrl+Shift+L), or **Link a device...** on the **Keys and devices** tab
  of **File** > **Account...**.
- In the terminal clients, type `account link CODE`.

The keys go across encrypted with that code, so the server cannot read
them. The device you typed the code on says "Sent your keys to the new
device. If the code was right, it is linked now." The new device says
"This device is linked to your account." If the code was wrong, the new
device says "The code did not match. Try again with the new code."

Your lists and status follow you across devices, and voice reaches
all of them.

When a new device is waiting, your other devices say "A new device is
waiting to be linked. Choose Link a device and type the code it shows."

## Devices that stay logged in

Each device and browser that stays logged in to your account is listed,
with when it logged in and when it was last used.

In the desktop app, choose **File** > **Account...** > **Keys and
devices** > **Devices...**. The **Devices** dialog has:

- **Devices**: the list. This computer is marked "(this device)".
- **Log out device...**: logs out the selected device, after asking "Log
  out" the device "? It must log in and be linked again to be used." It
  is not offered for this device: use **File** > **Log out** for that.
- **Refresh**.
- **Close**.

In the terminal clients:

- `account devices` lists the devices, numbered, this one marked.
- `account logout-device N` (or `account forget-device N`) logs out
  number N, after asking.

A device you log out must log in, and be linked, again to be used. The
server's account web page shows the same list, with the apps you
approved, and logs them out too.

Logging a device out stops it logging in, but it still holds the keys it
had. For a lost or stolen device, change your keys too.

## A lost or stolen device: changing keys

To shut a lost device out of what is said from now on, change your
account's keys from a device you still have:

- In the desktop app, choose **File** > **Account...** > **Keys and
  devices** > **Change keys and unlink other devices...**. It asks
  "Change your account's keys? Do this if a device was lost or stolen.
  Every other device and browser is logged out and has to be linked
  again. Your contacts see that your keys changed, and contacts who
  verified you will need to verify again. Your lists are kept."
- In the terminal clients, type `account changekeys`.

This makes new keys, encrypts your lists again with them, logs out every
other device and browser, and creates a new recovery key, shown once.
Your lists are kept. The app says "New keys made. Your other devices are
logged out and need linking again, and your contacts will hear that your
keys changed. Your lists are kept." Link your other devices again
afterwards.

The device must be linked and connected to change keys.

## Starting over

With no other device and no recovery key, the only way back in is to
start over with new keys. This is done on a device that is not linked
yet:

- In the desktop app, choose **Start over** in the **Link this device**
  dialog. It asks first.
- In the terminal clients, type `account startover`.

Your contacts are told your keys changed, your contact and channel lists
start empty, every other device must be linked again, and a new recovery
key is shown. The app says "Started over with new keys. Your other devices
need linking again, and your lists start empty."

**Start over with new keys...** is also on the **Keys and devices** tab of
**File** > **Account...** while this device is not linked. A device that
is linked already does not offer it: use **Change keys and unlink other
devices...** instead. In the terminal clients, `account startover` on a
linked device says "This device is linked already. Starting over is for a
device that cannot be linked."

## Login security

These change how you log in, not your encryption keys.

### Changing your password

In the desktop app, choose **File** > **Account...** > **Security** >
**Change password...**. The **Change password** dialog has
**Current password**, **New password**, **Confirm new password**, **Change
password** and **Cancel**.

In the terminal clients, type `account password`. It asks for the
current password and the new one twice, without showing them.

Your other devices and browsers are logged out, and log in again with the
new password. This one stays logged in. The app says "Password changed.
Your other devices and browsers are logged out; log in on them with the
new password." If the current password is wrong, it says "Current
password is wrong. Your password was not changed."

### Two-step verification

Two-step verification asks for more than your password when you log in:
a code from an authenticator app, or a passkey. Backup codes get you in
if you lose them. It is off to start with.

In the desktop app, choose **File** > **Account...** > **Security** >
**Authenticator app, backup codes and passkeys...**. The **Login
security** dialog has:

- **Status**: whether the authenticator app is on, how many passkeys you
  have, and how many backup codes are left, or "Two-step verification is
  off: your password alone logs you in."
- **Passkeys**: your passkeys, each with when it was added and last used.
- **Remove passkey...**: removes the selected passkey, after asking. It
  will no longer log you in.
- **Add a passkey in the browser**, when the server has web pages: opens
  your account web page, where passkeys are added. Open this dialog again
  afterwards to see it.
- **Set up an authenticator app...**: see below.
- **Turn the authenticator app off...**: asks for a code from the app, or
  a backup code.
- **New backup codes...**: asks for a code from the app, or a backup code.
  The new codes replace the old ones.
- **Approve a browser's login...**: a browser logging in with "Log in with
  the app" on the server's page shows a code. Type it here to log that
  browser in to your account. Do this only for a browser you are using
  yourself.
- **Close**.

To set up an authenticator app:

1. Choose **Set up an authenticator app...**. The **Set up an
   authenticator app** dialog has **Setup key**, with **Copy key**, and
   **Setup link**, with **Copy link**.
2. In your authenticator app, add an account by entering the setup key
   (time-based, 6 digits, every 30 seconds), or by opening the setup link
   with it.
3. Type the code the app shows in **Code the app shows**, and choose
   **Turn on**. Nothing changes until you do.
4. Your backup codes are shown once, in the **Backup codes** dialog, with
   **Copy codes**. Each logs you in one time. Keep them somewhere safe and
   private, such as a password manager.

In the terminal clients:

| Command | What it does |
|---------|--------------|
| `account security` | Shows your two-step verification: the authenticator app, passkeys and backup codes left. |
| `account totp on` | Shows a setup key and a setup link, to add to an authenticator app. |
| `account totp confirm CODE` | Turns it on with a code the app shows. Your backup codes are shown then, once. |
| `account totp off CODE` | Turns it off, with a code from the app or a backup code. |
| `account backup-codes CODE` | Creates new backup codes, replacing the old ones. |
| `account passkeys` | Lists your passkeys, numbered. Passkeys are added on the server's account web page. |
| `account passkey remove N` | Removes passkey N, after asking. |
| `account approve CODE` | Logs in a browser whose login page shows that code. |

## What only the program running Heimdall does

Some things are done only in the program that runs Heimdall and holds the
login: the desktop app, `heimdall-tui`, or `heimdall-cli` when it logged
in itself. They are never done through the control socket or a one-shot
command:

- linking devices, changing keys, recovery and starting over;
- changing the password, logging devices out, and two-step verification;
- marking contacts verified and accepting their new keys.

A program that controls another one is told "That can only be done in the
program running Heimdall." With Heimdall running in the background, stop
it, run `heimdall-cli` on its own, do what you need, then start the
background Heimdall again. See
[running in the background](terminal-clients.md#running-in-the-background).
