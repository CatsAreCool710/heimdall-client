# Settings, profiles and who can hear

This guide explains what Heimdall's settings do, in every app on this
computer. [The desktop app](desktop-app.md#the-settings-dialog) lists
each control in its **Account** and **Settings** dialogs.

## Your account's settings and this computer's

Heimdall keeps two kinds of settings:

- **Your account's**, which go to every device you use, in your
  encrypted account storage: your display name, status and status
  message, **Auto-join channels when a verified contact invites you**, how
  the lists are sorted, and each conversation's pin, **Mute
  notifications**, **Mute voice**, volume and read aloud. The server keeps
  this storage but cannot open it.
- **This computer's**: the push-to-talk key, audio, speech, sounds, how
  much history this computer keeps, scripting and the diagnostic log.

The audio settings (microphone, speakers, volumes, deafening, voice
activity, the effects, voice quality, sounds) hold for every Heimdall
app on this computer, and change at once. They are saved in `audio.json`
in the data folder.

## In the terminal clients

`settings list` shows every setting, its value, whose it is and what it
takes. `settings get NAME` shows one, and `settings set NAME VALUE`
changes it. In `heimdall-tui`, F9 shows them. See [the terminal
clients](terminal-clients.md#settings).

| Name | Whose | Takes |
|------|-------|-------|
| `display-name` | account | a name of up to 64 characters, or `none` |
| `status` | account | `available`, `away`, `busy` or `invisible` |
| `status-message` | account | up to 100 characters, or `none` |
| `auto-join` | account | `on` or `off`; `off` to start with |
| `sort` | account | `added` (to start with), `name`, `online` or `recent` |
| `sort-here` | this computer | `added`, `name`, `online` or `recent`, or `account` (to start with) |
| `say-listeners` | this computer | `on` (to start with) or `off` |
| `noise-suppression` | this computer | `off` (to start with), `low`, `medium` or `high` |
| `echo-cancellation` | this computer | `on` or `off` (to start with) |
| `auto-gain` | this computer | `on` or `off` (to start with) |
| `duplex` | this computer | `full` (to start with) or `half` |
| `when-too-slow` | this computer | `turn-off` (to start with), `warn` or `nothing` |
| `vox` | this computer | `on` or `off` (to start with) |
| `vox-sensitivity` | this computer | `lowest`, `very-low`, `low`, `medium` (to start with), `high` or `very-high` |
| `vox-hang` | this computer | `500`, `1000` (to start with), `1500`, `2000` or `3000` milliseconds |
| `mic-volume` | this computer | `0` to `200` percent; `100` to start with |
| `output-volume` | this computer | `0` to `100` percent; `100` to start with |
| `sound-style` | this computer | a style's name, as `sounds style` lists them |
| `sounds-volume` | this computer | `0` to `100` percent; `50` to start with |
| `replay-speed` | this computer | `100` (to start with), `125`, `150`, `175` or `200` |
| `while-talking` | this computer | `play`, `quieter` (to start with) or `silent` |
| `hear-yourself` | this computer | `on` or `off` (to start with) |
| `sync-volumes` | this computer | `on` (to start with) or `off` |
| `quality` | this computer | `auto` (to start with), `ultra-low`, `very-low`, `low`, `medium`, `standard` or `high` |
| `sounds` | this computer | a pack's name, or `built-in` (to start with) |
| `history-messages` | this computer | a number; `10000` to start with |
| `history-turns` | this computer | a number of voice messages; `1000` to start with |
| `history-megabytes` | this computer | a number; `200` to start with |
| `log` | this computer | `off`, `normal` (to start with), `detailed` or `everything` |

`log everything` lasts until Heimdall next starts; then it is `normal`
again.

A conversation's own settings are in the `channel` and `contact`
commands: `mute` and `unmute`, `voice off` and `voice on`, `read on`,
`off` or `default`, `volume`, and `pin` and `unpin`.

## Your profile

Your display name and status message are your profile. It is encrypted
with a key that only your contacts and the members of your conversations
get, so the server knows only your address. People see "Sam Jones
(sam@example.org)" where they saw the address before, and the app shows
the address for anyone whose profile it does not have. When you remove a
contact, your account changes to a new profile key, so they cannot read
your profile from then on. See
[privacy](../protocol/docs/privacy.md#profiles).

## Being invisible

Invisible shows you as offline to your contacts, with no status message,
and leaves you out of the online counts. Talking or writing still shows
you for that moment. It does not hide everything: the server still knows
you are connected, and the members of your conversations still see that
you are in them and count you among those who can hear. Your profile does
not change, so going invisible looks the same as going offline.

## Who can hear

Each conversation in the list says how many can hear and how many are
online, as in "Testers: channel, 4 can hear, 2 online".

- **Can hear** counts every other account with a device in the
  conversation's encrypted group, worked out on your computer. They get
  the keys to what is said there, online or not, visible or not. While
  the app is still checking who is in a conversation, such as right after
  someone's keys changed, talking there waits and the count says "nobody
  else can hear". The count comes back once the check is done.
- **Online** is who is connected now.
- **Who can hear** (Ctrl+Shift+W in the desktop app; `channel hear` and
  `contact hear` in the terminal clients) lists them with their display
  name, address, how many devices and whether you verified them.
- When the group changes, the app says so, as in "Sam joined Testers."
- Starting to talk says "To Testers, 4 can hear", unless you turn that
  off: **Announce who can hear when I talk** in the desktop app, or
  `say-listeners`.
- If someone you have not verified joined an invite-only conversation
  since you last talked there, the app warns you before you talk. Talking
  again talks anyway.
- In a contact's conversation, anyone besides the two of you is named in
  a warning at once, and the row says "someone else is in this
  conversation". Such a device fails every member's checks and is
  removed.

## Audio on this computer

### Microphone and speakers

- **Microphone** and **Speakers**: the system's default to start with, or
  one by name. A device that is not connected is remembered and used
  again when it is back; the system's default plays meanwhile.
- **Microphone volume** (`mic-volume`) turns the microphone up or down
  before anything else hears it, up to twice as loud for a quiet one.
- **Volume of everything Heimdall plays** (`output-volume`) is for voices
  and sounds together, under the system's own volume.

### The effects

The microphone goes through echo cancellation first, then noise
suppression, then automatic gain, so gain does not lift the noise.

- **Noise suppression** (`noise-suppression`) removes background noise
  from your microphone before your voice is sent. Off to start with.
  Low removes some and keeps a little of the room, so voices sound
  natural. Medium removes as much as it can. High does that and also
  silences the gaps between words. It works best on steady noise, such as
  fans, hum and traffic. Your voice goes out 10 milliseconds later with
  it on.
- **Echo cancellation** (`echo-cancellation`) stops your speakers being
  heard through your microphone, for talking without headphones. Off to
  start with.
- **Automatic gain** (`auto-gain`) evens out how loud your voice is sent,
  for a quiet microphone or a voice that comes and goes. Off to start
  with.
- **If this device is too slow for these effects** (`when-too-slow`): on
  a device too slow or too busy for them, they would make your voice
  arrive later and later. Then they are turned off until you stop talking,
  and you are told (to start with); or kept on, and you are warned that
  your voice may lag; or kept on silently, noted only in the log.

### While you talk

- **Hear others while talking (duplex)** (`duplex`): with full duplex, to
  start with, others' voices and sounds play while you talk. Half duplex
  silences every voice and sound while you talk, and what was said
  meanwhile is not played later. Only your own talking sounds still play.
- **Other conversations while you talk** (`while-talking`): other
  conversations' voices play quieter to start with, so speakers do not
  carry them into your microphone. They can play as usual instead, or be
  silent; then what they say while you talk is not played. Sounds are
  never lowered.
- **Hear yourself when you talk from another device of your account**
  (`hear-yourself`): off to start with. When you talk from another
  device, this one says so, as in "You are talking in Lobby from another
  device.", and does not play your voice. Turn it on to hear it here too.

### Deafen

**Deafen** stops every voice, and the sounds of others starting and
stopping, until you turn it off. Who is talking is still announced. It
stays on when Heimdall starts again. Off to start with.

### Missed voice messages

**Speed of missed voice messages** (`replay-speed`) plays them 1.25 to 2
times as fast, at the same pitch. Normal speed to start with. Live voice
always plays at normal speed. Missed voice messages are only downloaded
when you play them.

### Voice activity

Voice activity starts talking when you speak and stops when you go quiet,
with no key: **Talk** > **Voice activity** (Ctrl+Shift+H) in the desktop
app, F7 in `heimdall-tui`, or `settings set vox on`. Off to start with.

While it is on, the microphone listens on this computer all the time, to
hear when you speak; nothing is sent until you do. The 0.3 seconds before
it heard you are sent first, so your first word is whole. When you start
talking with the push-to-talk key instead, voice activity does not stop
you: you stop when you choose.

Voice activity does not start while someone else is heard, so your
speakers cannot set it off and it never interrupts whoever is talking.

- **Voice activity sensitivity** (`vox-sensitivity`): how sure it must be
  that you are speaking, and for how long, before talking starts. Lowest
  counts only clear speech that goes on for 0.15 seconds, for a loud room.
  Then come Very low (0.1 seconds), Low, Medium (to start with), High, and
  Very high, which counts quiet speech after 0.03 seconds, for a quiet
  room.
- **Stop talking after silence of** (`vox-hang`): how long it waits after
  you stop speaking, from half a second to 3 seconds. 1 second to start
  with, so a pause for breath does not stop it.

### Voice quality and weak connections

Your voice goes as packets that are all the same size, so their sizes say
nothing about what you say. **Voice quality I send** (`quality`) is
**Auto**, to start with, or one of:

- **Ultra low**: about 10 kbit/s in all, a packet every 120 milliseconds.
  Robotic, but clear enough, for the worst connections. Others hear you
  100 milliseconds later.
- **Very low**: about 22 kbit/s, telephone sound, a packet every 60
  milliseconds. Others hear you 40 milliseconds later.
- **Low**: about 26 kbit/s, a packet every 60 milliseconds, a little less
  clear than standard.
- **Medium**: about 37 kbit/s, a packet every 40 milliseconds.
- **Standard**: about 67 kbit/s, a packet every 20 milliseconds.
- **High**: about 91 kbit/s, a packet every 20 milliseconds, the
  clearest. It needs a microphone that records at 44.1 or 48 kHz; from a
  slower one, your voice goes at standard.

Each packet carries about 107 bytes besides the voice: its encryption,
its number, and the network's own headers. That is why the lower
qualities send fewer, longer packets.

**Auto** sends at standard. The next time you talk, it goes one step
lower if your connection could not keep up the last time, down to ultra
low. It comes back up a step after three smooth times, to standard at
most. High is only ever chosen. This is how this computer sends: you hear
each talker as they send. A channel's admins can set the lowest and
highest voice quality members send there, and your app follows it.

Each packet also carries a copy of the one before, so one lost on the way
is rebuilt from the next. A voice waits a moment before it plays, to ride
out packets that come unevenly: 0.2 seconds to start with, growing up to
0.8 seconds when a voice runs dry, and coming back down while voice plays
smoothly.

### Sounds

**Sound volume (not voices)** (`sounds-volume`) is how loud Heimdall's
sounds play, from 0% to 100% of the sound file; 50% to start with. It
does not change voices. [Sounds and sound packs](sounds.md) covers the
rest.

## Pinning and sorting

A pinned conversation stays at the top of its list. The rest follow in
the order chosen: in the order added (to start with), by name, online
first (then by name), or most recent first, from this device's history.
Echo is sorted like any other; pin it to keep it first.

Pins and the order go to every device of your account. A device can also
have its own, which counts there instead: a conversation pinned or not
pinned here, and an order of its own, until set back to the same as the
account's.

- In the desktop app: **Conversations** > **Pin to the top**
  (Ctrl+Shift+T), and **Pinned on this computer** in a conversation's
  **Conversation settings...**; **Account** > **Lists** and **Settings**
  > **Lists** for the order.
- In the terminal clients: `contact pin`, `contact unpin`, `contact pin
  here`, `contact unpin here` and `contact pin here account`, the same
  under `channel`, and `settings set sort` and `settings set sort-here`.

Rows say ", pinned", ", pinned here" or ", not pinned here".

## Mute notifications, Mute voice, volume and read aloud

**Mute notifications** makes a conversation's messages and nudges
silent: no sound and nothing spoken. They are still saved in its history.
The terminal clients do not print them as they arrive; `history` shows
them.

**Read aloud** can be on, off, or follow the app's own setting, **Read
messages aloud as they arrive**, which is on to start with.

**Mute voice** stops anyone in a conversation being heard, and their
talking is not announced. Muting a contact's voice mutes them everywhere,
channels included; muting a channel's voice mutes everyone in it.

**Volume** is how loud a conversation's voices play, from 0% to 200%;
100% is unchanged. A contact's volume is their voice wherever you hear
it, in channels too. A channel's volume is everyone in it, and multiplies
with each contact's own: a channel at 50% and Kim at 150% plays Kim at 75%
there. **Mute voice** does not change the volume.

While **Sync conversation volumes across your devices** is on (to start
with), a conversation's volume goes to every device of your account,
unless this device has its own: **Volume applies to** in the desktop
app's **Conversation settings...**, or `contact volume here` and `channel
volume here` in the terminal clients, with `here account` to follow the
account's again. With syncing off, the account's volumes do not count on
this device, and every volume set here stays here.
