# Settings, profiles and who can hear

Heimdall keeps two kinds of settings:

- **Your account's**, which go to every device you use through your
  encrypted account storage: your display name, status and status
  message, auto-joining invites, and each conversation's pin, Mute
  notifications, Mute voice, volume and read-aloud settings. The server
  stores it but cannot open it.
- **This computer's**: the push-to-talk key, speech, sounds, how much history this
  computer keeps, scripting and the diagnostic log.

## In the desktop app

File, Account and File, Settings (Ctrl+comma) are laid out with a tab for
each category, then OK, Cancel and Apply.
Ctrl+Tab and Ctrl+Shift+Tab move between the tabs, and Tab from the tabs
to the controls and on to the buttons; each control has its label just
before it.

Account:

| Category | What is in it |
|----------|---------------|
| Profile | Display name, status (available, away, busy or invisible) and status message. |
| Invites | Auto-join channels when a verified contact invites you; the invites waiting. Inviting someone to this server is in Admin, Invite someone to this server. |
| Security | Change password; authenticator app, backup codes and passkeys; your account page. |
| Keys and devices | Devices; linking a device; creating a new recovery key; changing keys; starting over. |
| Lists | How the conversation lists are sorted on every device. |

Settings:

| Category | What is in it |
|----------|---------------|
| Talking | The push-to-talk key; a global push-to-talk key that works from any app (none by default); whether you hold it to talk (double-tap to lock talking on) or press it to start and stop; announce who can hear when you start talking (on by default). |
| Input | Microphone and its volume, voice activity, noise suppression, echo cancellation, automatic gain, what to do if this device is too slow for these effects, and voice quality. |
| Output | Speakers and the volume of everything Heimdall plays, deafen (also Ctrl+Shift+D), whether you hear others while you talk (duplex), other conversations while you talk, hearing yourself from your other devices, syncing volumes, and how fast missed voice messages play. |
| Sounds | The sound pack, the sound volume, and each sound to play, turn on or off, or change (see [sounds](sounds.md)). |
| Speech | Speak announcements (also Ctrl+Shift+S); read messages aloud as they arrive. |
| History | Most messages and voice messages saved per conversation, and most space in all (10,000, 1,000 and 200 MB unless you change them); clear all history. |
| Scripting | Let scripts and other programs control Heimdall (see [scripting](scripting.md)). |
| Diagnostics | The diagnostic log (off, normal, detailed or everything) and its folder. Everything lasts until Heimdall next starts. |
| Lists | How the conversation lists are sorted on this computer, or the same as your account. |
| Window | Whether closing, minimizing or starting puts Heimdall in the notification area (all off by default). |

The Status menu (Ctrl+1 to Ctrl+4, Ctrl+Shift+M) and the Conversations
menu's Mute notifications (Ctrl+Shift+U), Mute voice, Pin to the top (Ctrl+Shift+T) and Conversation
settings are shortcuts to the same settings.

## In the terminal clients

`settings list` shows every setting, its value, whose it is and what it
takes. `settings get NAME` shows one; `settings set NAME VALUE` changes it.
In `heimdall-tui`, F9 (or `settings` on its own) shows them in a pane:
Enter on one puts `settings set NAME ` on the command line.

| Name | Whose | Takes |
|------|-------|-------|
| `display-name` | account | a name of up to 64 characters, or `none` |
| `status` | account | `available`, `away`, `busy` or `invisible` |
| `status-message` | account | up to 100 characters, or `none` |
| `auto-join` | account | `on` or `off` |
| `sort` | account | `added`, `name`, `online` or `recent` |
| `sort-here` | this computer | `added`, `name`, `online` or `recent`, or `account` |
| `say-listeners` | this computer | `on` or `off` |
| `noise-suppression` | this computer | `off`, `low`, `medium` or `high` |
| `echo-cancellation` | this computer | `on` or `off` |
| `auto-gain` | this computer | `on` or `off` |
| `duplex` | this computer | `full` or `half` |
| `when-too-slow` | this computer | `turn-off`, `warn` or `nothing` |
| `vox` | this computer | `on` or `off` |
| `vox-sensitivity` | this computer | `lowest`, `very-low`, `low`, `medium`, `high` or `very-high` |
| `vox-hang` | this computer | `500`, `1000`, `1500`, `2000` or `3000` |
| `mic-volume` | this computer | `0` to `200` (percent; `100` by default) |
| `output-volume` | this computer | `0` to `100` (percent; `100` by default) |
| `sound-style` | this computer | a style's name, as `sounds style` lists them |
| `sounds-volume` | this computer | `0` to `100` (percent) |
| `replay-speed` | this computer | `100`, `125`, `150`, `175` or `200` |
| `while-talking` | this computer | `play`, `quieter` or `silent` |
| `hear-yourself` | this computer | `on` or `off` |
| `sync-volumes` | this computer | `on` or `off` |
| `quality` | this computer | `auto`, `ultra-low`, `very-low`, `low`, `medium`, `standard` or `high` |
| `sounds` | this computer | a pack's name, or `built-in` |
| `history-messages` | this computer | a number |
| `history-turns` | this computer | a number |
| `history-megabytes` | this computer | a number |
| `log` | this computer | `off`, `normal`, `detailed` or `everything` |

`log everything` lasts until Heimdall next starts; then it is `normal`
again. `settings report FILE` saves a diagnostic report, a zip file, to
FILE: see [troubleshooting](troubleshooting.md#a-diagnostic-report).

A conversation's own settings: `channel mute` and `channel unmute`
(notifications), `channel voice off` and `channel voice on` (voice),
`channel read on`, `off` or `default`, `channel pin` and `channel unpin`
(and the same under `contact`), for the selected conversation or one
named after it.

## Your profile

Your display name and status message are your **profile**. It is
encrypted with a key that only your contacts and the members of your
conversations get, so the server knows only your address. People see
"Sam Jones (sam@example.org)" where they saw the address before, and the
app falls back to the address for anyone whose profile it has not got.
When you remove a contact, your account switches to a new profile key, so
they cannot read your profile from then on. See
[privacy](../protocol/docs/privacy.md#profiles) for the details.

## Being invisible

Invisible shows you as offline to your contacts, with no status message,
and leaves you out of the online counts. Talking or writing still shows
you for that moment. It does not hide everything: the server still knows
you are connected, and the members of your conversations still see that
you are in them and count you among those who can hear. Your profile is
not changed, so going invisible looks the same as going offline.

## Who can hear

Each conversation in the list reads like "Testers: channel, 4 can hear, 2
online". **Can hear** counts every other account with a device in the
conversation's encrypted group, worked out on your computer: they get the
keys to what is said there, online or not, visible or not. While the app
is still checking who is in a conversation, such as just after someone's
keys changed, talking there waits and it says nobody can hear; the count
comes back once the check is done, usually within a few seconds.
**Online** is who is connected now.

- Who can hear (Ctrl+Shift+W; `channel hear`, `contact hear`) lists them
  with their display name, address, how many devices and whether you
  verified them.
- When the group changes, the app says so: "Sam joined Testers", "Sam left
  Testers".
- Starting to talk says "To Testers, 4 can hear", unless you turn
  `say-listeners` off.
- If someone you have not verified has joined an invite-only
  conversation since you last talked there, the app warns you before you
  talk (a message box in the desktop app); talking again talks anyway.
- In a contact's conversation, anyone besides the two of you is named in a
  warning straight away. Such a device fails every member's checks and is
  removed.

## Audio on this computer

The microphone, the speakers, deafening, noise suppression, other voices
while you talk, hearing yourself, syncing volumes, voice quality, the sounds
volume, which sounds are off, and each conversation's own volume here
are this computer's, and hold for every Heimdall app on it: the desktop app's
Settings, Input, Output and Sounds, or the terminal clients' `audio`,
`sounds` and `settings` commands. They are saved in `audio.json` in the data folder. A device that
is not connected is remembered and used again when it is back; the system's
default plays meanwhile.

The microphone volume (`mic-volume`) turns the microphone up or down
before anything else hears it, up to twice as loud for a quiet one;
voice activity, noise suppression and the rest work on what it gives. The
output volume (`output-volume`) is for everything Heimdall plays, voices
and sounds, under the system's own volume.

The microphone goes through echo cancellation first, then noise
suppression, then automatic gain, so gain does not lift the noise.
Voice activity listens after echo cancellation and noise suppression,
so speakers and room noise set it off less.

Deafen stops every voice playing, and the sounds of others starting and
stopping, until it is turned off; who is talking is still announced. It stays on when
Heimdall starts again.

Noise suppression removes background noise from your microphone before
your voice is sent, with a neural network made for speech. It is off by
default. Low removes some and keeps a little of the room, so
voices sound natural; Medium removes as much as it can; High does that
and also silences the gaps between words. It works best on steady noise
like fans, hum and traffic. Your voice goes out 10 ms later with it on.

Echo cancellation stops your speakers being heard through your
microphone, for talking without headphones while others' voices play.
Automatic gain evens out how loud your voice is sent, for a quiet
microphone or a voice that comes and goes. Both are off by default: with
headphones, or a microphone at a steady distance, you need neither.

Echo cancellation, automatic gain and noise suppression take work. On a
device too slow or too busy for them, they would make your voice arrive
later and later while you talk. When that happens (Settings, Input, "If
this device is too slow for these effects", or `settings set
when-too-slow`), they are turned off until you stop talking, and you are
told (`turn-off`, the default); or kept on, and you are warned your voice
may lag (`warn`); or kept on silently, noted only in the log (`nothing`).
You are told at most once per session.

While you talk, other conversations' voices play quieter by default, so
speakers do not carry them into your microphone. They can play as usual
instead, or be silent: then what they say while you talk is not played.
Sounds are never lowered.

Missed voice messages can play faster (Settings, Output, "Speed of missed
voice messages", or `settings set replay-speed 150`): 1.25 to 2 times as
fast, at the same pitch, so voices do not sound high. Live voice always
plays at normal speed.

Full duplex is the default: while you talk, others' voices play as above,
and sounds play. Half duplex (Settings, Output, "Hear others while
talking", or `settings set duplex half`) silences every voice and sound
while you talk, until you stop talking; what was said meanwhile is not
played later. Only your own talk sounds still play: you can talk, busy,
a few seconds left, cut off, and stop.

When you talk from another device of your account, this one says so, as
in "You are talking in Lobby from another device.", and does not play your
voice. Turn on "Hear yourself" (the desktop app's Settings, Output, or
`settings set hear-yourself on`) to hear it here too.

### Voice activity

Voice activity starts talking when you speak and stops when you go
quiet, with no key: Ctrl+Shift+H in the desktop app (Talk, Voice
activity), F7 in the terminal UI, `audio vox` (or `audio
voice-activity`), or `settings set vox on`. It is off by default.

While it is on, the microphone listens on this computer all the time, to
hear when you speak; nothing is sent until you do. The moment before it
heard you, 0.3 seconds, is sent first, so your first word is whole. That
is never sent when you start talking with the push-to-talk key, and voice
activity never stops you then: you stop when you choose.

Voice activity does not start while someone else is heard, so your
speakers cannot set it off and it never interrupts whoever is talking.
Echo cancellation helps it further on speakers.

- **Voice activity sensitivity** (`vox-sensitivity`): how sure it must be
  that you are speaking, and for how long, before talking starts. Lowest counts only
  clear speech that goes on for 0.15 seconds, for a loud room; then very
  low (0.1 seconds), low, medium (the default), high, and very high, which
  counts quiet speech after 0.03 seconds, for a quiet room. What you said
  just before it starts is sent all the same.
- **Pause before it stops** (`vox-hang`): how long it waits after you
  stop speaking: 0.5 to 3 seconds, 1 second by default, so a pause for
  breath does not stop it.

### Voice quality, and weak connections

Your voice goes as constant-size packets, so their sizes say nothing of
what you say. How clearly it goes (Settings, Input, "Voice quality I
send", or `settings set quality`) is auto (below) or one of:

- **Ultra low**: Codec2 at 1,600 bit/s, a packet every 120 ms, about
  10 kbit/s with what each packet carries besides. Robotic, but clear
  enough, for the worst connections. Others hear you 100 ms later.
- **Very low**: Opus at 8 kbit/s, to the telephone's band, a packet every
  60 ms, about 22 kbit/s in all. Others hear you 40 ms later.
- **Low**: Opus at 12 kbit/s, a packet every 60 ms, about 26 kbit/s in
  all, a little less clear than standard.
- **Medium**: Opus at 16 kbit/s, a packet every 40 ms, about 37 kbit/s in
  all.
- **Standard**: Opus at 24 kbit/s, a packet every 20 ms, about
  67 kbit/s in all.
- **High**: Opus at 48 kbit/s, a packet every 20 ms, about
  91 kbit/s in all. It needs a microphone that records at 44.1 or 48 kHz;
  from a slower one your voice goes at standard.

Each packet carries some 107 bytes besides the voice: its encryption (up
to 44 bytes), its number, and the network's own headers (over QUIC and
IPv4). That is why the lower qualities send fewer, longer packets, and
why the figures are not much smaller than the voice's own bitrates
suggest.

It is how this computer sends: what you hear is as each talker sends it.
**Auto**, the default, sends at standard; the next time you talk it goes
one step lower if your connection could not keep up the last time
(packets lost, a long round trip, or sending falling behind), down to
ultra low; it comes back up a step after three smooth times, to standard
at most. High is
only ever chosen, as it takes the most data. A channel's admins may set the lowest
and highest voice quality members may send there (`channel quality`, or
the desktop app's Channel, Channel settings, Voice quality); your app
follows it.

Each packet carries a copy of the one before (Opus's in-band FEC, or the
whole Codec2 packet before), so one lost on the way is rebuilt from the
next, and a voice waits a moment
before it plays, to ride out packets that come unevenly. That wait is
0.2 seconds by default; when a voice runs dry, it grows, up to 0.8
seconds, and it comes back down while voice plays smoothly. Missed voice
messages are only downloaded when you play them.

The sound volume is how loud Heimdall's sounds play, from 0% to 100% of
the sound file; it is 50% by default. It does not change voices.

## Pinning and sorting

A pinned conversation stays at the top of its list. The rest follow in
the order chosen: as they were added (the default), by name, online first
(then by name), or most recent first, from this device's history. The
test contact Echo is sorted like any other; pin it to keep it first.

Pins and the order go to every device of your account. A device can
also have its own, which counts there instead: a conversation pinned or
not pinned here, and an order of its own, until set back to "the same as
the account's". In the desktop app: Conversations, Pin to the top
(Ctrl+Shift+T), and Conversations, Conversation settings for this
computer's own pin; Account, Lists and Settings, Lists for the order. In
the terminal clients: `contact pin`, `contact unpin`, `contact pin here`,
`contact unpin here` and `contact pin here account` (and the same under
`channel`), and `settings set sort` and `settings set sort-here`. Lists
say ", pinned", ", pinned here" or ", not pinned here".

## Mute notifications, Mute voice, volume and read aloud

Mute notifications makes a conversation's messages and nudges silent: no
sound, nothing spoken, though they are still saved in its history. Read aloud can
be on, off, or follow the app's own setting (Settings, Speech, "Read
messages aloud as they arrive", on by default). The terminal clients do
not print the messages of a conversation with notifications muted or
read aloud off as they arrive; `history` shows
them.

Mute voice stops anyone in a conversation being heard, and their talking
is not announced. Muting a contact's voice mutes them everywhere,
channels included; muting a channel's voice mutes everyone in it.

Volume is how loud a conversation's voices play, from 0% to 200%; 100% is
unchanged. A contact's volume is their voice wherever you hear it, in
channels too. A channel's volume is everyone in it, and multiplies with
each contact's own: a channel at 50% and Kim at 150% plays Kim at 75%
there. Mute voice does not change the volume setting.

A conversation has one volume. While "Sync conversation volumes across
your devices" is on (Settings, Output, or `settings set sync-volumes`; on
by default), it goes to every device of your account, unless this device
has its own: in the desktop app's Conversation settings, the volume
"applies to" all your devices or this device only, and in the terminal
clients `contact volume here` and `channel volume here` set this device's
own, `here account` follows the account's again. With syncing off, the
account's volumes do not count on this device, and every volume set here
stays here. This device's own are saved in its `audio.json`, for each
account separately.
