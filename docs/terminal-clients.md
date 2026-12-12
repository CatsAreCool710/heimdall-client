# The terminal clients

Heimdall has two programs for a Linux console or terminal. Both run on
Linux only; on Windows, use [the desktop app](desktop-app.md).

- `heimdall-cli` prints everything as plain lines and takes commands on one
  input line, so a console or terminal screen reader reads it as it comes.
- `heimdall-tui` is a full-screen terminal app: your conversations, the
  selected one's history, an activity log and a command line, one above
  another. It needs no desktop, so it works on a server, a small
  single-board computer or over a remote shell.

Both take the same commands. `heimdall-cli` can also be used:

- **as one-shot commands** from a shell or a script, such as
  `heimdall-cli talk Lobby`, which control the Heimdall already running on
  this computer, then exit;
- **in the background**, with `heimdall-cli daemon`, as a systemd user
  service, for scripts, key bindings and the other terminal programs.

Only one Heimdall program logs in on a computer at a time. The others
control it through the control socket (see [scripting](scripting.md)):
`heimdall-cli` on its own, `heimdall-tui` without an address, and every
one-shot command control the Heimdall that is already running, whether it
is the desktop app, the daemon or the other terminal program.

## Starting heimdall-cli

```sh
heimdall-cli
heimdall-cli kim@example.org
heimdall-cli login kim@example.org
```

- `heimdall-cli` on its own controls the Heimdall already running on this
  computer, with no login of its own, and says "Heimdall is already running
  on this computer; this terminal controls it, with no login of its own. To
  log in here instead, run heimdall-cli login." It opens its input line
  once that Heimdall says it is connected, or after 8 seconds, and throws
  away what was typed before. If no Heimdall is running, it logs in itself
  with the saved login, or asks for your address and password.
- `heimdall-cli ADDRESS` logs in itself as that address.
- `heimdall-cli login [ADDRESS]` always logs in itself, with your password
  (or a link, or the browser), and saves the login, which the daemon uses
  too. If Heimdall already runs on this computer, the login is saved for
  it, `heimdall-cli login` says so, and exits: restart the background
  Heimdall if it was logged in before
  (`systemctl --user restart heimdall.service`). Otherwise it stays as the
  interactive client.

`heimdall-cli` needs a terminal to log in or to take commands one after
another. Without one, it says "heimdall-cli needs a terminal to log in or
to take commands one after another. Without one, give it a command to run,
such as heimdall-cli list, or run heimdall-cli daemon."

### heimdall-cli options

Options go before a command's words.

| Option | Meaning |
|--------|---------|
| `-a`, `--address ADDRESS` | Your address, name@domain. Without one, the last address used. |
| `-s`, `--server SERVER` | The server, if it cannot be found from the address's domain: a host, `host:port`, or a `ws://` or `wss://` URL. Without one, the server last used with that address. See [logging in](logging-in.md). |
| `--no-remember` | Do not stay logged in on this computer. Off to start with: the login is saved. |
| `-b`, `--browser` | Log in by approving the app on the server's web page, with a short code, instead of typing your password here. Off to start with. |
| `-y`, `--yes` | Answer yes to a one-shot command's question, such as removing a contact. Off to start with: the command asks, and does nothing. |
| `--audio-driver DRIVER` | The sound system: `pipewire`, `pulse`, `alsa` or `oss`. Without one, the first that works. The environment variable `HEIMDALL_AUDIO_DRIVER` sets it too. |
| `-h`, `--help` | Help. |
| `-V`, `--version` | The version. |

`heimdall-cli login` also takes `--link`; `heimdall-cli daemon` takes an
address after it; `heimdall-cli account signup` takes its own options (see
[logging in](#logging-in)).

## Logging in

```sh
heimdall-cli login kim@example.org
heimdall-cli login --link
heimdall-cli --browser login kim@example.org
heimdall-cli account signup kim@example.org
heimdall-cli account signup --invite
```

- `login` asks "Password for ADDRESS: " without showing what you type,
  then saves the login: in the system keyring, or where there is none, in
  a file only you can read (`~/.local/share/heimdall/tokens/`).
  `--no-remember` saves nothing.
- `login --link` asks "Paste the link (it is not shown): ". It takes a
  login link from the account web page; an invite link, which opens
  sign-up; or a channel link, joined once you are logged in. A login link
  works like a password, so it is never taken on the command line.
- `--browser` prints a web address and a short code. Open the address in
  a browser, on this or any other device, log in there with your password
  or a passkey, and type the code; `heimdall-cli` logs in by itself once
  you approve it. It says how many minutes the code works for; Control+C
  cancels.
- `account signup [ADDRESS]` creates a new account, then logs in and
  saves the login. It asks for the address if it was not given, the
  password twice (not shown), and "Note to the admins (if sign-ups need
  approval), or Enter for none". If the account must wait for an admin's
  approval, it says so and exits; log in with `heimdall-cli login` once it
  is approved. With `--invite`, it first asks "Invite code or link (not
  shown), or Enter for none". An invite link names its server and domain,
  so a bare name will do for the address. `account signup` also takes
  `-a` or `--address`, `-s` or `--server`, and `--no-remember`. An invite
  is never taken on the command line.

Wherever it asks for your address, you may paste a Heimdall link instead.
If your account has two-step verification on, it asks for a code after
the password: "The 6-digit code from your authenticator app, or a backup
code: ", or, for an account with passkeys only, a backup code. More in
[logging in](logging-in.md) and [keys and devices](keys-and-devices.md).

## Keys in heimdall-cli

| Key | Action |
|-----|--------|
| F1, or Enter on an empty line | Starts talking to the selected conversation; press again to stop. |
| Up and Down | Bring back commands typed before. |
| F10, Control+C or Control+D | Quits. |

Terminals do not say when a key is let go, so in `heimdall-cli` talking is
started with one press and stopped with the next.

## Starting heimdall-tui

```sh
heimdall-tui
heimdall-tui kim@example.org
heimdall-tui --server 127.0.0.1:7373 --address kim@heimdall.test
heimdall-tui --plain
```

Started without an address while another Heimdall program runs on this
computer, `heimdall-tui` controls that one and skips logging in; that
program keeps the login. It says "Controlling the Heimdall already running
on this computer, which saves the login. To log in here instead, start
heimdall-tui with your address." Otherwise, or given an address, it logs
in with the saved login, or shows the login screen, then runs Heimdall
itself and serves the control socket for other programs until it logs out
or quits.

### heimdall-tui options

| Option | Meaning |
|--------|---------|
| `ADDRESS`, or `-a`, `--address ADDRESS` | Your address, name@domain. Without one, the last address used. |
| `-s`, `--server SERVER` | The server, if it cannot be found from the address's domain: a host, `host:port`, or a `ws://` or `wss://` URL. |
| `--no-remember` | Do not stay logged in on this computer. Off to start with. |
| `--plain` | No colors, bold or reversed text: the selected row shows only by its marker. Off to start with. |
| `--audio-driver DRIVER` | The sound system: `pipewire`, `pulse`, `alsa` or `oss`. Without one, the first that works. `HEIMDALL_AUDIO_DRIVER` sets it too. |
| `-h`, `--help` | Help. |
| `-V`, `--version` | The version. |

## The login screen

The login screen is headed "Heimdall: log in", and has two lines,
**Address** and **Password**. Tab, Shift+Tab, Up and Down move between
them.

| Key | Action |
|-----|--------|
| Enter, on the address | Logs in with the saved login, if there is one; otherwise asks for the password. |
| Enter, on the password | Logs in with the password typed. |
| F2 | Signs up for a new account; F2 again or Escape goes back to logging in. |
| F3 | Logs in through your browser instead of the password. |
| Escape | Cancels a link, a sign-up or a browser login. |
| F10, Control+Q or Control+C | Quits. |

- **Links.** A Heimdall link may be pasted at the address. A login link
  names its account and server: Enter logs in with it, and Escape leaves
  it. An invite link opens sign-up with the invite filled in. A channel
  link is kept, and the channel joined once you are logged in. A login
  link or invite link at the address shows as stars.
- **Signing up (F2).** The lines are **Address**, **Password**,
  **Confirm password**, **Invite code or link (optional)** and **Note to
  the admins (optional)**. Enter goes on to the next line, and on the last
  it signs up. With an invite link, a bare name will do for the address.
  The passwords and the invite show as stars. If the account must wait
  for an admin's approval, it says so and goes back to logging in.
- **The browser (F3),** for the address typed: it shows a web address and
  a short code. Open the address on this or any other device, log in
  there with your password or a passkey, and type the code; the app logs
  in once you approve it. With a desktop (`DISPLAY` or `WAYLAND_DISPLAY`
  set), the browser opens too. A server whose web pages are off says so.
- **Two-step verification.** An account with it on asks for a code after
  the password, on the command line, as stars: the authenticator app's
  code or a backup code. Escape cancels the login.

More in [logging in](logging-in.md).

## The screen

From top to bottom, each pane the full width of the screen, with no
borders:

1. **The status line**: connected or not, your status, whether you are
   talking and where, then, when there are any, invites waiting, "voice
   activity", "deafened", contact requests and missed voice messages.
   Such as "Connected as kim@example.org. status available. not talking,
   Lobby selected. 1 invite waiting."
2. **Conversations**: channels, then contacts, starting with Echo, the
   test contact. Each row reads as the desktop app's list does, then how
   many voice messages are missed there, and ", selected" for the
   selected one.
3. **History** of the selected conversation, as saved on this computer:
   messages, and voice messages heard, sent or missed, each with its
   number.
4. **Activity**: everything announced, newest last. The last 2,000 lines
   are kept.
5. **The command line**, after "Command: ".

Each pane starts with a heading, such as "Conversations, 5:", "History of
Lobby, 12:" and "Activity:". The terminal's cursor sits on the focused
row. The selected row of the focused pane starts with `> `, and the
selected row of each other pane with `* `.

The help (F12) and the settings (F9) take the place of the three middle
panes while they are shown.

## Keys in heimdall-tui

| Key | Action |
|-----|--------|
| Tab, Shift+Tab | Move between the conversation list, the history, the activity log and the command line. |
| Up, Down, Home, End, Page Up, Page Down | Move in a list. Page Up and Page Down move ten rows. |
| A letter, in the conversation list | Moves to the next conversation starting with it. |
| A letter, in the history or the activity log | Starts typing a command on the command line. |
| Enter, on a conversation | Selects it: talking goes there, and its history is shown. |
| Enter, on a voice message in the history | Plays it. |
| Enter, on a message in the history | Starts a reply to it: the command line gets `history reply` and the message's number, and you type your answer after it. |
| Control+O, on a reply in the history | Goes to the message it answers. If the history shown does not have it, the activity log says what is known of it. |
| F1 | Talks to the selected conversation (see below). |
| Control+T | Starts talking; pressing again stops, in any terminal. |
| F2 | Goes to the command line. |
| Up, Down, on the command line | Bring back commands typed before. The last 100 are kept. |
| Enter, on an empty command line | Starts or stops talking, as F1 does. |
| Control+A, Control+E | On the command line, go to the start and the end. |
| Control+U | Clears the command line. |
| Escape | Closes the help or the settings; leaves a question or a hidden answer, saying "Nothing changed."; otherwise stops playing. |
| F12 | Shows or hides the keys and commands. `help` shows them too. |
| F9 | Shows or hides the settings. Enter on one puts `settings set` and its name on the command line, to type the new value. `settings` and `settings list` show them too. See [settings](settings.md). |
| F8 | Deafens you, so nobody's voice plays, or hears everyone again. |
| F7 | Turns voice activity on or off: talking starts when you speak and stops when you go quiet. |
| F10, Control+Q or Control+C | Quits. |

**F1** works two ways. In a terminal that says when a key is let go (one
that supports the kitty keyboard protocol), hold F1 to talk and let go to
stop. Double-tap it, pressing again within 200 milliseconds of letting go,
to lock talking on; it says "Talk lock on. F1 stops.", and the next press
stops. In other terminals, F1 starts talking, and pressing again stops.

## Selecting a conversation

- `list` (or `l`, `ls`) numbers the conversations: channels first, then
  contacts. `heimdall-cli` prints them; `heimdall-tui` puts them in the
  activity log and moves to the conversation list.
- `go NAME` or `go NUMBER` (or `g`) selects one. A name can be shortened
  if only one conversation starts that way. It says "Talking goes to
  NAME."
- `talk NAME` (or `t NAME`) selects one and starts talking; `stop` (or
  `s`) stops. For a conversation called on, off or the like,
  `talk to NAME`.

Both programs start on Echo, the test contact, which plays back what you
say. Every command that acts on a conversation acts on the selected one
unless you name another.

The selected conversation is shared with the program running Heimdall:
selecting one here selects it in the desktop app or the other terminal
program, and the other way round.

## Talk commands

| Command | What it does |
|---------|--------------|
| `talk on` (or `talk start`) | Starts talking where talking goes (see `talk mode`). |
| `talk off` (or `talk stop`) | Stops talking, whoever started it. |
| `talk toggle` | Stops talking if you are talking, else as `talk on`. |
| `talk reply` | Talks to whoever talked to you last. With no one yet, it says "No one has talked to you yet since Heimdall connected, so there is no one to reply to." |
| `talk mode selected` | Talking goes to the selected conversation. This is the mode to start with. |
| `talk mode reply` | Talking goes to whoever talked to you last; to the selected conversation until someone has. The desktop app's reply mode is the same setting. |
| `talk status` (or `talk mode`) | Says whether you are talking, and where talking goes. |

`talk status` prints one `name: value` line each, for people and scripts
alike:

```text
connected: yes
talking: no
mode: selected
selected: Lobby
last heard: kim@example.org
```

`talking` is the conversation being talked to, or `no`; `mode` is
`selected` or `reply`; `selected` and `last heard` are `none` when there
is none.

As talking starts, the terminal says "Talking to NAME."; when you stop it,
"Stopped talking."; and in the program running Heimdall, a talk turn a
script starts says "A script started talking to NAME."

## Everyday commands

| Command | What it does |
|---------|--------------|
| `msg TEXT` (or `m`) | Writes a message to the selected conversation. |
| `msg NAME: TEXT` | Writes to another. NAME is a conversation's whole name, or a contact's without the server. |
| `nudge [NAME]` | Gets a contact's attention, or a whole channel's if you are on its staff. |
| `play [NAME]` | Plays a conversation's missed voice messages, one after another. |
| `play again` | Plays the last one played again. |
| `play stop` | Stops playing. |
| `missed` | Says which conversations have missed voice messages, and how many. |
| `solo [NAME]` | Hears only that conversation; `solo off` hears them all again. |
| `status available`, `away`, `busy` or `invisible` `[MESSAGE]` | Sets your status, with a status message if you like. `back` is `status available`. Invisible shows you offline to your contacts; the server still knows you are connected, and members of your conversations still see you in them. |
| `help` (or `h`, `?`) | Lists the commands. Staff commands show only to those whose role on the server, or level on a channel's staff, lets them use them. |
| `log off`, `normal`, `detailed` or `everything` | Sets the diagnostic log's level. `everything` (or `trace`) is for hunting one bug, and goes back to `normal` when Heimdall next starts. See [troubleshooting](troubleshooting.md). |
| `quit` (or `exit`, `q`) | Quits. |

Your display name, the other settings, and who can hear each
conversation are covered in [settings](settings.md).

## Messages, nudges and history

Incoming messages print as lines, with a sound, such as `Kim in Lobby: on
my way`; a reply reads `Kim in Lobby, replying to Sam, "where are you":
on my way`. In `heimdall-tui` they go to the activity log, and to the
conversation's history when it is shown. Nudges, announcements from the
server's admins and the message of the day print the same way. The
message of the day prints at login only if it changed since this computer
last showed it, and when it changes while you are logged in;
`server motd` says it again. A conversation with notifications muted, or
with reading aloud off, is not printed as messages arrive.

Each computer keeps its own history of each conversation: messages, and
voice messages heard, sent or missed, encrypted with a key only it has.
`history` lists it with a number before each item, as in
`3. Kim, 14:02: on my way`, and reactions at the end of the item, such as
`Reactions: 👍 from Sam and You`. The other `history` commands count in
the history last shown, and messages that arrive for that conversation
are added at its end.

| Command | What it does |
|---------|--------------|
| `history [NAME]` (or `hist`) | Shows a conversation's history on this computer, each item with a number. |
| `history reply N TEXT` | Answers item N. Which item it answers is encrypted with the message, and those who get it read "replying to" and the start of that item. |
| `history reply last TEXT` | Answers the newest message from someone else in the history last shown. |
| `history original N` | Shows the message that item N answers. In `heimdall-tui`, it moves to it. |
| `history react N EMOJI` | Reacts to item N with an emoji or a short word; the same again takes it back. The reaction is encrypted like a message. |
| `history report N REASON` | Tells the server's moderators about whoever sent item N, with the item's words copied in as plain text. The copy proves nothing: it is what you copied, not the signed message. |
| `history delete N` | Deletes item N from this computer. |
| `history delete N everyone` | Deletes item N for everyone, after asking: your own, or anyone's in a channel where you are on the staff. |
| `history emoji WORDS` | Lists the emoji whose names have the words, such as `history emoji thumbs up`, each with its short codes. A short code such as `:thumbsup:` becomes its emoji in messages and reactions. |
| `history clear [NAME]` | Deletes a conversation's history from this computer, after asking. |
| `history clear all` | Deletes every conversation's history from this computer, after asking. |
| `history keep [NAME] DAYS HOURS` | Sets how long the server keeps a conversation's messages (days) and voice messages (hours). |
| `history keep [NAME] off` | Has the server keep none of it. |

Every place N goes, `last` may go instead: the newest message from
someone else in the history shown.

The server keeps text and voice messages for members who were offline, as
long as its own limits, the conversation's setting and your own allow. For
a contact, the shorter of your two settings counts. For a channel, its
admins set it with `channel keep`.

Missed voice messages are fetched from the server when you are back,
counted (`missed` says where they are), and played with `play`, or in
`heimdall-tui` with Enter on one in the history. Live talking always plays
before missed voice messages.

## Command groups

The other commands come in groups: `channel`, `contact`, `history`,
`account`, `server`, `audio`, `sounds` and `settings`. Each acts on the
selected conversation unless you name one. A group's name alone says what
to type next.

### channel

`ch` and `channels` are short for `channel`.

| Command | What it does |
|---------|--------------|
| `channel create NAME` (or `channel new`) | Creates an invite-only channel: only people with an invite or its link can join, and the server does not know its name. `channel create private NAME` does the same. |
| `channel create public NAME` | Creates a public channel, which anyone on the server can find by its name and join. |
| `channel join NAME` or `channel join LINK` (or `channel add`) | Joins a channel by name or link. |
| `channel leave [CHANNEL]` | Leaves it. Leaving an invite-only channel asks first: rejoining needs a new invite, and its history on this computer is deleted. |
| `channel who` | Says who is online in it. |
| `channel hear` | Says who can hear it, from its encryption: each with display name, address, devices and whether you verified them. |
| `channel info` (or `channel show`, `channel rules`) | Its staff (owners, admins and moderators) and its rules. |
| `channel share` (or `channel link`) | Its invite link. For an invite-only channel, anyone with it can join until the channel's key changes. |
| `channel invite NAME` | Invites a contact. |
| `channel report NAME REASON` | Tells the server's moderators about someone in the channel. |
| `channel mute`, `channel unmute` | Mute notifications, or unmute them: its messages and nudges make no sound and are not printed as they arrive. |
| `channel voice off`, `channel voice on` | Mute voice in it, or unmute it. `channel voice mute` and `channel voice unmute` work too. |
| `channel read on`, `off` or `default` | Reads its messages aloud as they arrive, or not, whatever the app's own setting; `default` follows that setting again. |
| `channel volume PERCENT` | How loud it plays on every device of your account, 0 to 200, or `default` for 100. A contact's own volume counts as well. |
| `channel volume here PERCENT` | This computer's own volume for it, counted instead of the account's. |
| `channel volume here account` | Follows the account's volume again. |
| `channel pin`, `channel unpin` | Keeps it at the top of the lists, or not, on every device of your account. |
| `channel pin here`, `channel unpin here` | The same on this computer only. |
| `channel pin here account` | Follows the account's pin again. |
| `channel invites` (or `channel invitations`, `channel inv`) | Lists channel invites waiting, numbered, and whether those from verified contacts join automatically. |
| `channel invites join N` (or `accept N`) | Joins invite N. |
| `channel invites decline N` (or `reject N`) | Declines invite N. |
| `channel invites auto on`, `channel invites auto off` | Joins invites from verified contacts automatically, or has every invite wait. Off to start with. |

End a command with `in CHANNEL` for another channel than the selected
one, as in `channel who in Lobby`. `who`, `hear`, `info`, `share`,
`mute`, `unmute`, `private`, `public` and `delete` (or `close`) also take
the channel's name straight after.

A channel's staff are its owners, admins and moderators. Each level may
do what the levels below it may, and nobody acts on someone above them. A
channel always keeps at least one owner. `help` lists what your highest
level allows. Each of these can end with `in CHANNEL`, except
`channel welcome`.

| Command | Who | What it does |
|---------|-----|--------------|
| `channel kick NAME` | Moderators | Removes someone; they can rejoin. |
| `channel limit SECONDS` | Admins | Sets the talk time limit; 0 for the server's. |
| `channel ban NAME` | Admins | Bans someone, after asking. In an invite-only channel, the channel's key changes. |
| `channel unban NAME` | Admins | Lets them rejoin. |
| `channel keep DAYS HOURS`, `channel keep off` | Admins | How long the server keeps the channel's history. |
| `channel quality LOWEST HIGHEST`, `channel quality ONE`, `channel quality any` | Admins | The voice quality members may send: `ultra-low`, `very-low`, `low`, `medium`, `standard` or `high`. |
| `channel welcome TEXT`, `channel welcome off` | Admins | Sets or clears the selected channel's welcome message. |
| `channel mod NAME` (or `channel moderator NAME`) | Admins | Makes someone a moderator. |
| `channel unstaff NAME` (or `channel unadmin NAME`) | Admins | Removes someone from the staff. |
| `channel admin NAME`, `channel owner NAME` | Owners | Makes someone an admin or an owner. |
| `channel staff NAME LEVEL` | Admins, owners | Sets someone's level: `owner`, `admin`, `moderator` or `none`. Admins choose only moderators. |
| `channel private` | Owners | Makes it invite-only, after asking: the channel gets a new key, the server forgets its name, and anyone else then needs an invite to join. |
| `channel public` | Owners | Makes it public, after asking: the server learns its name, and anyone on the server can find and join it. |
| `channel delete` (or `channel close`) | Owners | Deletes it for everyone, after asking: its history and settings are deleted on the server, and this cannot be undone. |

Staff can interrupt someone who is talking. See [channels and
staff](channels-and-staff.md).

### contact

`contacts` and `ct` are short for `contact`.

| Command | What it does |
|---------|--------------|
| `contact add ADDRESS` | Adds a contact. They get a contact request. |
| `contact remove [NAME]` | Removes one, after asking; your conversation is closed for both of you. |
| `contact words [NAME]` | Shows the safety words, in two rows, to compare with them. |
| `contact verify [NAME]`, `contact unverify [NAME]` | Marks the contact verified, or not. |
| `contact accept [NAME]` | Accepts their new keys. |
| `contact requests` (or `contact request`, `contact req`) | Lists contact requests, numbered. |
| `contact requests accept N` | Accepts request N, so you can talk. |
| `contact requests decline N` | Declines request N. Declining does not tell them. |
| `contact report NAME REASON` | Tells the server's moderators about someone: a contact, or anyone by their address. To quote what they said, use `history report`. |
| `contact hear [NAME]` | Says who can hear your conversation with them. Anyone besides the two of you is a warning. |
| `contact mute [NAME]`, `contact unmute [NAME]` | Mute notifications, or unmute them: their messages and nudges make no sound and are not printed as they arrive. |
| `contact voice off [NAME]`, `contact voice on [NAME]` | Mute voice for them everywhere, channels included, or unmute it. |
| `contact read on`, `off` or `default` `[NAME]` | Reads their messages aloud as they arrive, or not; `default` follows the app's own setting. |
| `contact volume PERCENT [NAME]` | How loud they play on every device of your account, 0 to 200, or `default` for 100: when they talk to you, and in every channel. |
| `contact volume here PERCENT [NAME]` | This computer's own volume for them, counted instead of the account's. |
| `contact volume here account [NAME]` | Follows the account's volume again. |
| `contact pin [NAME]`, `contact unpin [NAME]` | Keeps them at the top of the lists, or not, on every device of your account. |
| `contact pin here [NAME]`, `contact unpin here [NAME]` | The same on this computer only. |
| `contact pin here account [NAME]` | Follows the account's pin again. |

Removing Echo asks "Remove echo, the test contact? Adding a contact named
echo brings it back." The lists' order is set with `settings set sort`
(`added`, `name`, `online` or `recent`) on every device, or
`settings set sort-here` on this computer only. See [keys and
devices](keys-and-devices.md) for verifying contacts.

### history

See [messages, nudges and history](#messages-nudges-and-history).

### account

`acct` is short for `account`.

| Command | What it does |
|---------|--------------|
| `account devices` | Lists your logged-in devices, numbered. |
| `account logout-device N` (or `account forget-device N`, `account forget N`) | Logs out device N, after asking. |
| `account password` (or `account passwd`) | Changes your password, asking for the current one and the new one twice, without showing them. Your other devices are logged out. |
| `account paste` | Asks for a Heimdall link without showing it, and opens it: a channel link joins the channel; a login link or invite link says what it is for. |
| `account link CODE` | Links a new device that shows that code. |
| `account recovery` | Creates a new recovery key, after asking. The old one stops working. |
| `account recover` | Restores your keys on a device not linked yet. In `heimdall-cli`, it asks for your recovery key's twelve words without showing them; `account recover WORDS` takes them on the line, and the line is not kept to bring back with Up. |
| `account startover` | Makes new keys on a device not linked yet, after asking. Your other devices must be linked again, and your saved contacts and channels are lost. |
| `account changekeys` | Makes new keys and logs out every other device, after asking. Your lists are kept. |
| `account login` | Logs in again after a disconnect. |
| `account logout` | Forgets this computer's login and keys, after asking. |
| `account security` | Shows your two-step verification: the authenticator app, passkeys and backup codes left. |
| `account totp on` | Sets up an authenticator app: it shows a setup key and a setup link. |
| `account totp confirm CODE` | Finishes setting it up, with the code the app shows. Until then nothing changes. |
| `account totp off CODE` | Turns the authenticator app off, with a code from it or a backup code. |
| `account backup-codes CODE` | Creates new backup codes, with a code from the authenticator app or a backup code. The new codes replace the old ones. |
| `account passkeys` | Lists your passkeys, numbered. Passkeys are added on the account web page. |
| `account passkey remove N` | Removes passkey N, after asking. |
| `account code CODE` | Answers a login that asks for a code. |
| `account approve CODE` | Logs in a browser whose login page shows that code. |
| `account signup` | Only from the shell, as `heimdall-cli account signup` (see [logging in](#logging-in)). Typed on the input line, it says "To sign up for another account, quit, then run heimdall-cli account signup." |

See [keys and devices](keys-and-devices.md).

### server

`admin` is short for `server`. Anyone may use these; the invite
commands only if the server lets members invite:

| Command | What it does |
|---------|--------------|
| `server invite create [PEOPLE] [DAYS]` | Creates an invite that lets someone sign up even when sign-ups are closed, and shows its link and code this once. Only admins may create one for more than one person, as in `server invite create 5 30`. |
| `server invite list` (or `server invite`) | Lists unused invites. |
| `server invite revoke ID` | Revokes one. |
| `server motd` | Says the server's message of the day again. |

The server's staff are its moderators, admins and owners. Each role may
do what the roles below it may; `help` lists what yours allows. At login,
staff are told their role, such as "You are a server admin: type server
for its accounts, sign-ups and reports, and help for the staff
commands."

| Command | Who | What it does |
|---------|-----|--------------|
| `server` (or `server reports`, `server show`, `server info`) | Moderators | Shows what your role lets you see: the reports waiting, numbered, for everyone on the staff; also the settings, sign-up requests, bot requests, accounts and blocked channel names for admins and owners. New reports and requests are announced as they arrive. A report's quoted words are what the reporter copied, not proof. |
| `server dismiss N` | Moderators | Deletes report N once it is dealt with. |
| `server channels` | Moderators | Lists the server's channels: name (or ID, for an invite-only one), owners, members, how many are online now, and who is removed from it. Never what is said in them. |
| `server delete CHANNEL` (or `server close CHANNEL`) | Moderators | Deletes a channel for everyone, after asking: its history and settings are deleted, and this cannot be undone. |
| `server channel-remove NAME from CHANNEL` | Moderators | Removes an account from a channel and stops it rejoining. |
| `server channel-allow NAME in CHANNEL` | Moderators | Lets it rejoin. |
| `server approve NAME`, `server reject NAME` | Admins | Answers a sign-up request. |
| `server approve-bot NAME`, `server reject-bot NAME` | Admins | Answers a request for the bot label, after reading what the bot does; `reject-bot` also removes the bot label. |
| `server disable NAME`, `server enable NAME` | Admins | Disables or enables an account. |
| `server announce TEXT` | Admins | Sends an announcement to everyone. |
| `server motd TEXT`, `server motd off` | Admins | Sets or clears the message of the day. |
| `server block NAME`, `server unblock NAME` | Admins | Stops anyone creating a public channel by that name, or allows it again. A channel that has it already stays until deleted. |
| `server signups closed`, `approval` or `open` | Owners | Sets who can sign up. |
| `server set NAME VALUE` | Owners | Changes one of the server's settings (below). |
| `server restart 5m [REASON]` | Owners | Restarts the server in five minutes (or `1h30m`, `90s`; a bare number is minutes), warning everyone now and as it gets closer. The reason is optional. |
| `server restart off` (or `cancel`) | Owners | Cancels the planned restart; everyone is told. |
| `server talk-limit 90s` (or `server turn 90s`) | Owners | Sets the talk time limit for the whole server (or `2m`; a bare number is seconds), up to `10m`. Channels can set a shorter one. |
| `server staff NAME moderator`, `admin` or `none` | Owners | Chooses the server's staff. `server make-admin NAME` and `server remove-admin NAME` are short for `admin` and `none`. Owners are made on the server itself, and no owner's role changes from here. |

`server set` takes these names:

- `name`: the server's name, shown when people log in; `off` for none.
- `signups`: `closed`, `approval` or `open`.
- `talk-limit` (or `turn`): the talk time limit, as in `90s`, `2m` or `60`.
- `text-days`, `text-count`, `voice-hours` and `voice-count`: the history
  the server keeps.
- `member-invites`: `on` or `off`.
- `invite-days` and `invites-per-member`.
- `announcement-days`: how long announcements are kept for people who are
  offline.
- `public-channels` and `private-channels`: who may create them,
  `everyone`, `staff` or `nobody`.
- `channels-per-account` and `members-per-channel`: 0 for no limit.
- `auto-join`: public channels everyone joins once, separated by commas,
  or `none`.

An invite-only channel has no name the server knows: give its ID from
`server channels` instead. Keeping less history deletes, within a minute,
what is older or over the new limits. See [channels and
staff](channels-and-staff.md).

### settings

`setting` and `set` are short for `settings`.

| Command | What it does |
|---------|--------------|
| `settings list` (or `settings`) | Shows every setting, its value and what it does. In `heimdall-tui`, it opens the settings pane. |
| `settings get NAME` | Says one setting's value. |
| `settings set NAME VALUE` | Changes it, as in `settings set display-name Sam Jones` or `settings set say-listeners off`. |
| `settings report FILE` | Saves a diagnostic report to that file, to attach to a bug report: a zip file with the version, the system, this computer's settings, the log level, the last two log files and the newest crash report. Nothing is sent anywhere. |

Every setting, with its default, is in [settings](settings.md).

### audio

| Command | What it does |
|---------|--------------|
| `audio` | Says the microphone and speakers in use, and whether you are deafened. |
| `audio devices` (or `audio list`) | Lists the microphones and speakers there are, numbered. |
| `audio microphone N` (or `audio mic N`), `audio speakers N` | Uses that one, by number, by part of its name, or `default`. They change at once. |
| `audio deafen` | Deafens you, so nobody's voice plays, or hears everyone again. `audio deafen on` and `audio deafen off` go one way only; `audio undeafen` is `audio deafen off`. Who is talking is still announced. |
| `audio vox` (or `audio voice-activity`, `audio hands-free`) | Turns voice activity on or off: talking starts when you speak and stops when you go quiet. `audio vox on` and `audio vox off` go one way only. Off to start with. |

These hold for every Heimdall app on this computer, and deafening stays on
when Heimdall starts again. See [settings](settings.md).

### sounds

| Command | What it does |
|---------|--------------|
| `sounds` (or `sound`) | Says the sounds in use and their volume, and lists the sound packs. |
| `sounds NAME` | Uses a sound pack. |
| `sounds built-in` | Goes back to the built-in sounds. |
| `sounds style` | Lists the styles of built-in sounds. |
| `sounds style NAME` | Changes the built-in sounds to that style. |
| `sounds new NAME` | Creates a pack from the built-in sounds, to change, and uses it. |
| `sounds play` | Plays every sound, one after another. |
| `sounds show` | Lists each sound, numbered, on or off. |
| `sounds play N` | Plays one. |
| `sounds off N`, `sounds on N` | Turns one off and on. |
| `sounds off`, `sounds on` | Turns every sound off and on. |
| `sounds set N FILE` | Gives it your own file. |
| `sounds reset N` | Puts the built-in one back. |
| `sounds volume PERCENT` | How loud sounds play, 0 to 100, or `default`; 50 to start with. It plays one at the new volume. |

See [sounds](sounds.md) and [making sound packs](making-sound-packs.md).

## Questions and secrets

A command that asks first, such as `contact remove`, ends its question
with "Type yes to go ahead". Type `yes` to go ahead; anything else says
"Nothing changed."

Secrets never show and are never kept to bring back with Up:

- In `heimdall-cli`, `account password` and `account paste` ask on their
  own prompts, without showing what you type.
- In `heimdall-tui`, they ask on the command line itself, which shows
  stars until they are answered; Escape leaves them.
- A login link or invite link typed or pasted on the input line shows as
  stars, and is opened as `account paste` opens it. A channel link pasted
  there joins the channel.
- `account recover` followed by your recovery key's words is not kept
  either.

## When the connection drops

If the connection drops or the server restarts, you stay logged in.
Heimdall says "Connection lost. Reconnecting." once, with a sound, and
tries again by itself: after 1 second, then 2, 4 and so on up to every 30
seconds. When it is back it says "Reconnected.", and you are in your
channels again. Meanwhile talking and anything else that needs the server
answers "Not connected. Reconnecting.". In `heimdall-tui`, the status line
shows "Not connected, reconnecting as" your address.

A login the server refuses is not tried again: the session ends and says
why, then what to do, such as "Type account login to try again with your
password, or quit." (in `heimdall-tui`, "or press F10 to quit."). When the
session ends for another reason, it says "Type account login to connect
again, or quit.". `account login` connects again.

If Heimdall closed unexpectedly the last time, it says "Heimdall closed
unexpectedly last time. A crash report is in the log folder." once when it
starts, with the folder.

## One-shot commands

Any command can follow the program's name instead. It then controls the
Heimdall already running here (the daemon, `heimdall-tui`, another
`heimdall-cli` or the desktop app), prints only what answers it, and
exits.

```sh
heimdall-cli talk Lobby
heimdall-cli stop
heimdall-cli go Lobby
heimdall-cli talk on
heimdall-cli talk off
heimdall-cli talk status
heimdall-cli msg Sam: running late
heimdall-cli status away at lunch
heimdall-cli --yes contact remove sam@example.org
heimdall-cli account devices
heimdall-cli server invite list
```

- `heimdall-cli talk Lobby` says "Talking to Lobby. heimdall-cli stop
  stops talking."; `heimdall-cli talk on` says "Talking to Lobby.
  heimdall-cli talk off stops talking."
- `heimdall-cli go NAME` selects a conversation in the program running
  Heimdall, where `talk on` and key bindings then talk.
- A command that asks first says its question and "Add --yes to go
  ahead."; with `--yes`, it goes ahead.
- `heimdall-cli help` lists every command, staff commands included, even
  when Heimdall is not running.
- `heimdall-cli sounds ...` changes the sounds for every Heimdall app on
  this computer, and says "Heimdall uses the new sounds once it starts
  again."
- `heimdall-cli account paste` asks for the link without showing it, and
  needs a terminal.

When no Heimdall is running, it says "Heimdall is not running here. Start
it with heimdall-cli daemon, or systemctl --user start heimdall.service, or
run heimdall-cli on its own to log in."

It ends with exit status 1 if it could not: Heimdall is not running or
not connected, the command was wrong or asked a question without
`--yes`, `talk` could not start ("Could not start talking."), or the
command is one only the program running Heimdall may do. A refusal the
server gives in words is printed, but does not change the exit status.

These are never taken as one-shot commands:

- `talk` alone, `quit`, and `history reply`, `original`, `react`,
  `report` and `delete`, which count in a history shown before;
- recovery key words, login links and invite links, because the shell's
  history and other programs would see them;
- linking a device, new keys, recovery, changing the password, logging
  out a device, logging in and logging out, which are done in the program
  running Heimdall.

## Talking with your desktop's keys

A key your desktop binds can run one-shot commands, so it talks from any
app. Under Wayland this is the way to talk when the desktop app's global
push-to-talk key is not available (see [the desktop app](desktop-app.md)).
Bind `heimdall-cli talk on` to the key going down and
`heimdall-cli talk off` to it coming up, to hold it to talk; or
`heimdall-cli talk toggle` alone, to press once to start and again to
stop. `heimdall-cli talk reply` answers whoever talked last.

In sway, in its configuration file:

```text
bindsym --no-repeat Control+Mod1+t exec heimdall-cli talk on
bindsym --release Control+Mod1+t exec heimdall-cli talk off
```

In Hyprland, `bind` runs on the press and `bindr` on the release:

```text
bind = CTRL ALT, T, exec, heimdall-cli talk on
bindr = CTRL ALT, T, exec, heimdall-cli talk off
```

Desktops whose keyboard settings run a command only on the press, such as
KDE Plasma and GNOME, take `heimdall-cli talk toggle`. Talking goes to the
conversation selected in the program running Heimdall, or in reply mode
to whoever talked last.

## Running in the background

```sh
heimdall-cli daemon
heimdall-cli daemon kim@example.org
```

The daemon runs Heimdall with no terminal or desktop. It logs in with the
saved login of the address given, or of the last address used (log in
once with `heimdall-cli login` first; started from a terminal with no
saved login, it asks for the password). It serves the control socket,
prints what happens ("Connecting as ADDRESS...", "Connected as
ADDRESS."), and keeps trying for as long as it runs: when the server
cannot be reached as it starts (the network may not be up yet), when the
connection drops, when the server restarts, and when the server refuses
it for now (too many attempts, a server error). It waits 1 second, then
2, 4 and so on up to every 30 seconds. Control+C or SIGTERM stops it.

It ends with exit status 3, and tells the program that started it why,
when starting it again would not help:

- it has no login: "Heimdall in the background has no login yet. Log in
  once with heimdall-cli login name@example.org; Heimdall in the
  background uses that login when it next starts.";
- the login is no longer valid, and is forgotten: "The server refused the
  login for ADDRESS: it is no longer valid. Log in again with heimdall-cli
  login ADDRESS; Heimdall in the background uses that login when it next
  starts.";
- the server refused the account, as when it is disabled or waits for
  approval: the login is kept, and it says to start Heimdall again once
  that is sorted out;
- another Heimdall already serves the control socket: it says "Heimdall
  is already running here:" and why.

### As a systemd user service

`crates/heimdall-cli/systemd` has a user service and socket for it. The
Arch packages install them to `/usr/lib/systemd/user`; otherwise copy
`heimdall.service` and `heimdall.socket` to `~/.config/systemd/user/`. If
`heimdall-cli` is not in `/usr/bin` or `/usr/local/bin`, change
`ExecStart` in your copy of `heimdall.service` to its full path, such as
`%h/.cargo/bin/heimdall-cli daemon`.

Nothing is enabled for you. As your own user, not root:

```sh
heimdall-cli login kim@example.org
systemctl --user daemon-reload
systemctl --user enable --now heimdall.socket
```

Heimdall then starts the first time anything uses the socket, such as
`heimdall-cli talk Lobby`. To start it whenever you log in, enable the
service too:

```sh
systemctl --user enable heimdall.service
```

The service is restarted 10 seconds after a failure, but not after exit
status 3: log in again with `heimdall-cli login`, and the next use of the
socket starts it. To stop Heimdall and keep it stopped, stop the socket
too, or the next program to use the socket starts it again:

```sh
systemctl --user stop heimdall.socket heimdall.service
```

User services stop when you log out. To keep Heimdall running while you
are not logged in, turn on lingering for your user, if you want that:

```sh
loginctl enable-linger
```

Follow its output with `journalctl --user -u heimdall -f`.

### Controlling the background Heimdall

While the daemon runs, `heimdall-cli` on its own, `heimdall-tui` without
an address, and one-shot commands all control it through the control
socket. Linking devices, new keys, recovery, changing the password and
logging out other devices cannot be done that way: stop the background
Heimdall (`systemctl --user stop heimdall.socket heimdall.service`), then
run `heimdall-cli` on its own, or `heimdall-tui`, to do them. Logging out
is done the same way, with `account logout`.

The same holds whenever a terminal program controls a Heimdall running
elsewhere, the desktop app included. These are refused, with a message
that they are done in the program running Heimdall: two-step
verification, `contact verify`, `contact unverify` and `contact accept`.
`server invite create` shows the new invite's link and code only in the
terminal program that asked for it.
