# The terminal client

`heimdall-cli` is Heimdall for a Linux console or terminal. It prints
everything as plain lines, so a console or terminal screen reader reads it
as it comes, and takes commands on one input line. It runs on Linux only;
on Windows, use the desktop app.

It can be used three ways:

- **interactively**, typing commands and talking with F1;
- **as one-shot commands** from a shell or script, such as
  `heimdall-cli talk Lobby`, which work the Heimdall already running and
  end;
- **in the background**, with `heimdall-cli daemon`, as a systemd user
  service, for scripts and other terminals.

The terminal UI, `heimdall-tui`, takes the same commands; see
[the terminal UI](tui.md).

## Starting it

```sh
heimdall-cli
heimdall-cli kim@example.org
heimdall-cli login kim@example.org
```

- `heimdall-cli` on its own works the Heimdall already running on this
  computer (the daemon, the terminal UI, another `heimdall-cli` or the
  desktop app), through the control socket, with no login of its own. It
  opens its input line once that Heimdall says it is connected, and throws
  away what was typed before. If no Heimdall is running, it logs in itself
  with the kept login, or asks for one.
- `heimdall-cli ADDRESS` logs in itself as that address.
- `heimdall-cli login [ADDRESS]` always logs in itself, with the password
  (or a link, or the browser), and keeps the login, for the daemon too.
  If Heimdall already runs in the background, the login is kept for it and
  `heimdall-cli login` ends: restart the background Heimdall if it was
  logged in before. Otherwise it stays as the interactive client.

### Options

Options go before the command.

| Option | Meaning |
|--------|---------|
| `-a`, `--address ADDRESS` | Your address. Without one, the last address used. |
| `-s`, `--server SERVER` | The server, if it cannot be found from the address's domain: a host, `host:port`, or a `ws://` or `wss://` URL. See [your address and the server](logging-in.md#your-address-and-the-server). |
| `--no-remember` | Do not stay logged in on this computer. |
| `-b`, `--browser` | Log in by approving the app on the server's web page, with a short code, instead of typing your password here. |
| `-y`, `--yes` | Answer yes to a one-shot command's question, such as removing a contact. |
| `--audio-driver DRIVER` | The sound system OpenAL uses: `pipewire`, `pulse`, `alsa` or `oss`. Also `HEIMDALL_AUDIO_DRIVER`. |
| `-h`, `--help` | Help. |
| `-V`, `--version` | The version. |

## Logging in

```sh
heimdall-cli login kim@example.org
heimdall-cli login --link
heimdall-cli --browser login kim@example.org
heimdall-cli account signup kim@example.org
heimdall-cli account signup --invite
```

- `login` asks for the password without showing it, then keeps the login:
  in the system keyring, or where there is none, in a file only you can
  read (`~/.local/share/heimdall/tokens/`). `--no-remember` keeps nothing.
- `login --link` asks you to paste a login link from the account web page,
  without showing it. It also takes an invitation link, which signs up, or
  a channel link, added once you are logged in. A link works like a
  password, so it is never taken on the command line.
- `--browser` prints a web address and a short code. Open the address in
  any browser, on a phone if you like, log in there with your password or
  a passkey, and type the code; `heimdall-cli` logs in by itself once you
  approve it. The code works for 15 minutes; Control+C gives up.
- `account signup [ADDRESS]` makes a new account, then logs in and keeps
  the login. It asks for the address if not given, the password twice
  (not shown), and a note for the server's admins. If the account must
  wait for approval, it says so and ends; log in once it is approved. With
  `--invite` it first asks for an invitation's code or link, without
  showing it. An invitation link names its server, so a bare name will do
  for the address. `account signup` also takes `--address`, `--server`
  and `--no-remember`.

If your account has a second factor, it asks for a code after the
password. Wherever it asks for your address, you may paste a Heimdall link
instead. More in [logging in](logging-in.md).

## Keys

| Key | Action |
|-----|--------|
| F1, or Enter on an empty line | Start talking to the chosen conversation; press again to stop. |
| F10 or Control+D | Quit. |
| Up and Down | Bring back commands typed before. |

Terminals do not report a key being let go, so talking is a toggle.

## Choosing a conversation

- `list` (or `l`) numbers the conversations: channels first, then
  contacts. It starts on Echo, the test contact, which plays back what
  you said.
- `go NAME` or `go NUMBER` chooses one; a name can be shortened if only
  one conversation starts that way.
- `talk NAME` chooses one and starts talking; `stop` stops. For a
  conversation called on, off or the like, `talk to NAME`.

Every command that acts on a conversation acts on the chosen one unless
you name another.

The chosen conversation is shared: choosing one here chooses it in the
desktop app or terminal UI running Heimdall, and the other way round.

## Talk commands

| Command | What it does |
|---------|--------------|
| `talk on` | Starts talking where talking goes (see `talk mode`). |
| `talk off` | Stops talking, whoever started it. |
| `talk toggle` | Stops talking if a turn is on, else as `talk on`. |
| `talk reply` | Talks to whoever talked to you last. |
| `talk mode selected` | Talking goes to the chosen conversation. The way it starts. |
| `talk mode reply` | Talking goes to whoever talked to you last; the chosen conversation until someone has. The desktop app's Talk, Reply mode is the same setting. |
| `talk status` | Says whether you are talking, and where talking goes. |

`talk status` prints one `name: value` line each, for people and scripts
alike:

```text
connected: yes
talking: no
mode: selected
selected: Lobby
last heard: kim@example.org
```

`talking` is the conversation of the turn on, or `no`; `selected` and
`last heard` are `none` when there is none.

## Everyday commands

| Command | What it does |
|---------|--------------|
| `msg TEXT` | Writes a message to the chosen conversation. |
| `msg NAME: TEXT` | Writes to another. NAME is a conversation's whole name, or a contact's without the server. |
| `nudge [NAME]` | Gets a contact's attention; channel admins can nudge a whole channel. |
| `play [NAME]` | Plays the missed turns of a conversation, one after another. |
| `play again` | Plays the last one again. |
| `play stop` | Stops playing. |
| `missed` | Says where turns wait to be played. |
| `solo [NAME]` | Hears only that conversation; `solo off` hears them all again. |
| `status available`, `away`, `busy` or `invisible` `[MESSAGE]` | Sets your status, with a message if you like. `back` is `status available`. Invisible shows you offline to your contacts; the server still knows you are connected, and members of your conversations still see you in them. |
| `help` (or `h`, `?`) | Lists the commands. Staff commands show only to those whose role on the server, or level on a channel's staff, lets them use them. |
| `log off`, `normal` or `detailed` | Sets the diagnostic log's level; see [logs](troubleshooting.md#logs). |
| `quit` | Quits. |

Your display name, the other settings, and who can hear each
conversation are covered in [settings, profiles and who can
hear](settings.md).

## Messages, nudges and history

Incoming messages print as lines, such as `Kim in General: on my way`,
with a sound. Nudges, announcements from the server's admins, and the
message of the day print the same way. The message of the day prints at
login only if it changed since this computer last showed it, and when it
changes while you are logged in; `server motd` shows it again.

Each computer keeps its own history of each conversation: messages, and
turns heard, sent or missed, sealed with a key only it has.

| Command | What it does |
|---------|--------------|
| `history [NAME]` | Shows what this computer kept of a conversation, each item with a number. |
| `history reply N TEXT` | Answers item N of the history last shown. The message says which item it answers, sealed with it, and those who get it hear "replying to" and the start of that item. |
| `history reply last TEXT` | Answers the newest message from someone else in the history last shown, counting those that came since. |
| `history original N` | Shows the message that item N answers. |
| `history report N REASON` | Tells the server's moderators about whoever sent item N of the history last shown, with the item's words copied in as plain text. The copy proves nothing: it is what you copied, not the signed message. |
| `history react N EMOJI` | Reacts to item N of the history last shown with an emoji or a short word; the same again takes it back. The reaction is sealed like a message, so the server does not learn who reacted to what. |
| `history emoji WORDS` | Lists the emoji whose names have the words, such as `history emoji thumbs up`, each with its name and short codes. A short code such as `:thumbsup:` becomes its emoji in messages and reactions; emoji typed or pasted in work as they are. |
| `history clear [NAME]` | Deletes a conversation's history from this computer, after asking. |
| `history clear all` | Deletes every conversation's history from this computer, after asking. |
| `history keep [NAME] DAYS HOURS` | Sets how long the server keeps a conversation's messages (days) and voice (hours). |
| `history keep [NAME] off` | Has the server keep none of it. |

The server keeps messages and voice turns for members who were away, as
long as its own limits, the conversation's setting and your own allow;
see [stored history](../protocol/docs/encryption.md#messages-nudges-and-stored-history).
For a contact, the shorter of your two settings counts. For a channel,
its admins set it with `channel keep`.

Turns you missed are fetched from the server when you are back, counted
(`missed` says where they wait), and played by hand with `play`. Live talk
always comes before playing missed turns.

## Command groups

The other commands come in groups, each acting on the chosen conversation
unless you name one. Type the group's name alone for a hint.

### `channel` (or `ch`)

| Command | What it does |
|---------|--------------|
| `channel create NAME` | Makes a public channel. |
| `channel create private NAME` | Makes an invite-only channel. |
| `channel join NAME` or `channel join LINK` | Adds a channel by name or link. |
| `channel leave [CHANNEL]` | Leaves it. Leaving an invite-only channel asks first: coming back takes a new invitation. |
| `channel who` | Who is online in it. |
| `channel hear` | Who can hear it, from its encrypted group: each with display name, address, devices and whether you verified them. |
| `channel mute`, `channel unmute` | Its messages and nudges make no sound and are not printed as they come. |
| `channel read on`, `off` or `default` | Reads its messages out as they come, or not, whatever the app's setting. |
| `channel pin`, `channel unpin` | Keeps the channel at the top of the lists, or not, on every device of your account. |
| `channel pin here`, `channel unpin here`, `channel pin here account` | The same on this device only; `account` follows the account's again. |
| `channel voice off`, `channel voice on` | Mutes everyone's voice in the channel, or hears them again. |
| `channel volume PERCENT` | How loud the channel plays on every device of your account, 0 to 200, or `default` for 100. A contact's own volume counts as well: 50 here and 150 for Kim plays Kim at 75. |
| `channel volume here PERCENT`, `channel volume here account` | This computer's own volume for the channel, counted instead of the account's; `account` follows the account's again. |
| `channel info` | Its staff (owners, admins and moderators), rules and welcome message, and the most history the server lets channels keep. |
| `channel report NAME REASON` | Tells the server's moderators about someone in the channel. |
| `channel share` | A link to give out. For an invite-only channel it lets whoever holds it join, until the channel moves to a new key. |
| `channel invite NAME` | Invites a contact. |
| `channel invitations` | Lists invitations waiting. `join N` or `decline N` answers one; `auto on` joins those from verified contacts at once, `auto off` has them wait. |

End a command with `in CHANNEL` for another than the chosen one, as in
`channel who in Lobby`. `who`, `hear`, `info`, `share`, `mute`, `unmute`,
`private`, `public` and `close` also take the channel's name straight after.

A channel's staff are its owners, admins and moderators. Each level may
do what the levels below it may, and nobody acts on someone above them.
`help` lists what your highest level allows.

| Command | Who | What it does |
|---------|-----|--------------|
| `channel kick NAME` | Moderators | Puts someone out; they can come back. |
| `channel limit SECONDS` | Admins | The longest turn; 0 for the server's. |
| `channel ban NAME`, `channel unban NAME` | Admins | Bans or lets back in. Banning asks first, and in an invite-only channel moves it to a new key. |
| `channel keep DAYS HOURS`, `channel keep off` | Admins | How long the server keeps the channel's history. |
| `channel quality LOWEST HIGHEST`, `channel quality ONE`, `channel quality any` | Admins | The voice quality members send at: `ultra-low`, `very-low`, `low`, `medium`, `standard` or `high`. |
| `channel welcome TEXT`, `channel welcome off` | Admins | Sets or clears the chosen channel's welcome message. |
| `channel mod NAME`, `channel unstaff NAME` | Admins | Makes someone a moderator, or takes them off the staff. Admins choose only moderators. |
| `channel admin NAME`, `channel owner NAME` | Owners | Makes someone an admin or an owner. |
| `channel staff NAME LEVEL` | Admins, owners | Sets someone's level: `owner`, `admin`, `moderator` or `none`. |
| `channel private` | Owners | Makes it invite-only, after asking: members move to a new key and the server forgets its name. |
| `channel public` | Owners | Makes it public, after asking. |
| `channel close` | Owners | Closes it for everyone, after asking: its history and settings are deleted on the server, and this cannot be undone. |

Staff act under their own account's keys; staff who talk while
someone else is talking take the floor. A channel always keeps at least
one owner.

### `contact`

| Command | What it does |
|---------|--------------|
| `contact add ADDRESS` | Adds a contact. |
| `contact remove [NAME]` | Removes one, after asking; your conversation is closed for both of you. |
| `contact words [NAME]` | Shows the safety words. |
| `contact verify [NAME]`, `contact unverify [NAME]` | Marks the contact verified, or not. |
| `contact accept [NAME]` | Takes their new keys. |
| `contact requests` | Lists people who added you and wait for an answer. `accept N` adds that one back, so you can talk; `decline N` turns it down without telling them. |
| `contact report NAME REASON` | Tells the server's moderators about someone: a contact, or anyone by their address. To quote what they said, use `history report`. |
| `contact hear [NAME]` | Who can hear your conversation with them: anyone besides the two of you is a warning. |
| `contact mute [NAME]`, `contact unmute [NAME]` | Mutes or unmutes them. |
| `contact read on`, `off` or `default` `[NAME]` | Reads their messages out as they come, or not. |
| `contact pin [NAME]`, `contact unpin [NAME]` | Keeps them at the top of the lists, or not, on every device of your account. |
| `contact pin here [NAME]`, `contact unpin here [NAME]`, `contact pin here account [NAME]` | The same on this device only; `account` follows the account's again. |
| `contact voice off [NAME]`, `contact voice on [NAME]` | Mutes their voice everywhere, channels included, or hears it again. Their turns are not said while it is muted. |
| `contact volume PERCENT [NAME]` | How loud they play on every device of your account, 0 to 200, or `default` for 100: when they talk to you, and in every channel. |
| `contact volume here PERCENT [NAME]`, `contact volume here account [NAME]` | This computer's own volume for them, counted instead of the account's; `account` follows the account's again. |

See [verifying contacts](keys-and-devices.md#verifying-contacts).

### `history`

See [messages, nudges and history](#messages-nudges-and-history).

### `account`

| Command | What it does |
|---------|--------------|
| `account devices` | Lists, numbered, the devices that stay logged in as you. |
| `account forget-device N` | Logs out device N, after asking. |
| `account password` | Changes your password, asking unseen. |
| `account paste` | Asks for a Heimdall link, unseen, and opens it. |
| `account link CODE` | Links a new device. |
| `account recovery` | Makes a new recovery key. |
| `account recover` | Restores your keys on a device not linked yet, asking for the words unseen. |
| `account startover` | Makes new keys on a device not linked yet. |
| `account changekeys` | Shuts out every other device, with new keys. |
| `account login` | Logs in again after a disconnect. |
| `account logout` | Forgets this computer's login and keys, after asking. |

The second-factor commands (`account security`, `totp`, `backup-codes`,
`passkeys`, `passkey remove`, `code`, `approve`) are in
[login security](keys-and-devices.md#login-security).

### `server`

Anyone may use these, if the server lets members invite:

| Command | What it does |
|---------|--------------|
| `server invite create [PEOPLE] [DAYS]` | Makes an invitation that lets someone sign up even when sign-ups are closed, and shows its link and code this once. Only admins may give more than one person. |
| `server invite list` | Lists those waiting. |
| `server invite revoke ID` | Withdraws one. |

The server's staff are its moderators, admins and owners. Each role may
do what the roles below it may; `help` lists what yours allows.

| Command | Who | What it does |
|---------|-----|--------------|
| `server`, `server reports` | Moderators | Shows what your role lets you see: reports waiting, numbered, for everyone on the staff; the settings, waiting requests, accounts and blocked channel names for admins and owners. New reports and requests are told as they come. A report's quoted words are what the reporter copied, not proof. |
| `server dismiss N` | Moderators | Deletes report N once it is dealt with. |
| `server channels` | Moderators | Lists the server's channels: name (or room, for an invite-only one), owners, members, who is online now, and who is kept out. Never what is said in them. |
| `server close CHANNEL` | Moderators | Closes a channel for everyone, after asking: its history and settings are deleted, and this cannot be undone. |
| `server channel-remove NAME from CHANNEL` | Moderators | Keeps an account out of a channel. |
| `server channel-allow NAME in CHANNEL` | Moderators | Lets it back in. |
| `server signups closed`, `approval` or `open` | Owners | Sets who may sign up. |
| `server approve NAME`, `server reject NAME` | Admins | Answers a sign-up request. |
| `server approve-bot NAME`, `server reject-bot NAME` | Admins | Answers a request to be marked as a bot, after reading what the bot does; `reject-bot` also takes a bot's mark away. |
| `server disable NAME`, `server enable NAME` | Admins | Disables or enables an account. |
| `server announce TEXT` | Admins | Tells everyone. |
| `server motd TEXT`, `server motd off` | Admins | Sets or clears the message of the day. |
| `server block NAME`, `server unblock NAME` | Admins | Stops anyone making a public channel by that name, or allows it again. A channel that has it already stays until closed. |
| `server set NAME VALUE` | Owners | Changes one of the server's settings: `name` (the server's name, shown when people log in; `off` for none), `signups` (`closed`, `approval` or `open`), `turn` (the longest turn, up to `10m`), `text-days`, `text-count`, `voice-hours` and `voice-count` (history the server keeps), `member-invites` (`on` or `off`), `invite-days`, `invites-per-member`, `announcement-days` (how long announcements wait for those away), `public-channels` and `private-channels` (who may make them: `everyone`, `staff` or `nobody`), `channels-per-account` and `members-per-channel` (0 for no limit), and `auto-join` (public channels everyone joins once, separated by commas, or `none`; none at first). |
| `server restart 5m [REASON]` | Owners | Restarts the server in five minutes (or `1h30m`, `90s`; a bare number is minutes), telling everyone now, ten minutes, one minute and ten seconds before. The reason is optional. |
| `server restart off` | Owners | Calls off the planned restart; everyone hears that too. |
| `server turn 90s` | Owners | Sets the longest turn anywhere on the server, up to ten minutes (or `2m`; a bare number is seconds). Channels may set shorter ones. |
| `server staff NAME moderator`, `admin` or `none` | Owners | Chooses the server's staff. Owners are made on the server itself, and no owner's role changes from here. |

An invite-only channel has no name the server knows: give its room from
`server channels` instead. Keeping less history deletes, within a minute,
what is older or over the new limits.

### `settings`

`settings list` shows every setting with its value; `settings get NAME`
one; `settings set NAME VALUE` changes it, as in `settings set
display-name Sam Jones`. See [settings](settings.md).

`settings report FILE` saves a diagnostic report, a zip file with the
version, the system, this computer's settings and the last two log
files, to send with a bug report. Nothing is sent. `log everything` (or
`settings set log everything`) logs everything until Heimdall next
starts. See [troubleshooting](troubleshooting.md#logs).

### `audio`

| Command | What it does |
|---------|--------------|
| `audio` | Says the microphone and speakers in use, and whether you are deafened. |
| `audio devices` | Lists the microphones and speakers there are, numbered. |
| `audio microphone N`, `audio speakers N` | Uses that one, by number, by part of its name, or `default`. They change at once. |
| `audio deafen` | Deafens you, so nobody's voice plays, or hears everyone again. `audio deafen on` and `off` go one way only. Each turn is still said. |
| `audio vox` | Turns hands-free on or off: your turn starts when you speak and ends once you stop. `audio vox on` and `off` go one way only. See [hands-free](settings.md#hands-free-vox). |

These hold for every Heimdall app on this computer, and deafening stays
on when Heimdall starts again. See [settings](settings.md#audio-on-this-computer).

### `sounds`

`sounds` lists the sound packs; `sounds NAME` uses one; `sounds built-in`
goes back to the built-in sounds; `sounds new NAME` makes a pack from the
built-in sounds; `sounds play` plays them all. `sounds show` lists each
sound, numbered, on or off; `sounds play N` plays one; `sounds off N` and
`sounds on N` turn one off and on; `sounds set N FILE` gives it your own
file; `sounds reset N` puts the built-in one back; `sounds volume PERCENT` sets
how loud sounds play, 0 to 100 (50 at first), and plays one. See
[sounds](sounds.md).

## Links on the input line

A Heimdall link pasted on the input line is opened as `account paste`
opens it: a channel link adds the channel, and a login link or invitation
says what it is for. A login link or invitation shows as stars while it
is on the line, and is never kept in the input history.

## One-shot commands

Any command can follow the program's name instead. It then works the
Heimdall already running here (the daemon, the terminal UI, another
`heimdall-cli` or the desktop app), prints what comes of it, and nothing
else going on meanwhile, and ends.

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
heimdall-cli server invite create
```

It ends with exit status 1 if it could not: Heimdall is not running or not
connected, the command was wrong, `talk` did not get the floor, or the
command is one only the program running Heimdall may do. A refusal the
server gives in words is printed, but does not yet change the exit
status.

Not taken as one-shot commands, as the shell's history and other programs
would see them or they show secrets: recovery words, login links and
invitations. Linking a device, new keys, recovery, changing the password,
logging out a device and logging out are done in the program running
Heimdall. `account paste` asks for its link unseen.

## Talking with your desktop's keys

A key your desktop binds can run one-shot commands, so it talks from any
app. Under Wayland this is the way when the desktop app's global talk key
cannot be had (see [the desktop app](desktop-app.md#talking)). Bind
`heimdall-cli talk on` to the key going down and `heimdall-cli talk off`
to it coming up, to hold it to talk; or `heimdall-cli talk toggle` alone,
to press once to start and again to stop. `heimdall-cli talk reply`
answers whoever talked last.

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

Desktops whose keyboard settings run a command only on the press, as KDE
Plasma and GNOME do, take `heimdall-cli talk toggle`. Talking goes to the
conversation chosen in the program running Heimdall, or in reply mode to
whoever talked last.

## When the connection drops

If the connection drops or the server restarts, you stay logged in.
Heimdall prints and says "Connection lost. Reconnecting." once, with a
sound, and tries again by itself: after 1 second, then 2, 4 and so on up
to every 30 seconds. When it is back it says "Reconnected.", and you are
in your channels again. Meanwhile talking and anything else that needs
the server answers "Not connected. Reconnecting.". A login the server refuses is not tried again: the session ends and says
why.

If Heimdall closed unexpectedly the last time, it says so once when it
starts, with the folder the crash report is in.

## Running in the background

```sh
heimdall-cli daemon
```

The daemon runs Heimdall with no terminal or desktop. It logs in with the
kept login (log in once with `heimdall-cli login` first; with a terminal
it asks for the password if there is none), serves the control socket,
prints what happens, and keeps trying for as long as it runs: when the
server cannot be reached as it starts (the network may not be up yet),
when the connection drops, when the server restarts, and when the server
turns it away for now (too many attempts, a server error). It waits 1
second, then 2, 4 and so on up to every 30 seconds.
Control+C or SIGTERM stops it.

It ends with exit status 3, and tells the program that started it why,
when starting it again would not help: it has no login, the login is no
longer good (it is then forgotten), the server turned the account away
(disabled, or waiting for approval), or another Heimdall already runs.

### As a systemd user service

`crates/heimdall-cli/systemd` has a user service and socket for it. The
Arch packages install them to `/usr/lib/systemd/user`; otherwise copy both
files to `~/.config/systemd/user/`. If `heimdall-cli` is not in `/usr/bin`
or `/usr/local/bin`, change `ExecStart` in your copy of `heimdall.service`
to its full path, such as `%h/.cargo/bin/heimdall-cli daemon`.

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

The service is restarted after a failure, but not after exit status 3:
log in again with `heimdall-cli login`, and the next use of the socket
starts it. To stop Heimdall and keep it stopped, stop the socket too, or
the next program to use the socket starts it again:

```sh
systemctl --user stop heimdall.socket heimdall.service
```

User services stop when you log out. To keep Heimdall running while you
are not logged in, turn on lingering for your user yourself, if you want
that:

```sh
loginctl enable-linger
```

Follow its output with `journalctl --user -u heimdall -f`.

### Working the background Heimdall

While the daemon runs, `heimdall-cli` on its own, `heimdall-tui` without an
address, and one-shot commands all work it through the control socket.
Linking devices, new keys, recovery, changing the password and logging out
other devices cannot be done that way: stop the background Heimdall, then
run `heimdall-cli` on its own to do them.
