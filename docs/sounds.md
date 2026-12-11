# Sounds and sound packs

Every sound the apps play can be changed with a sound pack.

## Where packs go

A sound pack is a folder in the `sounds` folder of the app's data folder:

| System | Folder |
|--------|--------|
| Windows | `%APPDATA%\Heimdall\sounds` |
| Linux | `~/.local/share/heimdall/sounds` |
| A portable copy | `data\sounds` beside the program |

The pack's name is its folder's name. It holds one file per sound, named
after the sound, such as `granted.wav` or `incoming_start.ogg`; case does
not matter. WAV, OGG Vorbis, FLAC and MP3 work; up to three seconds of
each is played, and files over 16 MB are not read. A sound the pack has no
file for plays the built-in one, so a pack can change only a few. A file
that will not load is named, and its built-in sound plays instead.

## Making a pack

The easiest start is to write the built-in sounds out as a new pack, then
replace the files you want:

- terminal clients: `sounds new NAME`;
- desktop app: Settings, Sounds, New pack (see [the desktop
  app](desktop-app.md#the-sounds-page)).

This writes the built-in sounds as WAV files, with a README listing them.
Change sounds one at a time with `sounds set N FILE` or the desktop app's
Change button, or replace the files yourself and choose the pack again to
reload it.

To share a pack, zip its folder; to install one, unzip it into `sounds`.

## Choosing a pack

In the terminal clients:

| Command | What it does |
|---------|--------------|
| `sounds` | Lists the packs. |
| `sounds NAME` | Uses a pack. |
| `sounds built-in` | Goes back to the built-in sounds. |
| `sounds new NAME` | Makes a pack from the built-in sounds. |
| `sounds play` | Plays every sound in turn. |
| `sounds show` | Lists each sound, numbered: on or off, the pack's own or built in. |
| `sounds play N` | Plays one, even when it is off. N is its number, its file name or the start of what it is for. |
| `sounds off N`, `sounds on N` | Turns one off or on. |
| `sounds set N FILE` | Copies your file into the pack in use as that sound. |
| `sounds reset N` | Takes the pack's own file out, so the built-in sound plays. |
| `sounds volume PERCENT` | How loud sounds play, 0 to 100, or `default` for 50. Voices are not changed. |

In the desktop app, all of this is on the Sounds page of its settings.

## Turning sounds off

A sound turned off does not play in any Heimdall app on this computer,
whatever the pack. Playing it on purpose (`sounds play N`, or Play in the
desktop app) still plays it, to hear what it is. Deafening also keeps the
sounds of others' turns starting and ending from playing.

## The sounds

| File | Plays when |
|------|------------|
| `granted` | You can talk |
| `own_end` | You stop talking |
| `busy` | You cannot talk: someone else is, or it was refused |
| `cut_off` | Your turn is ended for you: time limit, admin or room |
| `time_warning` | Five seconds of your turn are left |
| `deafened` | You deafen this device |
| `undeafened` | You undeafen it |
| `incoming_start` | Someone starts talking |
| `incoming_end` | Someone stops talking |
| `connected` | Logged in |
| `connection_lost` | The connection is lost or the session ends |
| `contact_online` | A contact comes online (not for those already online when you log in, who are counted instead) |
| `contact_offline` | A contact goes offline |
| `invitation` | Someone invites you to a channel |
| `contact_request` | Someone asks to add you as a contact |
| `keys_changed` | A contact's keys changed |
| `message` | A text message comes |
| `reply` | Someone answers one of your messages, in place of `message` |
| `reaction` | Someone reacts to one of your messages |
| `message_sent` | Your text message is sent |
| `nudge` | Someone nudges you |
| `missed` | Turns you missed wait to be played |
| `announcement` | An announcement from the server's admins |
