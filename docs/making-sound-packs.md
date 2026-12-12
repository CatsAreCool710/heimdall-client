# Making a sound pack

A sound pack replaces some or all of Heimdall's sounds with your own. It
is a folder of sound files, each named after the sound it replaces, such
as `granted.wav` for "You can talk", with a small text file, `theme.txt`,
that gives the pack's name and who made it. A sound the pack has no file
for plays the built-in one, so a pack can change a few sounds or all 24.

One pack works in every Heimdall app: the desktop app, the terminal
clients and the Android app. [Sounds and sound packs](sounds.md) lists
every sound and how to choose a pack.

## 1. Start from the built-in sounds

You can start from an empty folder, or from a copy of the built-in sounds:

- In the desktop app, choose **New pack...** in **Settings** > **Sounds**.
- In the terminal clients, type `sounds new NAME`.

This makes a pack named for what you type, in the packs folder, with
every sound of the style in use as a WAV file, and a `README.txt` that
says which file plays when. The new pack is in use at once. Replace the
files you want to change, and delete the ones you do not: a sound with no
file plays the built-in one.

A pack's name cannot have `/ \ : * ? " < > |` in it, or be blank.

## 2. Make or find your sounds

- **Formats**: WAV, OGG Vorbis, FLAC or MP3. The extension's case does not
  matter, so `granted.WAV` works too.
- **Mono is best.** A stereo file is mixed down to mono.
- **Any sample rate** works. The built-in sounds are 48 kHz.
- **Keep them short.** Up to three seconds of each file plays; the rest
  is left out. A long sound for something that happens often, such as
  someone starting to talk, soon gets tiring.
- **Size**: a file over 16 MB is not read. On Android, a file over 5 MB
  in the zip is left out, and so is any file past 50 MB for the whole
  pack.
- **Start the sound at once.** Cut any silence at the start, or the sound
  plays late.

Use only sounds you made or are allowed to use, especially if you share
your pack.

### Make them equally loud

Every built-in sound of every style is made equally loud: about -20 LUFS,
with peaks below -1 dBFS. Make yours match, so that none jumps out or gets
lost:

1. Use your audio editor's loudness normalizer, set to -20 LUFS and a
   true peak of -1 dB.
2. Very short sounds, under a tenth of a second, measure unreliably. Check
   them by ear: play yours and the built-in one, one after the other.
3. Do not make a sound louder to make it noticeable. Make it different
   instead: another pitch, rhythm or length.

The sound volume turns every sound up or down together, without changing
voices. It is 50% to start with.

### Good sounds for push-to-talk

- **Keep the talking sounds short.** `granted` plays as you start
  talking: over a quarter of a second, and it covers your first word.
  `incoming_start` plays as someone starts: a long one hides what they say
  first.
- **Make each one different.** You hear many of them without looking. Two
  sounds that differ only in loudness are hard to tell apart; differ in
  pitch, rhythm or length instead.
- **Pair opposites.** Starting and stopping, online and offline, deafen
  and undeafen are learned fastest as the same sound rising and falling.
- **No speech.** Spoken words in a sound clash with a screen reader
  talking at the same time.
- **Keep high sounds soft.** High, sharp sounds tire the ear when heard
  often, as `message` and `incoming_start` are.

## 3. Name each file

Name each file exactly as below, followed by its extension, such as
`granted.wav` or `incoming_start.ogg`. Case does not matter. A file with
any other name is ignored. Have one file for each sound: if a pack has
two, such as `granted.wav` and `granted.ogg`, only one is used.

The sound is its name in the apps' lists of sounds.

| File name | Sound |
|-----------|-------|
| `granted` | You can talk |
| `own_end` | You stop talking |
| `busy` | You cannot talk: someone else is, or it was refused |
| `cut_off` | You are cut off: talk time limit, an admin interrupts, or the conversation closes |
| `time_warning` | Five seconds of talk time left |
| `deafened` | You deafen |
| `undeafened` | You undeafen |
| `channel_changed` | You select another conversation to talk to |
| `incoming_start` | Someone starts talking |
| `incoming_end` | Someone stops talking |
| `connected` | Logged in |
| `connection_lost` | The connection is lost or the session ends |
| `contact_online` | A contact comes online |
| `contact_offline` | A contact goes offline |
| `invitation` | Someone invites you to a channel |
| `contact_request` | Someone asks to add you as a contact |
| `keys_changed` | A contact's keys changed |
| `message` | A text message arrives |
| `reply` | Someone answers one of your messages |
| `reaction` | Someone reacts to one of your messages |
| `message_sent` | Your text message is sent |
| `nudge` | Someone nudges you |
| `missed` | Missed voice messages are waiting |
| `announcement` | An announcement from the server's admins |

[The sounds](sounds.md#the-sounds) says when each one plays.

## 4. Write theme.txt

A pack needs a plain text file named `theme.txt` to be added on Android,
with a `Name:` line and an `Author:` line. A `Description:` line is
optional: a sentence or two on one line, saying what the pack sounds
like. For example:

```text
Name: Lighthouse
Author: Kim
Description: Soft foghorns and bells.
```

- The words before the colon can be in any case, and `=` works in place
  of `:`.
- A name or author is cut to 80 characters, and a description to 200.
- Save it as UTF-8 if it has letters beyond English.

On Android, the pack is listed by its name and author, such as
"Lighthouse, by Kim", with the description under it. The desktop app and
the terminal clients do not read `theme.txt`: they name a pack by its
folder.

## 5. Zip it

To share a pack, or to add it on Android, put the sound files and
`theme.txt` in one zip.

- **On Windows**: select the files, and choose **Send to** > **Compressed
  (zipped) folder** in the context menu.
- **On Linux**: in a terminal, in the pack's folder, type
  `zip ../lighthouse.zip *`.
- **On Android**: many file managers can make a zip, often with a
  **Compress** or **Zip** option for the files you have selected.

On Android, folders inside the zip do not matter: only the file names
count. If two files have the same name, the first is used.

## Adding a pack

### In the desktop app and the terminal clients

1. Open the packs folder. In the desktop app, **Open the packs folder**,
   in **Settings** > **Sounds**, opens it.
2. Make a folder there for the pack, named as you want the pack listed,
   such as `Lighthouse`.
3. Put the sound files in that folder, not in a folder inside it. If you
   unzip a pack, check that the sound files are directly in the pack's
   folder.
4. Choose the pack: **Sound pack** in **Settings** > **Sounds**, or
   `sounds Lighthouse` in a terminal client. A pack added while Settings
   is open is listed the next time you open Settings.

The packs folder is:

| System | Packs folder |
|--------|--------------|
| Windows | `%APPDATA%\Heimdall\sounds` |
| Linux | `~/.local/share/heimdall/sounds` (or `$XDG_DATA_HOME/heimdall/sounds`) |
| A portable copy | `data\sounds`, beside the program |

The terminal clients' `sounds` command says where the folder is, as
"Packs are folders in" and the folder.

To update a pack, replace its files, then choose the pack again to load
them.

### On Android

1. Copy the zip to your phone, if you made it elsewhere.
2. In **Settings** > **Sounds and vibration**, choose **Add a sound
   pack**, and pick the zip.
3. Heimdall copies the sounds in, so the zip can be moved or deleted
   afterward. It says "Added" with the pack's name and author and how many
   sounds it has, such as "Added Lighthouse, by Kim, with 6 sounds.", and
   chooses the pack.

A zip is not added, and Heimdall says why:

- Without a `theme.txt` naming both the pack and its author: "That zip has
  no theme.txt with a Name: and an Author: line, so it cannot be added."
- Without any file named for one of Heimdall's sounds: "No sounds in that
  zip have names Heimdall knows."

Adding a zip with the same name and author as a pack already added
replaces that pack. To update a pack, keep its name and author and add
the new zip.

**Sound pack** lists every pack you have added, with **None**, where the
built-in sounds play. Under the pack in use, Heimdall says how many of the
24 sounds it has, such as "Has 6 of 24 sounds; the rest are built-in."
**Remove this sound pack**, under it, asks first, then deletes its sounds,
including any you set with **Change**, and the built-in sounds play again.

## Checking a pack

- Play each sound: **Play** or **Play all** in **Settings** > **Sounds**,
  or `sounds play N` and `sounds play` in a terminal client. On Android,
  each sound has **Preview**.
- See which sounds are the pack's own: the list in **Settings** >
  **Sounds** says "(the pack's own)" or "(built in)", and `sounds show`
  says "the pack's own" or "built in".
- A file that will not load is named, with why, and the built-in sound
  plays in its place. The reason is one of "larger than 16 MB", "no sound
  in it", "not a sound file this app reads" or "its kind of sound is not
  supported", the last two with more detail.

## Vibration on a phone

On a phone, each sound also vibrates, with a pattern that follows the
built-in sound. A pack's file is felt as the built-in sound it replaces,
so the vibrations stay the same whatever the pack.

## How the built-in sounds are made

The built-in sounds are made by `tools/sounds/render_sounds.py`, in the
client's repository. None is a recording. The script also makes each
sound's vibration, and stops if two sounds of a style would feel the same.
It makes every sound of every style equally loud, and stops if one is off
by more than half a decibel. To change a built-in sound, change the script
and run it again. What it needs is at its top.
