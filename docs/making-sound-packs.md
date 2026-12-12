# Making a sound pack

A sound pack replaces some or all of Heimdall's sounds with your own. One
pack works in every Heimdall app: the desktop app, the terminal clients and
the Android app. This page is about making one. [Sounds and sound
packs](sounds.md) says where packs go, how to choose one, and lists every
sound.

## Start from the built-in sounds

Write the built-in sounds out as a new pack, then replace the ones you want:

- terminal clients: `sounds new NAME`;
- desktop app: Settings, Sounds, New pack.

This makes a folder named for the pack, with every sound of the style in use
as a WAV file and a README listing them. You only need files for the sounds
you change: a sound with no file plays the built-in one.

## Name each file for its sound

Each file is named for the sound it replaces, such as `granted.wav` or
`incoming_start.ogg`. The names are in the table at the end of [Sounds and
sound packs](sounds.md#the-sounds); case does not matter. A file with any
other name is ignored.

## File formats

| | |
|---|---|
| Formats | WAV, OGG Vorbis, FLAC or MP3 |
| Channels | Mono is best. Stereo is mixed down to mono |
| Sample rate | Any; 48 kHz is what the built-in sounds use |
| Length | Up to three seconds of each file is played. Keep most sounds under half a second |
| Size | Up to 16 MB a file on a computer, 5 MB on a phone, 50 MB for a whole pack on a phone |

## Make them equally loud

Every built-in sound is the same loudness: -20 LUFS, with peaks below
-1 dBFS. Make yours match, so that none jumps out or gets lost:

1. Use a loudness normalizer in your audio editor, set to -20 LUFS and a
   true peak of -1 dB.
2. Very short sounds, under a tenth of a second, measure unreliably. Check
   them by ear against the built-in sounds: play yours and the built-in one
   one after the other (`sounds play N`, or Play in the desktop app).
3. Do not make a sound louder to make it noticeable. Make it different
   instead: another pitch, rhythm or length.

The sounds volume setting (`sounds volume`, or the desktop app's Sounds
page) turns every sound up or down together. It does not change voices.

## Good sounds for push-to-talk

- **Keep the talking sounds short.** `granted` plays as you start talking:
  over a quarter of a second, and it covers your first word. `incoming_start`
  plays as someone starts: a long one hides what they say first.
- **Start at once.** Cut silence from the start of each file. A sound that
  starts late seems slow.
- **Make each one distinct.** You hear many of them without looking. Two
  sounds that differ only in loudness are hard to tell apart. Pitch, rhythm
  and length are easy.
- **Pair opposites.** Starting and stopping, online and offline, deafen and
  undeafen are easiest to learn as the same sound rising and falling.
- **No speech.** Spoken words in a sound clash with a screen reader talking
  at the same time.
- **Keep high sounds soft.** High, sharp sounds tire the ear when heard
  often, as `message` and `incoming_start` are.

## Vibration on a phone

On a phone, each sound also vibrates. A pack's file is felt as the built-in
sound it replaces, so the vibrations stay the same whatever the pack.

## Try it

- `sounds play` plays every sound, one after another, as the pack plays
  them.
- `sounds show` lists each sound: the pack's own, or built in.
- A file that does not load is named, and its built-in sound plays instead.

After replacing files yourself, choose the pack again to load the new files.

## Share it

To share a pack, zip its folder. To make the zip installable on a phone too,
add a file named `theme.txt` to it:

```text
name: Lighthouse
author: Your name
description: Soft foghorns and bells.
```

`name` and `author` are needed; `description` is optional. The keys can be
in any case, and `=` works in place of `:`. A name or author is cut to 80
characters, a description to 200. A computer ignores the file.

On a phone:

- A zip without a `theme.txt` naming both, or with no file named for a
  Heimdall sound, is not added.
- Folders inside the zip do not matter: only file names count. If two files
  have the same name, the first is used.
- A file over 5 MB, or past 50 MB for the whole pack, is left out, and the
  rest of the pack is added.
- Adding a zip with the same name and author as one already installed
  updates it.

To install a pack on a computer, unzip it into the `sounds` folder ([where
packs go](sounds.md#where-packs-go)). On Android, add the zip on the Sounds
page.

Only share sounds you made or have the right to share.

## How the built-in sounds are made

The built-in sounds are made by `tools/sounds/render_sounds.py` in the
client's repository. None is a recording. The script also makes each sound's
vibration, and sets every sound to the same loudness: it reads each file
back and stops if one is off by more than half a decibel. To change a
built-in sound, change the script and run it again (it says what it needs
at its top).
