# The terminal UI

`heimdall-tui` is a full-screen terminal app for Linux, for a console, a
terminal, a small single-board computer or a remote shell; it needs no
desktop. It shows your conversations, the selected one's history and an activity log, and takes the
same commands as `heimdall-cli` on its command line.

## Starting it

```sh
heimdall-tui
heimdall-tui kim@example.org
heimdall-tui --server 127.0.0.1:7373 --address kim@heimdall.test
heimdall-tui --plain
```

| Option | Meaning |
|--------|---------|
| `ADDRESS`, or `-a`, `--address ADDRESS` | Your address. Without one, the last address used. |
| `-s`, `--server SERVER` | The server, if it cannot be found from the address's domain: a host, `host:port`, or a `ws://` or `wss://` URL. |
| `--no-remember` | Do not stay logged in on this computer. |
| `--plain` | No colors, bold or reverse text: the selected row shows only by its `> ` marker. |
| `--audio-driver DRIVER` | The sound system OpenAL uses: `pipewire`, `pulse`, `alsa` or `oss`. Also `HEIMDALL_AUDIO_DRIVER`. |

Started without an address while another Heimdall program already runs on
this computer (the desktop app, `heimdall-cli`, or `heimdall-cli daemon`),
it controls that one through the control socket and skips logging in;
that program keeps the login. Otherwise, or given an address, it shows the
login screen, runs Heimdall itself and, once logged in, serves the control
socket for other programs until it logs out.

If the connection drops or the server restarts, you stay logged in: it
says "Connection lost. Reconnecting." once, the status line shows "Not
connected, reconnecting as" your address, and it tries again by itself,
waiting longer each time up to every 30 seconds, until it says
"Reconnected.". A saved login that cannot get through as the program
starts (the server cannot be reached, too many attempts) is tried in the
same way; `account login` starts over, and F10 quits.

If the session ends, it says why; `account login` connects again.

## The login screen

The fields are the address and the password; Tab, Shift+Tab, Up and Down
move between them. Enter on the address logs in with the saved login, if
there is one; Enter on the password logs in with the password typed.

| Key | Action |
|-----|--------|
| Enter | Logs in: with the saved login on the address, with the password on the password field. |
| F2 | Signs up for a new account; F2 again or Escape goes back. |
| F3 | Logs in through your browser instead of the password. |
| Escape | Cancels a link, a sign-up or a browser login. |
| F10, Control+Q or Control+C | Quits. |

- **Links.** A Heimdall link may be pasted at the address. A login link
  names its account and server, and Enter logs in with it (Escape leaves
  it); an invite link opens sign-up with the invite filled in; a channel
  link is saved, and the channel joined once you are logged in. A login
  link or invite link at the address shows as stars.
- **Signing up (F2).** The address (a bare name will do with an invite
  link), the password twice, an invite code or link if you have one, and
  a note for the server's admins. Enter goes on line by line and signs up
  on the last. The passwords and the invite code show as stars. If the account must wait for an admin's approval, it says so and
  goes back to logging in.
- **The browser (F3),** for the address typed: it shows a web address and
  a short code. Open the address on this or any other device (with a
  desktop, `DISPLAY` or `WAYLAND_DISPLAY` set, the browser opens too), log
  in there with your password or a passkey, and type the code; the app
  logs in once you approve it. A server whose web pages are off says so.
- **Two-step verification.** An account with it on asks for a code after
  the password, on the command line, not shown: the authenticator app's
  code or a backup code. Escape cancels the login.

More in [logging in](logging-in.md).

## The screen

Top to bottom, one full-width pane above another, with no borders:

1. **The status line:** connected or not, your status, talking or not,
   and invites and missed voice messages waiting.
2. **The conversation list:** channels, then contacts, with Echo, the
   test contact.
3. **The history** of the selected conversation: messages, and voice
   messages heard, sent or missed, as saved on this computer.
4. **The activity log:** everything announced, newest last; the last
   2,000 lines are kept.
5. **The command line**, which takes the same commands as `heimdall-cli`
   (see [command groups](terminal-client.md#command-groups)).

The terminal's cursor sits on the focused row, so screen readers follow
it, and the selected row starts with `> ` as well as being shown in
reverse. The screen is redrawn only when a key or an event comes.

## Keys

| Key | Action |
|-----|--------|
| Tab, Shift+Tab | Move between the conversation list, the history, the activity log and the command line. |
| Up, Down, Home, End, Page Up, Page Down | Move in a list. Page Up and Page Down move ten rows. |
| A letter, in the conversation list | Moves to the next conversation starting with it. |
| Enter, on a conversation | Selects it: talking goes there, and its history is shown. |
| Enter, on a voice message in the history | Plays it. |
| Enter, on a message in the history | Starts a reply to that message: the command line gets `history reply` and the message's number, and you type your answer after it. |
| Control+O, on a reply in the history | Goes to the message it answers. If the history shown does not have it, the activity log says what is known of it. |
| F1 | In a terminal that says when a key is let go (one that supports the kitty keyboard protocol): hold to talk to the selected conversation, and let go to stop. Double-tap it (press again within 200 milliseconds of letting go) to lock talking on; it says "Talk lock on", and the next press stops. In other terminals, it starts talking, and pressing again stops. |
| Control+T | Starts talking; pressing again stops, in any terminal. |
| F2 | Goes to the command line. |
| Up, Down, on the command line | Bring back commands typed before. |
| Enter, on an empty command line | Starts or stops talking, as F1 does. |
| Escape | Stops playback, or closes the help or the settings. |
| F12, or `help` | Shows or hides the keys and commands in a pane to scroll through. |
| F8, or `audio deafen` | Deafens you, so you hear no one, or undeafens you. The status line says "deafened" while it is on. |
| F7, or `audio vox` | Turns voice activity on or off: talking starts when you speak and stops when you go quiet. The status line says "voice activity" while it is on. |
| F9, or `settings` | Shows or hides the settings in a pane. Enter on one puts `settings set` and its name on the command line, to type the new value. See [settings](settings.md). |
| F10, Control+Q or Control+C | Quits. |

On the command line, Control+A and Control+E go to the start and end,
and Control+U clears it.

## Messages and missed voice

- Incoming messages appear in the activity log, with a sound, and in the
  conversation's history. Nudges and announcements appear in the activity
  log.
- To write, select the conversation and type `msg TEXT`, or press Enter
  on a message in the history to reply to it.
- A reply says which message it answers. It reads with a lead-in, such as
  `Kim, 14:06, replying to Sam, "where are you": on my way`, in the
  history and as it arrives. `history reply N TEXT` and `history original
  N` do the same from the command line, by the number each line of the
  history starts with.
- `history react N EMOJI` reacts to an item, and the same again takes it
  back. Reactions read at the end of the item's line, such as
  `Reactions: 👍 from Sam and You`, and a reaction to your own message is
  announced as it arrives.
- `history emoji WORDS` finds emoji by name, with their short codes; a
  short code such as `:thumbsup:` becomes its emoji in messages and
  reactions.
- Missed voice messages show in the status line and the history. Enter on one
  plays it; `play`, `play again` and `play stop` work as in
  [the terminal client](terminal-client.md#messages-nudges-and-history).

## Secrets on the command line

`account password` and `account paste` ask on the command line itself,
which shows stars until they are answered; Escape leaves them. A login
link or invite link typed or pasted there shows as stars too, and is
never saved in the command history. `account recover` followed by your
recovery key's words is not saved in the command history either.

When the terminal UI controls a Heimdall running elsewhere, linking devices,
new keys, recovery, changing the password and logging out other devices
are done in that program, not here.
