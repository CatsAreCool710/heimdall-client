//! The Account and Settings dialogs, laid out as a screen reader user
//! expects: a tab for each category, then OK, Cancel and Apply. Account
//! holds what goes to every device of the account through its sealed
//! vault; Settings holds this computer's.
//!
//! Also the smaller dialogs about people: who can hear a conversation, a
//! conversation's own mute, voice, volume and read-aloud switches, and
//! warnings.

use heimdall_core::audio::Tone;
use heimdall_core::audio_settings::{
    Duplex, NoiseSuppression, QualityChoice, VoxSensitivity, WhenTooSlow, WhileTalking,
};
use heimdall_core::engine::{self, Command, Hearer};
use heimdall_core::history::Limits;
use heimdall_core::logs;
use heimdall_core::sound_styles::{self, SoundStyle};
use heimdall_core::sounds;
use heimdall_proto::{
    Availability, MAX_DISPLAY_NAME, MAX_STATUS_MESSAGE, SortOrder, Status, Target,
};
use wxdragon::prelude::*;

use crate::{App, GAP, Item, Shared, action};

/// The width of a page, in device-independent pixels.
const PAGE_WIDTH: i32 = 420;

/// What a status choice says invisible does not hide, in one sentence.
pub(crate) const INVISIBLE_HIDES: &str = "Invisible shows you as offline to your contacts, but the server still knows you are connected, and the members of your conversations still see that you are in them and count you among those who can hear.";

/// The availabilities in the order the status choice lists them.
const AVAILABILITIES: [Availability; 4] = [
    Availability::Available,
    Availability::Away,
    Availability::Busy,
    Availability::Invisible,
];

/// A dialog of pages: a tab for each category, Ctrl+Tab and
/// Ctrl+Shift+Tab to move between them.
struct Paged {
    dialog: Dialog,
    tabs: Notebook,
    pages: Vec<(Panel, BoxSizer)>,
    outer: BoxSizer,
}

impl Paged {
    fn new(frame: &Frame, title: &str, names: &[&str]) -> Paged {
        // Resizable, for large text or a long translation: the pages
        // grow with it, and it never gets smaller than what fits.
        let dialog = Dialog::builder(frame, title)
            .with_style(DialogStyle::DefaultDialogStyle | DialogStyle::ResizeBorder)
            .build();
        let gap = dialog.from_dip_int(GAP);
        let outer = BoxSizer::builder(Orientation::Vertical).build();
        let tabs = Notebook::builder(&dialog).build();
        let mut pages = Vec::new();
        for name in names {
            let panel = Panel::builder(&tabs).build();
            let sizer = BoxSizer::builder(Orientation::Vertical).build();
            tabs.add_page(&panel, name, pages.is_empty(), None);
            pages.push((panel, sizer));
        }
        outer.add(&tabs, 1, SizerFlag::Expand | SizerFlag::All, gap);
        Paged {
            dialog,
            tabs,
            pages,
            outer,
        }
    }

    fn page(&self, i: usize) -> (&Panel, &BoxSizer) {
        let (p, s) = &self.pages[i];
        (p, s)
    }

    /// A line of text on a page.
    fn text(&self, i: usize, label: &str) -> StaticText {
        let (panel, sizer) = self.page(i);
        let text = StaticText::builder(panel).with_label(label).build();
        text.wrap(panel.from_dip_int(PAGE_WIDTH));
        sizer.add(
            &text,
            0,
            SizerFlag::Expand | SizerFlag::All,
            panel.from_dip_int(GAP),
        );
        text
    }

    /// A labelled text box on a page.
    fn field(&self, i: usize, label: &str, value: &str) -> TextCtrl {
        let (panel, sizer) = self.page(i);
        let field = crate::labelled(
            panel,
            sizer,
            label,
            |p| {
                TextCtrl::builder(p)
                    .with_size(p.from_dip(Size::new(PAGE_WIDTH, -1)))
                    .build()
            },
            0,
        );
        field.set_value(value);
        field
    }

    /// A labelled choice on a page.
    fn choice(&self, i: usize, label: &str, choices: &[&str], selected: usize) -> Choice {
        let (panel, sizer) = self.page(i);
        crate::labelled(
            panel,
            sizer,
            label,
            |p| {
                Choice::builder(p)
                    .with_choices(choices.iter().map(|c| c.to_string()).collect())
                    .with_selection(Some(selected as u32))
                    .build()
            },
            0,
        )
    }

    /// A labelled number on a page.
    fn number(&self, i: usize, label: &str, value: u32, max: i32) -> SpinCtrl {
        let (panel, sizer) = self.page(i);
        crate::labelled(
            panel,
            sizer,
            label,
            |p| {
                SpinCtrl::builder(p)
                    .with_range(1, max)
                    .with_initial_value(value.min(max as u32) as i32)
                    .build()
            },
            0,
        )
    }

    /// A check box on a page.
    fn check(&self, i: usize, label: &str, on: bool) -> CheckBox {
        let (panel, sizer) = self.page(i);
        let check = CheckBox::builder(panel).with_label(label).build();
        check.set_value(on);
        sizer.add(&check, 0, SizerFlag::All, panel.from_dip_int(GAP));
        check
    }

    /// A button on a page that runs a menu command, such as one opening
    /// its own dialog.
    fn command(&self, i: usize, label: &str, app: &Shared, id: i32) -> Button {
        let (panel, sizer) = self.page(i);
        let b = Button::builder(panel).with_label(label).build();
        sizer.add(&b, 0, SizerFlag::All, panel.from_dip_int(GAP));
        let app = app.clone();
        b.on_click(move |_| action(&app, id));
        b
    }

    /// Lays it out with OK, Cancel and Apply, runs it, and calls `apply`
    /// on OK and on Apply; OK closes it only if `apply` says all was
    /// taken. The tabs start with the focus.
    fn run(self, apply: impl Fn() -> bool + 'static) {
        let gap = self.dialog.from_dip_int(GAP);
        for (panel, sizer) in self.pages {
            panel.set_sizer_and_fit(sizer, true);
        }
        let buttons = BoxSizer::builder(Orientation::Horizontal).build();
        let ok = Button::builder(&self.dialog)
            .with_id(ID_OK)
            .with_label("OK")
            .build();
        let cancel = Button::builder(&self.dialog)
            .with_id(ID_CANCEL)
            .with_label("Cancel")
            .build();
        let apply_button = Button::builder(&self.dialog)
            .with_id(ID_APPLY)
            .with_label("&Apply")
            .build();
        for b in [&ok, &cancel, &apply_button] {
            buttons.add(b, 0, SizerFlag::All, gap / 2);
        }
        self.outer
            .add_sizer(&buttons, 0, SizerFlag::AlignRight | SizerFlag::All, gap / 2);
        ok.set_default();
        self.dialog.set_sizer_and_fit(self.outer, true);
        self.dialog.centre();
        let apply = std::rc::Rc::new(apply);
        {
            let (apply, dialog) = (apply.clone(), self.dialog);
            ok.on_click(move |_| {
                if apply() {
                    dialog.end_modal(ID_OK);
                }
            });
        }
        {
            let apply = apply.clone();
            apply_button.on_click(move |_| {
                apply();
            });
        }
        self.tabs.set_focus();
        self.dialog.show_modal();
        self.dialog.destroy();
    }
}

/// File, Account: what the account shows of you and what it does on every
/// device, and its security.
pub(crate) fn account_dialog(app: &Shared) {
    let (frame, logged_in, name, status, auto_join, web, unlinked) = {
        let a = app.borrow();
        (
            a.w.frame,
            a.logged_in(),
            a.display_name.clone(),
            a.status.clone(),
            a.auto_join,
            a.web,
            a.unlinked,
        )
    };
    if !logged_in {
        app.borrow_mut().say("Log in first.");
        return;
    }
    let paged = Paged::new(
        &frame,
        "Account",
        &[
            "Profile",
            "Invites",
            "Security",
            "Keys and devices",
            "Lists",
        ],
    );
    paged.text(
        0,
        "Your display name and status message are encrypted with your profile key, which only your contacts and the members of your conversations have: the server sees only your address.",
    );
    let display = paged.field(0, "&Display name", &name);
    let status_names: Vec<&str> = AVAILABILITIES
        .iter()
        .map(|a| availability_name(*a))
        .collect();
    let at = AVAILABILITIES
        .iter()
        .position(|a| *a == status.availability)
        .unwrap_or(0);
    let availability = paged.choice(0, "&Status", &status_names, at);
    paged.text(0, INVISIBLE_HIDES);
    let message = paged.field(0, "Status &message", &status.message);

    let auto = paged.check(
        1,
        "&Auto-join channels when a verified contact invites you",
        auto_join,
    );
    paged.text(
        1,
        "Otherwise each invite waits in Conversations, Invites and requests, for you to join or decline it.",
    );
    paged.command(1, "Invites &waiting...", app, crate::ID_INVITATIONS);

    paged.command(2, "Change pass&word...", app, crate::ID_CHANGE_PASSWORD);
    paged.command(
        2,
        "Authenticator app, backup codes and pass&keys...",
        app,
        crate::ID_SECURITY,
    );
    if web {
        paged.command(2, "Open my account &page", app, crate::ID_ACCOUNT_PAGE);
    }

    paged.command(3, "De&vices...", app, crate::ID_DEVICES);
    paged.command(3, "&Link a device...", app, crate::ID_LINK_DEVICE);
    paged.command(3, "Create a new &recovery key...", app, crate::ID_RECOVERY);
    paged.command(
        3,
        "C&hange keys and unlink other devices...",
        app,
        crate::ID_CHANGE_KEYS,
    );
    // Only for a device not linked yet: a linked one changes its keys
    // above instead, keeping the lists.
    if unlinked {
        paged.command(3, "&Start over with new keys...", app, crate::ID_START_OVER);
    }

    let sort_now = app.borrow().sort;
    let sort_names: Vec<String> = SortOrder::ALL.iter().map(|o| sort_name(*o)).collect();
    let sort_names: Vec<&str> = sort_names.iter().map(String::as_str).collect();
    let sort = paged.choice(
        4,
        "&Sort conversations",
        &sort_names,
        SortOrder::ALL
            .iter()
            .position(|o| *o == sort_now)
            .unwrap_or(0),
    );
    paged.text(
        4,
        "Pinned conversations come first, then the rest in this order, on every device of your account. A computer can have its own order, in its Settings, Lists. Pin a conversation with Ctrl+Shift+T.",
    );

    let app = app.clone();
    paged.run(move || {
        if let Some(order) = sort
            .get_selection()
            .and_then(|n| SortOrder::ALL.get(n as usize).copied())
            && order != app.borrow().sort
        {
            app.borrow().send(Command::SetSort(order));
        }
        let mut a = app.borrow_mut();
        let name = display.get_value().trim().to_string();
        if name.chars().count() > MAX_DISPLAY_NAME {
            drop(a);
            display.set_focus();
            crate::account::tell(
                &app,
                format!("A display name is at most {MAX_DISPLAY_NAME} characters."),
                true,
            );
            return false;
        }
        let words = message.get_value().trim().to_string();
        if words.chars().count() > MAX_STATUS_MESSAGE {
            drop(a);
            message.set_focus();
            crate::account::tell(
                &app,
                format!("A status message is at most {MAX_STATUS_MESSAGE} characters."),
                true,
            );
            return false;
        }
        if name != a.display_name {
            a.display_name = name.clone();
            a.send(Command::SetDisplayName(name));
        }
        let wanted = Status {
            availability: availability
                .get_selection()
                .and_then(|i| AVAILABILITIES.get(i as usize).copied())
                .unwrap_or_default(),
            message: words,
        };
        if wanted != a.status {
            a.send(Command::SetStatus(wanted));
        }
        if auto.get_value() != a.auto_join {
            a.send(Command::SetAutoJoin(auto.get_value()));
        }
        true
    });
}

/// How an availability reads in the status choice.
pub(crate) fn availability_name(a: Availability) -> &'static str {
    match a {
        Availability::Available => "Available",
        Availability::Away => "Away",
        Availability::Busy => "Busy, do not disturb",
        Availability::Invisible => "Invisible, shown offline to contacts",
    }
}

/// File, Settings: what this computer does.
pub(crate) fn settings_dialog(app: &Shared) {
    let (frame, speak, read, say_listeners, control_socket, limits, talk_mode, tray, global) = {
        let a = app.borrow();
        (
            a.w.frame,
            a.speech.enabled,
            a.read_messages,
            a.say_listeners,
            a.control_socket,
            a.history_limits,
            a.talk_mode,
            a.tray_settings,
            a.global_key_name(),
        )
    };
    let paged = Paged::new(
        &frame,
        "Settings",
        &[
            "Talking",
            "Input",
            "Output",
            "Sounds",
            "Speech",
            "Notifications",
            "History",
            "Scripting",
            "Diagnostics",
            "Lists",
            #[cfg(any(windows, target_os = "linux"))]
            "Window",
        ],
    );
    paged.command(0, "&Push-to-talk key...", app, crate::ID_TALK_KEY);
    let modes = [
        "Hold to talk; double-tap to lock talking on until the next press",
        "Press to start talking, press again to stop",
    ];
    let mode = paged.choice(
        0,
        "Push-to-talk key &mode",
        &modes,
        usize::from(talk_mode == crate::talk_key::Mode::Toggle),
    );
    paged.text(
        0,
        &match global {
            Some(name) => format!("Global push-to-talk key: {name}. It talks from any app, with Heimdall in the background too."),
            None => "No global push-to-talk key: the push-to-talk key works only in Heimdall's window.".to_string(),
        },
    );
    paged.command(0, "&Global push-to-talk key...", app, crate::ID_GLOBAL_KEY);
    let listeners = paged.check(
        0,
        "Announce &who can hear when I talk, as in To Testers, 4 can hear",
        say_listeners,
    );

    let speak = paged.check(
        4,
        "&Speak announcements through the screen reader (Ctrl+Shift+S)",
        speak,
    );
    let read = paged.check(4, "&Read messages aloud as they arrive", read);
    let notify_now = app.borrow().notifications;
    let notify = paged.check(
        5,
        "Show desktop &notifications when Heimdall is not in front",
        notify_now,
    );
    paged.text(
        5,
        "For messages, reactions to your messages, nudges, contact requests and invites. Never for conversations with notifications muted, or while your status is Busy.",
    );
    paged.text(
        4,
        "A conversation can have its own: select it, then Conversations, Conversation settings.",
    );

    let audio = audio_page(&paged, 1, 2);
    sounds_page(&paged, 3, app);

    paged.text(
        6,
        "How much this computer saves of your conversations. Older items go first when a limit is reached.",
    );
    let texts = paged.number(
        6,
        "Most &messages per conversation",
        limits.texts,
        1_000_000,
    );
    let turns = paged.number(
        6,
        "Most &voice messages per conversation",
        limits.turns,
        100_000,
    );
    let megabytes = paged.number(
        6,
        "Most &space in all, in megabytes",
        (limits.total_bytes >> 20) as u32,
        100_000,
    );
    paged.command(6, "C&lear all history...", app, crate::ID_CLEAR_ALL_HISTORY);

    let scripting = paged.check(
        7,
        "&Let scripts and other programs control Heimdall",
        control_socket,
    );
    paged.text(
        7,
        "Scripts and other programs of yours can talk, send messages and follow events while you are logged in.",
    );

    let level_names = [
        "Off",
        "Normal",
        "Detailed, for bug reports",
        "Everything (trace), until Heimdall next starts",
    ];
    let level_at = match logs::level() {
        logs::Level::Off => 0,
        logs::Level::Normal => 1,
        logs::Level::Detailed => 2,
        logs::Level::Everything => 3,
    };
    let level = paged.choice(8, "Diagnostic &log", &level_names, level_at);
    paged.text(
        8,
        "The log stays on this computer. A detailed log names your conversations, so share it only with someone you trust. Everything is for hunting one bug: it logs every step, grows fast, and goes back to Normal when Heimdall next starts. To send the logs with a bug report, use Help, Save a diagnostic report.",
    );
    paged.command(8, "Open the log &folder", app, crate::ID_LOG_FOLDER);

    #[cfg(any(windows, target_os = "linux"))]
    let tray_checks = {
        paged.text(
            10,
            "Heimdall can keep running in the notification area, beside the clock, with its window hidden. Starting Heimdall again, or choosing its icon there, brings the window back; File, Quit closes it.",
        );
        (
            paged.check(
                10,
                "&Closing the window (Alt+F4) puts Heimdall in the notification area",
                tray.close,
            ),
            paged.check(
                10,
                "&Minimizing puts Heimdall in the notification area",
                tray.minimize,
            ),
            paged.check(
                10,
                "&Start in the notification area when the login is saved",
                tray.start,
            ),
            paged.check(
                10,
                if cfg!(windows) {
                    "Start Heimdall when I &log in to Windows"
                } else {
                    "Start Heimdall when I &log in"
                },
                crate::autostart::is_on(),
            ),
        )
    };
    let sort_here = sort_page(&paged, 9, app);
    #[cfg(not(any(windows, target_os = "linux")))]
    let _ = tray;
    let app = app.clone();
    paged.run(move || {
        apply_audio(&app, &audio);
        sort_here.apply(&app);
        let mut a = app.borrow_mut();
        #[cfg(any(windows, target_os = "linux"))]
        {
            let wanted = crate::TraySettings {
                close: tray_checks.0.get_value(),
                minimize: tray_checks.1.get_value(),
                start: tray_checks.2.get_value(),
            };
            if wanted != a.tray_settings {
                a.set_tray_settings(wanted);
            }
            let login = tray_checks.3.get_value();
            if login != crate::autostart::is_on() {
                match crate::autostart::set(login) {
                    Ok(()) => a.say(if login {
                        "Heimdall starts when you log in."
                    } else {
                        "Heimdall no longer starts when you log in."
                    }),
                    Err(e) => a.say(&format!("Could not change starting at login: {e}")),
                }
            }
        }
        let wanted_mode = if mode.get_selection() == Some(1) {
            crate::talk_key::Mode::Toggle
        } else {
            crate::talk_key::Mode::Hold
        };
        if wanted_mode != a.talk_mode {
            a.set_talk_mode(wanted_mode);
        }
        if listeners.get_value() != a.say_listeners {
            a.set_say_listeners(listeners.get_value());
        }
        if speak.get_value() != a.speech.enabled {
            a.set_speak(speak.get_value());
        }
        if read.get_value() != a.read_messages {
            a.set_read_messages(read.get_value());
        }
        if notify.get_value() != a.notifications {
            a.set_notifications(notify.get_value());
        }
        let limits = Limits {
            texts: texts.value().max(1) as u32,
            turns: turns.value().max(1) as u32,
            total_bytes: (megabytes.value().max(1) as u64) << 20,
        };
        if limits != a.history_limits {
            a.set_history_limits(limits);
        }
        if scripting.get_value() != a.control_socket {
            a.set_control_socket(scripting.get_value());
        }
        let wanted = match level.get_selection() {
            Some(0) => logs::Level::Off,
            Some(2) => logs::Level::Detailed,
            Some(3) => logs::Level::Everything,
            _ => logs::Level::Normal,
        };
        if wanted != logs::level() {
            a.set_log_level(wanted);
        }
        true
    });
}

/// The devices as a choice lists them: the system's default first, then
/// each by name, and the one chosen before if it is not here now.
fn device_names(all: Vec<String>, chosen: Option<&str>) -> (Vec<String>, Vec<Option<String>>) {
    let mut names = vec!["The system's default".to_string()];
    let mut values = vec![None];
    for d in all {
        names.push(d.clone());
        values.push(Some(d));
    }
    if let Some(chosen) = chosen
        && !values.iter().any(|v| v.as_deref() == Some(chosen))
    {
        names.push(format!("{chosen} (not connected)"));
        values.push(Some(chosen.to_string()));
    }
    (names, values)
}

/// What the Audio page shows, to apply.
pub(crate) struct AudioPage {
    choice: Choice,
    values: Vec<Option<String>>,
}

impl AudioPage {
    fn chosen(&self) -> Option<String> {
        self.choice
            .get_selection()
            .and_then(|n| self.values.get(n as usize).cloned())
            .flatten()
    }
}

/// A volume in steps of 10%, and the one set now if it is between them.
fn volume_choice(paged: &Paged, i: usize, label: &str, now: u16, most: u16) -> (Choice, Vec<u16>) {
    let mut steps: Vec<u16> = (0..=most).step_by(10).collect();
    if !steps.contains(&now) {
        steps.push(now);
        steps.sort_unstable();
    }
    let names: Vec<String> = steps
        .iter()
        .map(|v| {
            if *v == 100 {
                "100% (unchanged)".to_string()
            } else {
                format!("{v}%")
            }
        })
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let at = steps.iter().position(|v| *v == now).unwrap_or(0);
    (paged.choice(i, label, &names, at), steps)
}

/// Settings, Input and Output: the microphone and what it goes through,
/// voice activity and quality on `input`; the speakers, volume, deafening,
/// duplex and other voices on `output`.
fn audio_page(paged: &Paged, input: usize, output: usize) -> AudioChoices {
    let now = heimdall_core::audio_settings::get();
    let device = |i: usize, label: &str, all: Vec<String>, chosen: Option<&str>| {
        let (names, values) = device_names(all, chosen);
        let at = values
            .iter()
            .position(|v| v.as_deref() == chosen)
            .unwrap_or(0);
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        AudioPage {
            choice: paged.choice(i, label, &names, at),
            values,
        }
    };
    let microphone = device(
        input,
        "&Microphone",
        heimdall_core::audio::input_devices(),
        now.microphone.as_deref(),
    );
    let (mic_volume, mic_volumes) = volume_choice(
        paged,
        input,
        "Microphone &volume",
        now.mic_volume,
        heimdall_core::audio_settings::MAX_MIC_VOLUME,
    );
    let speakers = device(
        output,
        "S&peakers",
        heimdall_core::audio::output_devices(),
        now.speakers.as_deref(),
    );
    let (output_volume, output_volumes) = volume_choice(
        paged,
        output,
        "V&olume of everything Heimdall plays",
        now.output_volume,
        heimdall_core::audio_settings::MAX_OUTPUT_VOLUME,
    );
    let deafen = paged.check(output, "&Deafen: hear no one (Ctrl+Shift+D)", now.deafened);
    let when_too_slow = paged.choice(
        input,
        "If this device is too slo&w for these effects",
        &WhenTooSlow::ALL.map(WhenTooSlow::describe),
        WhenTooSlow::ALL
            .iter()
            .position(|w| *w == now.when_too_slow)
            .unwrap_or(0),
    );
    let vox = paged.check(
        input,
        "Voice &activity: talk when I speak, with no key (Ctrl+Shift+H)",
        now.vox,
    );
    let vox_sensitivity = paged.choice(
        input,
        "Voice activity &sensitivity",
        &VoxSensitivity::ALL.map(VoxSensitivity::describe),
        VoxSensitivity::ALL
            .iter()
            .position(|s| *s == now.vox_sensitivity)
            .unwrap_or(1),
    );
    let hangs: Vec<String> = heimdall_core::audio_settings::VOX_HANGS
        .iter()
        .map(|ms| heimdall_core::audio_settings::vox_hang_words(*ms))
        .collect();
    let hangs: Vec<&str> = hangs.iter().map(String::as_str).collect();
    let vox_hang = paged.choice(
        input,
        "Stop &talking after silence of",
        &hangs,
        heimdall_core::audio_settings::VOX_HANGS
            .iter()
            .position(|ms| *ms == now.vox_hang_ms)
            .unwrap_or(1),
    );
    let noise = paged.choice(
        input,
        "&Noise suppression: removes background noise from your microphone",
        &NoiseSuppression::ALL.map(NoiseSuppression::describe),
        NoiseSuppression::ALL
            .iter()
            .position(|n| *n == now.noise_suppression)
            .unwrap_or(0),
    );
    let echo = paged.check(
        input,
        "&Echo cancellation: stops your speakers being heard through your microphone",
        now.echo_cancellation,
    );
    let auto_gain = paged.check(
        input,
        "Automatic &gain: evens out how loud your voice is sent",
        now.auto_gain,
    );
    let duplex = paged.choice(
        output,
        "Hear others while talking (d&uplex)",
        &Duplex::ALL.map(Duplex::describe),
        Duplex::ALL
            .iter()
            .position(|d| *d == now.duplex)
            .unwrap_or(0),
    );
    let while_talking = paged.choice(
        output,
        "Other conversations &while you talk",
        &WhileTalking::ALL.map(WhileTalking::describe),
        WhileTalking::ALL
            .iter()
            .position(|w| *w == now.while_talking)
            .unwrap_or(0),
    );
    let hear_yourself = paged.check(
        output,
        "&Hear yourself when you talk from another device of your account",
        now.hear_yourself,
    );
    let sync_volumes = paged.check(
        output,
        "S&ync conversation volumes across your devices",
        now.sync_volumes,
    );
    let speeds: Vec<String> = heimdall_core::audio_settings::REPLAY_SPEEDS
        .iter()
        .map(|s| heimdall_core::audio_settings::replay_speed_words(*s))
        .collect();
    let speeds: Vec<&str> = speeds.iter().map(String::as_str).collect();
    let replay_speed = paged.choice(
        output,
        "&Speed of missed voice messages",
        &speeds,
        heimdall_core::audio_settings::REPLAY_SPEEDS
            .iter()
            .position(|s| *s == now.replay_speed)
            .unwrap_or(0),
    );
    let quality = paged.choice(
        input,
        "Voice &quality I send",
        &QualityChoice::ALL.map(QualityChoice::describe),
        QualityChoice::ALL
            .iter()
            .position(|q| *q == now.quality)
            .unwrap_or(0),
    );
    paged.text(
        output,
        "These apply to every Heimdall app on this computer. A device that is not connected is remembered, and used again when it is back; the default plays meanwhile. Each conversation's own volume and voice mute are in Conversations, Conversation settings.",
    );
    AudioChoices {
        microphone,
        mic_volume,
        mic_volumes,
        speakers,
        output_volume,
        output_volumes,
        deafen,
        when_too_slow,
        vox,
        vox_sensitivity,
        vox_hang,
        noise,
        echo,
        auto_gain,
        duplex,
        while_talking,
        hear_yourself,
        sync_volumes,
        replay_speed,
        quality,
    }
}

/// What the Audio page shows, to apply.
struct AudioChoices {
    microphone: AudioPage,
    mic_volume: Choice,
    mic_volumes: Vec<u16>,
    speakers: AudioPage,
    output_volume: Choice,
    output_volumes: Vec<u16>,
    deafen: CheckBox,
    when_too_slow: Choice,
    vox: CheckBox,
    vox_sensitivity: Choice,
    vox_hang: Choice,
    noise: Choice,
    echo: CheckBox,
    auto_gain: CheckBox,
    duplex: Choice,
    while_talking: Choice,
    hear_yourself: CheckBox,
    sync_volumes: CheckBox,
    replay_speed: Choice,
    quality: Choice,
}

/// A sort order as the choices list it.
fn sort_name(order: SortOrder) -> String {
    let words = order.describe();
    let mut chars = words.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// What the Lists page of Settings shows, to apply.
struct SortPage {
    choice: Choice,
    now: Option<SortOrder>,
}

impl SortPage {
    fn apply(&self, app: &Shared) {
        let wanted = self
            .choice
            .get_selection()
            .and_then(|n| (n as usize).checked_sub(1))
            .and_then(|n| SortOrder::ALL.get(n).copied());
        let a = app.borrow();
        if wanted != self.now && a.logged_in() {
            a.send(Command::SetLocalSort(wanted));
        }
    }
}

/// Settings, Lists: this computer's own order for the lists.
fn sort_page(paged: &Paged, i: usize, app: &Shared) -> SortPage {
    let (account, here) = {
        let a = app.borrow();
        (a.sort, a.sort_here)
    };
    let mut names = vec![format!("Same as your account ({})", account.describe())];
    names.extend(SortOrder::ALL.iter().map(|o| sort_name(*o)));
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let at = here
        .and_then(|h| SortOrder::ALL.iter().position(|o| *o == h))
        .map_or(0, |n| n + 1);
    let choice = paged.choice(i, "&Sort conversations on this computer", &names, at);
    paged.text(
        i,
        "Pinned conversations come first, then the rest in this order. A conversation can be pinned on this computer only in Conversations, Conversation settings.",
    );
    SortPage { choice, now: here }
}

/// Takes what the Audio page says: through the engine when logged in, so
/// the devices change at once; otherwise kept for when it starts.
fn apply_audio(app: &Shared, audio: &AudioChoices) {
    let AudioChoices {
        microphone,
        speakers,
        deafen,
        ..
    } = audio;
    let now = heimdall_core::audio_settings::get();
    // Read at each turn's start: kept, and that is all.
    let noise = audio
        .noise
        .get_selection()
        .and_then(|n| NoiseSuppression::ALL.get(n as usize).copied())
        .unwrap_or(now.noise_suppression);
    let while_talking = audio
        .while_talking
        .get_selection()
        .and_then(|n| WhileTalking::ALL.get(n as usize).copied())
        .unwrap_or(now.while_talking);
    let quality = audio
        .quality
        .get_selection()
        .and_then(|n| QualityChoice::ALL.get(n as usize).copied())
        .unwrap_or(now.quality);
    let mut next = now.clone();
    next.noise_suppression = noise;
    next.echo_cancellation = audio.echo.get_value();
    next.auto_gain = audio.auto_gain.get_value();
    next.while_talking = while_talking;
    next.duplex = audio
        .duplex
        .get_selection()
        .and_then(|n| Duplex::ALL.get(n as usize).copied())
        .unwrap_or(now.duplex);
    next.hear_yourself = audio.hear_yourself.get_value();
    next.sync_volumes = audio.sync_volumes.get_value();
    next.quality = quality;
    next.replay_speed = audio
        .replay_speed
        .get_selection()
        .and_then(|n| {
            heimdall_core::audio_settings::REPLAY_SPEEDS
                .get(n as usize)
                .copied()
        })
        .unwrap_or(now.replay_speed);
    let picked = |c: &Choice, steps: &[u16], was: u16| {
        c.get_selection()
            .and_then(|n| steps.get(n as usize).copied())
            .unwrap_or(was)
    };
    next.mic_volume = picked(&audio.mic_volume, &audio.mic_volumes, now.mic_volume);
    next.output_volume = picked(
        &audio.output_volume,
        &audio.output_volumes,
        now.output_volume,
    );
    next.when_too_slow = audio
        .when_too_slow
        .get_selection()
        .and_then(|n| WhenTooSlow::ALL.get(n as usize).copied())
        .unwrap_or(now.when_too_slow);
    next.vox_sensitivity = audio
        .vox_sensitivity
        .get_selection()
        .and_then(|n| VoxSensitivity::ALL.get(n as usize).copied())
        .unwrap_or(now.vox_sensitivity);
    next.vox_hang_ms = audio
        .vox_hang
        .get_selection()
        .and_then(|n| {
            heimdall_core::audio_settings::VOX_HANGS
                .get(n as usize)
                .copied()
        })
        .unwrap_or(now.vox_hang_ms);
    if next != now {
        let _ = heimdall_core::audio_settings::update(|s| {
            s.noise_suppression = next.noise_suppression;
            s.echo_cancellation = next.echo_cancellation;
            s.auto_gain = next.auto_gain;
            s.while_talking = next.while_talking;
            s.duplex = next.duplex;
            s.hear_yourself = next.hear_yourself;
            s.sync_volumes = next.sync_volumes;
            s.quality = next.quality;
            s.replay_speed = next.replay_speed;
            s.vox_sensitivity = next.vox_sensitivity;
            s.when_too_slow = next.when_too_slow;
            s.vox_hang_ms = next.vox_hang_ms;
            s.mic_volume = next.mic_volume;
            s.output_volume = next.output_volume;
        });
    }
    let vox = audio.vox.get_value();
    if vox != now.vox {
        set_vox(app, vox);
    }
    let (mic, out, deaf) = (microphone.chosen(), speakers.chosen(), deafen.get_value());
    let a = app.borrow();
    let online = a.logged_in();
    if (mic.clone(), out.clone()) != (now.microphone.clone(), now.speakers.clone()) {
        if online {
            a.send(Command::UseDevices {
                microphone: mic,
                speakers: out,
            });
        } else if let Err(e) = heimdall_core::audio_settings::update(|s| {
            s.microphone = mic;
            s.speakers = out;
        }) {
            drop(a);
            app.borrow_mut()
                .say(&format!("Could not save the devices: {e:#}."));
            return;
        }
    }
    if deaf != now.deafened {
        if online {
            a.send(Command::SetDeafened(deaf));
        } else {
            let _ = heimdall_core::audio_settings::update(|s| s.deafened = deaf);
            drop(a);
            let mut a = app.borrow_mut();
            a.deafened = deaf;
            a.refresh_menus();
            a.show_state();
        }
    }
}

/// Turns hands-free on or off: through the engine when logged in, which
/// says so; otherwise kept for when you are.
pub(crate) fn set_vox(app: &Shared, on: bool) {
    let online = app.borrow().logged_in();
    if online {
        app.borrow().send(Command::SetVox(on));
    } else {
        let _ = heimdall_core::audio_settings::update(|s| s.vox = on);
        app.borrow_mut().refresh_menus();
    }
}

/// Settings, Sounds: the pack in use, and each sound, to play, turn on or
/// off, or give a file of your own. These take effect at once.
fn sounds_page(paged: &Paged, i: usize, app: &Shared) {
    let (panel, sizer) = paged.page(i);
    let (panel, sizer) = (*panel, sizer);
    let frame = app.borrow().w.frame;
    let gap = panel.from_dip_int(GAP);
    let packs_now = sounds::packs();
    let pack_names = |packs: &[String]| {
        let mut names = vec!["Built-in sounds".to_string()];
        names.extend(packs.iter().cloned());
        names
    };
    let pack_at = |packs: &[String]| {
        sounds::current()
            .and_then(|c| packs.iter().position(|p| *p == c))
            .map_or(0, |n| n as u32 + 1)
    };
    // The style of the built-in sounds, each with what it sounds like.
    let style_names: Vec<String> = SoundStyle::ALL
        .iter()
        .map(|s| format!("{}: {}", s.label(), s.describe()))
        .collect();
    let style_names: Vec<&str> = style_names.iter().map(String::as_str).collect();
    let style_now = sound_styles::current();
    let style = paged.choice(
        i,
        "Built-in sound st&yle",
        &style_names,
        SoundStyle::ALL
            .iter()
            .position(|s| *s == style_now)
            .unwrap_or(0),
    );
    let names = pack_names(&packs_now);
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let pack = paged.choice(i, "Sound &pack", &names, pack_at(&packs_now) as usize);
    // Steps of 10%, and the volume set now if it is between them.
    let volume_now = heimdall_core::audio_settings::get().sounds_volume;
    let mut volumes: Vec<u16> = (0..=heimdall_core::audio_settings::MAX_SOUNDS_VOLUME)
        .step_by(10)
        .collect();
    if !volumes.contains(&volume_now) {
        volumes.push(volume_now);
        volumes.sort_unstable();
    }
    let volume_names: Vec<String> = volumes
        .iter()
        .map(|v| {
            if *v == heimdall_core::audio_settings::DEFAULT_SOUNDS_VOLUME {
                format!("{v}% (the default)")
            } else {
                format!("{v}%")
            }
        })
        .collect();
    let volume_names: Vec<&str> = volume_names.iter().map(String::as_str).collect();
    let volume = paged.choice(
        i,
        "Sound vol&ume (not voices)",
        &volume_names,
        volumes.iter().position(|v| *v == volume_now).unwrap_or(0),
    );
    let list = crate::labelled(
        &panel,
        sizer,
        "&Sounds (checked ones play)",
        |p| {
            CheckListBox::builder(p)
                .with_size(p.from_dip(Size::new(PAGE_WIDTH, 220)))
                .build()
        },
        1,
    );
    let packs = std::rc::Rc::new(std::cell::RefCell::new(packs_now));
    // Fills the list from what is in use now, keeping the selection.
    let refresh = move || {
        let at = list.get_selection();
        list.clear();
        for (n, row) in sounds::rows().iter().enumerate() {
            list.append(&format!(
                "{} ({})",
                row.tone.describe(),
                if row.own {
                    "the pack's own"
                } else {
                    "built in"
                }
            ));
            list.check(n as u32, row.on);
        }
        if let Some(at) = at {
            list.set_selection(at, true);
        } else if list.get_count() > 0 {
            list.set_selection(0, true);
        }
    };
    refresh();
    let selected = move || {
        list.get_selection()
            .and_then(|n| Tone::ALL.get(n as usize).copied())
    };
    let say = {
        let app = app.clone();
        move |text: String| app.borrow_mut().say(&text)
    };

    {
        let say = say.clone();
        style.on_selection_changed(move |_| {
            let Some(chosen) = style
                .get_selection()
                .and_then(|n| SoundStyle::ALL.get(n as usize).copied())
            else {
                return;
            };
            // Choosing it plays its talk permit, to hear it.
            match sound_styles::choose(chosen) {
                Ok(()) => say(format!("The built-in sounds are {} now.", chosen.label())),
                Err(e) => say(format!("Could not change the sounds: {e:#}.")),
            }
        });
    }
    {
        let (say, refresh, packs) = (say.clone(), refresh, packs.clone());
        pack.on_selection_changed(move |_| {
            let name = pack
                .get_selection()
                .and_then(|n| (n as usize).checked_sub(1))
                .and_then(|n| packs.borrow().get(n).cloned());
            let said = match sounds::choose(name.as_deref()) {
                Ok(problems) => sounds::chosen_text(name.as_deref(), &problems),
                Err(e) => format!("Could not change the sounds: {e:#}."),
            };
            refresh();
            say(said);
        });
    }
    {
        let say = say.clone();
        volume.on_selection_changed(move |_| {
            if let Some(v) = volume
                .get_selection()
                .and_then(|n| volumes.get(n as usize).copied())
                && let Err(e) = sounds::set_volume(v)
            {
                say(format!("Could not change the sounds volume: {e:#}."));
            }
        });
    }
    list.on_toggled(move |e| {
        if let Some(n) = e.get_selection()
            && let Some(tone) = Tone::ALL.get(n as usize).copied()
        {
            let on = list.is_checked(n);
            if let Err(e) = sounds::set_on(tone, on) {
                tracing::warn!("turning a sound on or off: {e:#}");
            }
        }
    });
    list.on_double_clicked(move |_| {
        if let Some(tone) = selected() {
            sounds::preview(tone);
        }
    });
    // Enter on the list plays the selected sound, as Play does, instead
    // of pressing the dialog's OK. The dialog sees keys before the list.
    paged.dialog.on_char_hook(move |event| {
        if let WindowEventData::Keyboard(key) = &event
            && matches!(key.get_key_code(), Some(WXK_RETURN | WXK_NUMPAD_ENTER))
            && !key.control_down()
            && !key.alt_down()
            && !key.shift_down()
            && list.has_focus()
            && let Some(tone) = selected()
        {
            sounds::preview(tone);
            return;
        }
        event.skip(true);
    });

    let row = BoxSizer::builder(Orientation::Horizontal).build();
    let button = |label: &str| {
        let b = Button::builder(&panel).with_label(label).build();
        row.add(&b, 0, SizerFlag::All, gap / 2);
        b
    };
    let play = button("P&lay");
    let change = button("&Change...");
    let built_in = button("Use &built-in");
    let play_all = button("Play &all");
    sizer.add_sizer(&row, 0, SizerFlag::All, gap / 2);
    let row2 = BoxSizer::builder(Orientation::Horizontal).build();
    let new_pack = Button::builder(&panel).with_label("&New pack...").build();
    let folder = Button::builder(&panel)
        .with_label("Open the packs &folder")
        .build();
    row2.add(&new_pack, 0, SizerFlag::All, gap / 2);
    row2.add(&folder, 0, SizerFlag::All, gap / 2);
    sizer.add_sizer(&row2, 0, SizerFlag::All, gap / 2);
    paged.text(
        i,
        "Space on a sound turns it on or off; Enter or Play plays it, even when off. Change gives it a WAV, OGG, FLAC or MP3 file of yours, up to three seconds; it goes into the pack in use, so the built-in sounds need a pack of your own first, which Change offers to create.",
    );

    play.on_click(move |_| {
        if let Some(tone) = selected() {
            sounds::preview(tone);
        }
    });
    play_all.on_click(move |_| sounds::preview_all());

    // Makes a pack from the built-in sounds and uses it; its name, if made.
    let make_pack = {
        let (say, refresh, packs) = (say.clone(), refresh, packs.clone());
        move |why: &str| -> Option<String> {
            let name = crate::ask_with(&frame, why, "New sound pack", "My sounds")
                .filter(|n| !n.trim().is_empty())?;
            let name = name.trim().to_string();
            if let Err(e) = sounds::write_default_pack(&name) {
                say(format!("Could not create the sound pack: {e:#}."));
                return None;
            }
            if let Err(e) = sounds::choose(Some(&name)) {
                say(format!(
                    "Created {name}, but it could not be loaded: {e:#}."
                ));
                return None;
            }
            let now = sounds::packs();
            pack.clear();
            for n in pack_names(&now) {
                pack.append(&n);
            }
            pack.set_selection(pack_at(&now));
            *packs.borrow_mut() = now;
            refresh();
            Some(name)
        }
    };
    {
        let (say, make_pack) = (say.clone(), make_pack.clone());
        new_pack.on_click(move |_| {
            if let Some(name) = make_pack(
                "A name for the new sound pack. It starts as a copy of the built-in sounds, for you to change one by one.",
            ) {
                say(format!("Created the sound pack {name}, and it is in use."));
            }
        });
    }
    {
        let (say, refresh) = (say.clone(), refresh);
        change.on_click(move |_| {
            let Some(tone) = selected() else {
                return;
            };
            if sounds::current().is_none()
                && make_pack(
                    "The built-in sounds cannot change, so your sound goes into a pack of your own: a copy of the built-in sounds. A name for it:",
                )
                .is_none()
            {
                return;
            }
            let dialog = FileDialog::builder(&panel)
                .with_message(&format!("A sound for: {}", tone.describe()))
                .with_wildcard(
                    "Sound files (*.wav, *.ogg, *.flac, *.mp3)|*.wav;*.ogg;*.flac;*.mp3|All files|*.*",
                )
                .with_style(FileDialogStyle::Open | FileDialogStyle::FileMustExist)
                .build();
            if dialog.show_modal() != ID_OK {
                return;
            }
            let Some(path) = dialog.get_path() else {
                return;
            };
            match sounds::set_file(tone, std::path::Path::new(&path)) {
                Ok(()) => {
                    refresh();
                    sounds::preview(tone);
                    say(format!("{} plays your sound now.", tone.describe()));
                }
                Err(e) => say(format!("Could not use it: {e:#}.")),
            }
        });
    }
    {
        let (say, refresh) = (say.clone(), refresh);
        built_in.on_click(move |_| {
            let Some(tone) = selected() else {
                return;
            };
            match sounds::use_built_in(tone) {
                Ok(()) => {
                    refresh();
                    say(format!("{}: built in again.", tone.describe()));
                }
                Err(e) => say(format!("Could not change it: {e:#}.")),
            }
        });
    }
    folder.on_click(move |_| {
        if let Some(dir) = sounds::sounds_dir() {
            let _ = heimdall_core::links::create_private_dir(&dir);
            if !wxdragon::utils::launch_default_application(&dir.to_string_lossy()) {
                say(format!("Sound packs are in {}.", dir.display()));
            }
        }
    });
}

/// Conversations, Conversation settings: the selected conversation's own
/// switches.
pub(crate) fn conversation_dialog(app: &Shared) {
    let (frame, item, global) = {
        let a = app.borrow();
        (a.w.frame, a.selected().cloned(), a.read_messages)
    };
    let Some(item) = item else {
        app.borrow_mut().say("Select a conversation first.");
        return;
    };
    let (muted, voice_muted, read_aloud, volume, local_volume, pinned, local_pinned) = match &item {
        Item::Channel(c) => (
            c.muted,
            c.voice_muted,
            c.read_aloud,
            c.volume.unwrap_or(100),
            c.local_volume,
            c.pinned,
            c.local_pinned,
        ),
        Item::Contact(c) => (
            c.muted,
            c.voice_muted,
            c.read_aloud,
            c.volume.unwrap_or(100),
            c.local_volume,
            c.pinned,
            c.local_pinned,
        ),
    };
    // A contact is a person: "their", not "its".
    let (its, voices) = match &item {
        Item::Channel(_) => (
            "its",
            "everyone in it, as well as each contact's own volume",
        ),
        Item::Contact(_) => ("their", "their voice, here and in channels"),
    };
    let target = item.target();
    let name = engine::target_name(&target).to_string();
    let dialog = Dialog::builder(&frame, &format!("{name}: conversation settings")).build();
    let gap = dialog.from_dip_int(GAP);
    let sizer = BoxSizer::builder(Orientation::Vertical).build();
    let pin = CheckBox::builder(&dialog)
        .with_label("&Pinned to the top of the list, on every device of your account")
        .build();
    pin.set_value(pinned);
    sizer.add(&pin, 0, SizerFlag::All, gap);
    let pin_here_label = StaticText::builder(&dialog)
        .with_label("Pi&nned on this computer")
        .build();
    sizer.add(
        &pin_here_label,
        0,
        SizerFlag::Left | SizerFlag::Right | SizerFlag::Top,
        gap,
    );
    let pin_here = Choice::builder(&dialog)
        .with_choices(vec![
            "Same as your account".into(),
            "Pinned here".into(),
            "Not pinned here".into(),
        ])
        .with_selection(Some(match local_pinned {
            None => 0,
            Some(true) => 1,
            Some(false) => 2,
        }))
        .build();
    sizer.add(&pin_here, 0, SizerFlag::Expand | SizerFlag::All, gap);
    let mute = CheckBox::builder(&dialog)
        .with_label(&format!(
            "&Mute notifications: {its} messages and nudges make no sound and are not spoken"
        ))
        .build();
    mute.set_value(muted);
    sizer.add(&mute, 0, SizerFlag::All, gap);
    let voice = CheckBox::builder(&dialog)
        .with_label(match &item {
            Item::Contact(_) => "Mute v&oice: heard nowhere, channels included",
            Item::Channel(_) => "Mute v&oice: nobody in it is heard",
        })
        .build();
    voice.set_value(voice_muted);
    sizer.add(&voice, 0, SizerFlag::All, gap);
    // One volume. While volumes are synced, it is the account's, on
    // every device, or this device's own; otherwise this device's.
    let synced = heimdall_core::audio_settings::get().sync_volumes;
    let here = local_volume.is_some() || !synced;
    let shown_volume = local_volume.unwrap_or(if synced { volume } else { 100 });
    let volume_label = StaticText::builder(&dialog)
        .with_label(&format!(
            "&Volume of {voices}, in percent (100 is unchanged)"
        ))
        .build();
    sizer.add(
        &volume_label,
        0,
        SizerFlag::Left | SizerFlag::Right | SizerFlag::Top,
        gap,
    );
    let volume_slider = Slider::builder(&dialog)
        .with_min_value(0)
        .with_max_value(i32::from(heimdall_proto::MAX_VOLUME))
        .with_value(i32::from(shown_volume))
        .build();
    sizer.add(&volume_slider, 0, SizerFlag::Expand | SizerFlag::All, gap);
    let applies = synced.then(|| {
        let label = StaticText::builder(&dialog)
            .with_label("Volume &applies to")
            .build();
        sizer.add(
            &label,
            0,
            SizerFlag::Left | SizerFlag::Right | SizerFlag::Top,
            gap,
        );
        let choice = Choice::builder(&dialog)
            .with_choices(vec![
                "All your devices".to_string(),
                "This device only".to_string(),
            ])
            .with_selection(Some(u32::from(here)))
            .build();
        sizer.add(&choice, 0, SizerFlag::Expand | SizerFlag::All, gap);
        choice
    });
    let label = StaticText::builder(&dialog)
        .with_label(&format!("&Read {its} messages aloud"))
        .build();
    sizer.add(
        &label,
        0,
        SizerFlag::Left | SizerFlag::Right | SizerFlag::Top,
        gap,
    );
    let follow = format!(
        "Use app setting (now {})",
        if global {
            "read aloud"
        } else {
            "not read aloud"
        }
    );
    let read = Choice::builder(&dialog)
        .with_choices(vec![
            follow,
            "Always read aloud".into(),
            "Never read aloud".into(),
        ])
        .with_selection(Some(match read_aloud {
            None => 0,
            Some(true) => 1,
            Some(false) => 2,
        }))
        .build();
    sizer.add(&read, 0, SizerFlag::Expand | SizerFlag::All, gap);
    let row = BoxSizer::builder(Orientation::Horizontal).build();
    let ok = Button::builder(&dialog)
        .with_id(ID_OK)
        .with_label("OK")
        .build();
    let cancel = Button::builder(&dialog)
        .with_id(ID_CANCEL)
        .with_label("Cancel")
        .build();
    row.add(&ok, 0, SizerFlag::All, gap / 2);
    row.add(&cancel, 0, SizerFlag::All, gap / 2);
    sizer.add_sizer(&row, 0, SizerFlag::AlignRight | SizerFlag::All, gap / 2);
    ok.set_default();
    dialog.set_sizer_and_fit(sizer, true);
    dialog.centre();
    pin.set_focus();
    if dialog.show_modal() == ID_OK {
        let a = app.borrow();
        if pin.get_value() != pinned {
            a.send(Command::SetPinned(target.clone(), pin.get_value()));
        }
        let pin_wanted = match pin_here.get_selection() {
            Some(1) => Some(true),
            Some(2) => Some(false),
            _ => None,
        };
        if pin_wanted != local_pinned {
            a.send(Command::SetLocalPinned(target.clone(), pin_wanted));
        }
        if mute.get_value() != muted {
            a.send(Command::SetMuted(target.clone(), mute.get_value()));
        }
        if voice.get_value() != voice_muted {
            a.send(Command::SetVoiceMuted(target.clone(), voice.get_value()));
        }
        let wanted = match read.get_selection() {
            Some(1) => Some(true),
            Some(2) => Some(false),
            _ => None,
        };
        if wanted != read_aloud {
            a.send(Command::SetReadAloud(target.clone(), wanted));
        }
        let chosen = u16::try_from(volume_slider.value().max(0)).unwrap_or(100);
        let everywhere = applies.is_some_and(|c| c.get_selection() == Some(0));
        if everywhere {
            if chosen != volume {
                a.send(Command::SetVolume(target.clone(), chosen));
            }
            if local_volume.is_some() {
                a.send(Command::SetLocalVolume(target, None));
            }
        } else if local_volume != Some(chosen) && (synced || chosen != shown_volume) {
            a.send(Command::SetLocalVolume(target, Some(chosen)));
        }
    }
    dialog.destroy();
}

/// Who can hear a conversation: a list to read at leisure.
pub(crate) fn audience_dialog(
    app: &Shared,
    conversation: Target,
    hearers: Vec<Hearer>,
    online: u32,
    strangers: Vec<String>,
) {
    let frame = app.borrow().w.frame;
    let name = engine::target_name(&conversation).to_string();
    let dialog = Dialog::builder(&frame, &format!("Who can hear {name}")).build();
    let gap = dialog.from_dip_int(GAP);
    let sizer = BoxSizer::builder(Orientation::Vertical).build();
    let summary = format!(
        "{}. Counted from the conversation's encryption on this computer: everyone listed gets the keys to what is said there, online or not.",
        heimdall_core::engine::describe_audience(hearers.len() as u32, online)
    );
    let text = StaticText::builder(&dialog).with_label(&summary).build();
    text.wrap(dialog.from_dip_int(PAGE_WIDTH));
    sizer.add(&text, 0, SizerFlag::Expand | SizerFlag::All, gap);
    if !strangers.is_empty() {
        let warn = StaticText::builder(&dialog)
            .with_label(&format!(
                "Besides you and {name}, this conversation has {}. Nothing is sent or played until they are removed.",
                strangers.join(", ")
            ))
            .build();
        warn.wrap(dialog.from_dip_int(PAGE_WIDTH));
        sizer.add(&warn, 0, SizerFlag::Expand | SizerFlag::All, gap);
    }
    let label = StaticText::builder(&dialog)
        .with_label("&People who can hear")
        .build();
    sizer.add(
        &label,
        0,
        SizerFlag::Left | SizerFlag::Right | SizerFlag::Top,
        gap,
    );
    let mut rows: Vec<String> = hearers
        .iter()
        .map(|h| engine::printable(&h.line()))
        .collect();
    if rows.is_empty() {
        rows.push("Nobody else.".into());
    }
    let list = ListBox::builder(&dialog)
        .with_choices(rows)
        .with_size(dialog.from_dip(Size::new(PAGE_WIDTH, 200)))
        .build();
    list.set_selection(0, true);
    sizer.add(&list, 1, SizerFlag::Expand | SizerFlag::All, gap);
    let close = Button::builder(&dialog)
        .with_id(ID_CANCEL)
        .with_label("Close")
        .build();
    sizer.add(&close, 0, SizerFlag::AlignRight | SizerFlag::All, gap);
    dialog.set_sizer_and_fit(sizer, true);
    dialog.centre();
    list.set_focus();
    dialog.show_modal();
    dialog.destroy();
}

/// Something to stop for: a message box, read by the screen reader.
pub(crate) fn warning_box(app: &Shared, text: &str) {
    let frame = app.borrow().w.frame;
    app.borrow()
        .w
        .activity
        .append_text(&format!("Warning: {text}\n"));
    MessageDialog::builder(&frame, text, "Heimdall: warning")
        .with_style(MessageDialogStyle::OK | MessageDialogStyle::IconWarning)
        .build()
        .show_modal();
}

impl App {
    /// Whether a live message in `conversation` is read out: its own
    /// switch if it has one, else the app's; never when muted.
    pub(crate) fn reads_aloud(&self, conversation: &Target) -> bool {
        let found = self
            .items
            .iter()
            .flatten()
            .find(|i| &i.target() == conversation);
        let (muted, own) = match found {
            Some(Item::Channel(c)) => (c.muted, c.read_aloud),
            Some(Item::Contact(c)) => (c.muted, c.read_aloud),
            None => (false, None),
        };
        !muted && own.unwrap_or(self.read_messages)
    }
}
