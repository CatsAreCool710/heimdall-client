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
- desktop app: from its sounds setting, "Make a new pack from the built-in
  sounds" (Settings, Sounds; see [settings](settings.md)).

This writes the built-in sounds as WAV files, with a README listing them.
Replace the files you want, then choose the pack again to reload it.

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

In the desktop app, packs are chosen in its settings.

## The sounds

| File | Plays when |
|------|------------|
| `granted` | You can talk |
| `own_end` | You stop talking |
| `busy` | You cannot talk: someone else is, or it was refused |
| `cut_off` | Your turn is ended for you: time limit, admin or room |
| `time_warning` | Five seconds of your turn are left |
| `incoming_start` | Someone starts talking |
| `incoming_end` | Someone stops talking |
| `connected` | Logged in |
| `connection_lost` | The connection is lost or the session ends |
| `contact_online` | A contact comes online |
| `contact_offline` | A contact goes offline |
| `invitation` | Someone adds you as a contact or makes you an admin |
| `keys_changed` | A contact's keys changed |
| `message` | A text message comes |
| `message_sent` | Your text message is sent |
| `nudge` | Someone nudges you |
| `missed` | Turns you missed wait to be played |
| `announcement` | An announcement from the server's admins |
