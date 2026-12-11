//! The Account and Settings dialogs, laid out as a screen reader user
//! expects: a tab for each category, then OK, Cancel and Apply. Account
//! holds what goes to every device of the account through its sealed
//! vault; Settings holds this computer's.
//!
//! Also the smaller dialogs about people: who can hear a conversation, a
//! conversation's own mute and read-aloud switches, and warnings.

use heimdall_core::engine::{self, Command, Hearer};
use heimdall_core::history::Limits;
use heimdall_core::logs;
use heimdall_proto::{Availability, MAX_DISPLAY_NAME, MAX_STATUS_MESSAGE, Status, Target};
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
    let (frame, logged_in, name, status, auto_join, web) = {
        let a = app.borrow();
        (
            a.w.frame,
            a.logged_in(),
            a.display_name.clone(),
            a.status.clone(),
            a.auto_join,
            a.web,
        )
    };
    if !logged_in {
        app.borrow_mut().say("Log in first.");
        return;
    }
    let paged = Paged::new(
        &frame,
        "Account",
        &["Profile", "Invitations", "Security", "Keys and devices"],
    );
    paged.text(
        0,
        "Your display name and status message are sealed with your profile key, which only your contacts and the members of your conversations have: the server sees only your address.",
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
        "&Join invitations from verified contacts at once",
        auto_join,
    );
    paged.text(
        1,
        "Otherwise every invitation waits in Conversations, Invitations, for you to join or decline it.",
    );
    paged.command(1, "Invitations &waiting...", app, crate::ID_INVITATIONS);
    paged.command(
        1,
        "&Invite someone to this server...",
        app,
        crate::ID_SERVER_INVITE,
    );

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
    paged.command(3, "Make a new &recovery key...", app, crate::ID_RECOVERY);
    paged.command(
        3,
        "C&hange keys and unlink other devices...",
        app,
        crate::ID_CHANGE_KEYS,
    );
    paged.command(3, "&Start over with new keys...", app, crate::ID_START_OVER);

    let app = app.clone();
    paged.run(move || {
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
            "Speech",
            "Sounds",
            "History",
            "Scripting",
            "Diagnostics",
            #[cfg(any(windows, target_os = "linux"))]
            "Window",
        ],
    );
    paged.command(0, "&Talk key...", app, crate::ID_TALK_KEY);
    let modes = [
        "Hold it to talk; tap it twice quickly to keep talking until the next press",
        "Press it to start talking, and again to stop",
    ];
    let mode = paged.choice(
        0,
        "&When the talk key is pressed",
        &modes,
        usize::from(talk_mode == crate::talk_key::Mode::Toggle),
    );
    paged.text(
        0,
        &match global {
            Some(name) => format!("Global talk key: {name}. It talks from any app, with Heimdall in the background too."),
            None => "No global talk key: the talk key works only in Heimdall's window.".to_string(),
        },
    );
    paged.command(0, "&Global talk key...", app, crate::ID_GLOBAL_KEY);
    let listeners = paged.check(
        0,
        "Say &who can hear when I talk, as in To Testers, 4 can hear",
        say_listeners,
    );

    let speak = paged.check(
        1,
        "&Speak announcements through the screen reader (Ctrl+Shift+S)",
        speak,
    );
    let read = paged.check(1, "&Read messages out as they come", read);
    paged.text(
        1,
        "A conversation can have its own: select it, then Conversations, Mute and read aloud.",
    );

    paged.command(2, "S&ounds...", app, crate::ID_SOUNDS);

    paged.text(
        3,
        "How much this computer keeps of your conversations. Older items go first when a limit is reached.",
    );
    let texts = paged.number(
        3,
        "Most &messages per conversation",
        limits.texts,
        1_000_000,
    );
    let turns = paged.number(
        3,
        "Most voice &turns per conversation",
        limits.turns,
        100_000,
    );
    let megabytes = paged.number(
        3,
        "Most &space in all, in megabytes",
        (limits.total_bytes >> 20) as u32,
        100_000,
    );
    paged.command(3, "C&lear all history...", app, crate::ID_CLEAR_ALL_HISTORY);

    let scripting = paged.check(
        4,
        "&Let scripts and other programs control Heimdall",
        control_socket,
    );
    paged.text(
        4,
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
    let level = paged.choice(5, "Diagnostic &log", &level_names, level_at);
    paged.text(
        5,
        "The log stays on this computer. A detailed log names your conversations, so share it only with someone you trust. Everything is for hunting one bug: it logs every step, grows fast, and goes back to Normal when Heimdall next starts. To send the logs with a bug report, use Help, Save a diagnostic report.",
    );
    paged.command(5, "Open the log &folder", app, crate::ID_LOG_FOLDER);

    #[cfg(any(windows, target_os = "linux"))]
    let tray_checks = {
        paged.text(
            6,
            "Heimdall can keep running in the notification area, beside the clock, with its window hidden. Starting Heimdall again, or choosing its icon there, brings the window back; File, Quit closes it.",
        );
        (
            paged.check(
                6,
                "&Closing the window (Alt+F4) puts Heimdall in the notification area",
                tray.close,
            ),
            paged.check(
                6,
                "&Minimising puts Heimdall in the notification area",
                tray.minimize,
            ),
            paged.check(
                6,
                "&Start in the notification area when the login is saved",
                tray.start,
            ),
        )
    };
    #[cfg(not(any(windows, target_os = "linux")))]
    let _ = tray;
    let app = app.clone();
    paged.run(move || {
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

/// Conversations, Mute and read aloud: the selected conversation's own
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
    let (muted, read_aloud, volume) = match &item {
        Item::Channel(c) => (c.muted, c.read_aloud, c.volume.unwrap_or(100)),
        Item::Contact(c) => (c.muted, c.read_aloud, c.volume.unwrap_or(100)),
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
    let dialog = Dialog::builder(&frame, &format!("{name}: mute, volume and read aloud")).build();
    let gap = dialog.from_dip_int(GAP);
    let sizer = BoxSizer::builder(Orientation::Vertical).build();
    let mute = CheckBox::builder(&dialog)
        .with_label(&format!(
            "&Mute: {its} messages and nudges make no sound and are not spoken"
        ))
        .build();
    mute.set_value(muted);
    sizer.add(&mute, 0, SizerFlag::All, gap);
    let volume_label = StaticText::builder(&dialog)
        .with_label(&format!("&Volume of {voices}"))
        .build();
    sizer.add(
        &volume_label,
        0,
        SizerFlag::Left | SizerFlag::Right | SizerFlag::Top,
        gap,
    );
    // Steps of 10%, and the volume set now if it is between them.
    let mut levels: Vec<u16> = (0..=heimdall_proto::MAX_VOLUME).step_by(10).collect();
    if !levels.contains(&volume) {
        levels.push(volume);
        levels.sort_unstable();
    }
    let level_names: Vec<String> = levels
        .iter()
        .map(|v| {
            if *v == 100 {
                "100% (as it comes)".to_string()
            } else {
                format!("{v}%")
            }
        })
        .collect();
    let volume_choice = Choice::builder(&dialog)
        .with_choices(level_names)
        .with_selection(levels.iter().position(|v| *v == volume).map(|n| n as u32))
        .build();
    sizer.add(&volume_choice, 0, SizerFlag::Expand | SizerFlag::All, gap);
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
        "As in Settings (now {})",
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
    mute.set_focus();
    if dialog.show_modal() == ID_OK {
        let a = app.borrow();
        if mute.get_value() != muted {
            a.send(Command::SetMuted(target.clone(), mute.get_value()));
        }
        let wanted = match read.get_selection() {
            Some(1) => Some(true),
            Some(2) => Some(false),
            _ => None,
        };
        if wanted != read_aloud {
            a.send(Command::SetReadAloud(target.clone(), wanted));
        }
        if let Some(chosen) = volume_choice
            .get_selection()
            .and_then(|n| levels.get(n as usize))
            && *chosen != volume
        {
            a.send(Command::SetVolume(target, *chosen));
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
                "Besides you and {name}, this conversation has {}. Nothing is sent or played until they are taken out.",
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
