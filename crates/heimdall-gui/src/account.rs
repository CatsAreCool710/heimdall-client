//! Account dialogs: creating an account, logging in through the browser
//! (in the browser here, or approved on another device with a code),
//! changing the password, second factors (authenticator app, backup codes,
//! passkeys), the devices that stay logged in, and server invitations. Also what to do with a `heimdall://` link, pasted or
//! opened by the system.
//!
//! The dialogs are made like the rest of the app: each label just before
//! its control, so screen readers pair them and Tab follows reading order.
//! What a button does is said aloud, even with spoken announcements off,
//! as it answers a key press. The checks behind them are small functions
//! with tests at the end.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use heimdall_core::engine::{self, Command, Hidden, Login, LoginLink, Secret};
use heimdall_core::links::{self, HeimdallLink};
use heimdall_core::oauth::{self, BrowserLogin, DeviceLogin};
use heimdall_proto::{
    ChannelLink, ClientMessage, DeviceInfo, InviteInfo, InviteLink, InviteRequest, SecurityEvent,
    SecurityRequest, SecurityStatus,
};
use wxdragon::prelude::*;

use crate::{APP, App, Shared, confirm, with_app};

/// The width of a dialog's text, in device-independent pixels.
const TEXT_WIDTH: i32 = 400;

/// Runs `f` with the app on the UI thread, soon: from another thread, or
/// from an event handler that must not show a dialog itself.
pub(crate) fn soon(f: impl FnOnce(&Shared) + Send + 'static) {
    wxdragon::app::call_after(Box::new(move || {
        if let Some(app) = APP.with(|a| a.borrow().upgrade()) {
            f(&app);
        }
    }));
    wxdragon::app::wake_up_idle();
}

/// Whether text typed or pasted into a field looks like a Heimdall link,
/// to be taken out of the field and acted on: any link Heimdall knows, and
/// any login link or invitation, even a broken one, as those are secrets.
pub(crate) fn pasted_link(text: &str) -> bool {
    links::parse_link(text).is_some() || links::holds_secret_link(text)
}

/// Says `text` in answer to what the user just did, even with spoken
/// announcements off; `moved` when the focus was just moved, so the screen
/// reader announcing it does not cut it off.
pub(crate) fn tell(app: &Shared, text: impl Into<String>, moved: bool) {
    let text = text.into();
    with_app(app, move |a| a.answer(&text, moved));
}

// ---------------------------------------------------------------------
// Checks, without windows.

/// The fields of the create-account dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SignupField {
    Address,
    Password,
    Again,
    Invite,
}

/// What was typed into the create-account dialog.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SignupForm {
    pub address: String,
    pub password: String,
    pub again: String,
    /// An invitation code or link, as typed or pasted.
    pub invite: String,
    pub note: String,
    pub server: String,
    /// The domain an invitation link was for: a name alone gets it.
    pub domain: Option<String>,
}

/// What a checked sign-up sends.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Signup {
    pub address: String,
    pub invite: Option<String>,
}

/// An address on `domain`: the name typed, with any other domain
/// replaced. Empty while no name is typed.
pub(crate) fn address_on(typed: &str, domain: &str) -> String {
    let name = typed.trim().split('@').next().unwrap_or_default().trim();
    if name.is_empty() {
        String::new()
    } else {
        format!("{name}@{}", domain.trim())
    }
}

/// Why a new password will not do, before asking the server: none typed,
/// or the two typings differ.
pub(crate) fn new_password_problem(new: &str, again: &str) -> Option<(bool, &'static str)> {
    if new.is_empty() {
        Some((false, "Type a password."))
    } else if heimdall_core::check_new_password(new).is_err() {
        Some((
            false,
            "A password needs 8 to 256 characters. A long phrase works best.",
        ))
    } else if new != again {
        Some((true, "The passwords do not match. Type the password again."))
    } else {
        None
    }
}

/// Checks the create-account form before anything is sent: a whole
/// address (a name alone with an invitation link), a password typed the
/// same twice, and an invitation that is a code or link if there is one.
pub(crate) fn check_signup(form: &SignupForm) -> Result<Signup, (SignupField, &'static str)> {
    let address = match &form.domain {
        Some(domain) if !form.address.contains('@') => address_on(&form.address, domain),
        _ => form.address.trim().to_string(),
    };
    if !heimdall_core::commands::is_address(address.trim()) {
        return Err((
            SignupField::Address,
            "Type the address you want, such as kim@example.org.",
        ));
    }
    if let Some((again, why)) = new_password_problem(&form.password, &form.again) {
        let field = if again {
            SignupField::Again
        } else {
            SignupField::Password
        };
        return Err((field, why));
    }
    let invite = form.invite.trim();
    let invite = if invite.is_empty() {
        None
    } else {
        match links::invite_code(invite) {
            Some((code, _)) => Some(code),
            None => {
                return Err((
                    SignupField::Invite,
                    "That is not an invite code. Paste the whole code or link you were given, or leave it empty.",
                ));
            }
        }
    };
    Ok(Signup { address, invite })
}

/// The field a server's reason for turning a sign-up down is about, to
/// put the focus there. The server says it in words only.
pub(crate) fn signup_field(reason: &str) -> SignupField {
    let r = reason.to_lowercase();
    if r.contains("password") {
        SignupField::Password
    } else if r.contains("invit") || r.contains("sign-ups are closed") {
        SignupField::Invite
    } else {
        SignupField::Address
    }
}

/// How many people and days an invitation is for: `None` for the
/// server's choice.
type Counts = (Option<u32>, Option<u32>);

/// How many people and days a new invitation is for, as typed: empty for
/// the server's choice.
pub(crate) fn invite_counts(people: &str, days: &str) -> Result<Counts, (bool, &'static str)> {
    let number = |text: &str| {
        let text = text.trim();
        if text.is_empty() {
            Ok(None)
        } else {
            text.parse::<u32>()
                .ok()
                .filter(|n| *n > 0)
                .map(Some)
                .ok_or(())
        }
    };
    let people = number(people).map_err(|()| {
        (
            false,
            "How many people is a number, such as 5, or empty for one.",
        )
    })?;
    let days = number(days).map_err(|()| {
        (
            true,
            "How many days is a number, such as 30, or empty for the server's default.",
        )
    })?;
    Ok((people, days))
}

/// What to say of an invitation just made: everything but its code and
/// link, which are in their own boxes.
pub(crate) fn invite_made_text(invite: &InviteInfo) -> String {
    let people = if invite.uses_left == 1 {
        "one person".to_string()
    } else {
        format!("{} people", invite.uses_left)
    };
    format!(
        "Created invite {}: {people} can sign up until {}. Give them the link, or the code with this server's address. They are in the boxes below, and are shown only now.",
        invite.id,
        heimdall_core::history::when(invite.expires_at)
    )
}

/// What a browser login that could not start says.
pub(crate) fn browser_problem(error: &str) -> String {
    if error.contains(oauth::NO_WEB_LOGIN) {
        format!("{}.", oauth::NO_WEB_LOGIN)
    } else {
        format!("Could not log in through the browser: {error}.")
    }
}

/// Whether a device in the list may be forgotten from here: not this one,
/// which Log out is for.
pub(crate) fn forgettable(device: Option<&DeviceInfo>) -> bool {
    device.is_some_and(|d| !d.this_device)
}

/// Where in `rows` the item with id `id` is, else the first.
fn index_of<T>(rows: &[T], id: Option<i64>, id_of: impl Fn(&T) -> i64) -> Option<u32> {
    if rows.is_empty() {
        return None;
    }
    let found = id.and_then(|id| rows.iter().position(|r| id_of(r) == id));
    Some(found.unwrap_or(0) as u32)
}

// ---------------------------------------------------------------------
// Building dialogs.

/// A wrapped line of text in a dialog.
pub(crate) fn text(dialog: &Dialog, sizer: &BoxSizer, label: &str) -> StaticText {
    let border = dialog.from_dip_int(crate::GAP);
    let text = StaticText::builder(dialog).with_label(label).build();
    text.wrap(dialog.from_dip_int(TEXT_WIDTH));
    sizer.add(&text, 0, SizerFlag::Expand | SizerFlag::All, border);
    text
}

/// A label and then its text box, so screen readers pair them.
pub(crate) fn field(
    dialog: &Dialog,
    sizer: &BoxSizer,
    label: &str,
    style: TextCtrlStyle,
) -> TextCtrl {
    let border = dialog.from_dip_int(crate::GAP);
    let text = StaticText::builder(dialog).with_label(label).build();
    sizer.add(
        &text,
        0,
        SizerFlag::Left | SizerFlag::Right | SizerFlag::Top,
        border,
    );
    let control = TextCtrl::builder(dialog)
        .with_style(style)
        .with_size(dialog.from_dip(Size::new(TEXT_WIDTH, -1)))
        .build();
    sizer.add(&control, 0, SizerFlag::Expand | SizerFlag::All, border);
    control
}

/// A button in a row of them.
pub(crate) fn button(dialog: &Dialog, row: &BoxSizer, label: &str) -> Button {
    let b = Button::builder(dialog).with_label(label).build();
    row.add(&b, 0, SizerFlag::All, dialog.from_dip_int(crate::GAP) / 2);
    b
}

/// A row of buttons, added to `sizer`.
pub(crate) fn button_row(dialog: &Dialog, sizer: &BoxSizer) -> BoxSizer {
    let row = BoxSizer::builder(Orientation::Horizontal).build();
    sizer.add_sizer(&row, 0, SizerFlag::All, dialog.from_dip_int(crate::GAP) / 2);
    row
}

/// The dialog's Cancel or Close button: Escape presses it too.
pub(crate) fn cancel_button(dialog: &Dialog, row: &BoxSizer, label: &str) -> Button {
    let b = Button::builder(dialog)
        .with_id(ID_CANCEL)
        .with_label(label)
        .build();
    row.add(&b, 0, SizerFlag::All, dialog.from_dip_int(crate::GAP) / 2);
    b
}

/// A read-only box with text to copy, and its Copy button.
fn copy_field(dialog: &Dialog, sizer: &BoxSizer, label: &str, copy: &str) -> (TextCtrl, Button) {
    let boxed = field(dialog, sizer, label, TextCtrlStyle::ReadOnly);
    let row = button_row(dialog, sizer);
    let copy = button(dialog, &row, copy);
    (boxed, copy)
}

/// Copies a read-only box's text, and says so.
fn copy_on_click(app: &Shared, from: TextCtrl, copy: Button, what: &'static str) {
    let app = app.clone();
    copy.on_click(move |_| {
        let text = from.get_value();
        if text.is_empty() {
            tell(&app, "There is nothing to copy yet.", false);
        } else if Clipboard::get().set_text(&text) {
            tell(&app, format!("Copied the {what}."), false);
        } else {
            tell(&app, "Could not copy to the clipboard.", false);
        }
    });
}

pub(crate) fn finish(dialog: &Dialog, sizer: BoxSizer) {
    dialog.set_sizer_and_fit(sizer, true);
    dialog.centre();
}

// ---------------------------------------------------------------------
// Links.

/// Opens a Heimdall link: pasted (`from_system` false), or opened by the
/// system, such as from a web page or a mail. A login link logs in once the
/// user says yes; an invitation opens Create an account; a channel link
/// adds the channel, now or once logged in. The link itself is never shown
/// or logged.
pub(crate) fn open_link(app: &Shared, text: &str, from_system: bool) {
    let Some(link) = links::parse_link(text) else {
        let why = if links::holds_secret_link(text) {
            "That Heimdall link is incomplete or not supported by this version, so it was ignored."
        } else {
            "That is not a Heimdall link, so it was ignored."
        };
        app.borrow_mut().say(why);
        return;
    };
    match link {
        HeimdallLink::Login(link) => crate::confirm_login_link(app, link),
        HeimdallLink::Invite(invite) => invite_link(app, invite),
        HeimdallLink::Channel(channel) => channel_link(app, &channel, from_system),
    }
}

/// A server invitation: it is for making an account. While logged in,
/// says so and offers to log out to make one.
fn invite_link(app: &Shared, invite: InviteLink) {
    let (frame, logged_in, address) = {
        let a = app.borrow();
        (a.w.frame, a.logged_in(), a.address.clone())
    };
    if logged_in {
        let question = format!(
            "This is an invite to sign up on {}: it creates a new account, and is not needed for {address}.\n\n\
Log out of {address} and create a new account with it? This computer keeps its saved login as {address}.",
            invite.domain
        );
        if !confirm(&frame, &question, "Invite") {
            app.borrow_mut().say(&format!(
                "Did not use the invite to sign up on {}. To pass it on, give the link to the person it is for.",
                invite.domain
            ));
            return;
        }
        app.borrow_mut().reset_session();
    }
    let form = SignupForm {
        invite: invite.code.clone(),
        server: invite.server.clone().unwrap_or_default(),
        domain: Some(invite.domain.clone()),
        ..SignupForm::default()
    };
    let opened = format!(
        "An invite to sign up on {}. Type the name you want, and a password.",
        invite.domain
    );
    signup_dialog(app, form, Some((SignupField::Address, opened)));
}

/// A channel link: joined at once if pasted while logged in, after asking
/// if the system opened it, or saved until logged in.
fn channel_link(app: &Shared, channel: &ChannelLink, from_system: bool) {
    let what = HeimdallLink::Channel(channel.clone()).describe();
    let (frame, logged_in) = {
        let a = app.borrow();
        (a.w.frame, a.logged_in())
    };
    if !logged_in {
        let mut a = app.borrow_mut();
        a.pending_link = Some(channel.to_string());
        a.status_line(&format!(
            "Got {what}. You will join the channel once you are logged in."
        ));
        return;
    }
    // Any web page can open a link: ask before joining from one.
    if from_system
        && !confirm(
            &frame,
            &format!("Join {}? From {what}.", channel.name),
            "Channel link",
        )
    {
        app.borrow_mut().say("Did not join the channel.");
        return;
    }
    app.borrow().send(Command::JoinLink(channel.to_string()));
}

/// File, Paste a link: opens the Heimdall link on the clipboard.
pub(crate) fn paste_link(app: &Shared) {
    let text = Clipboard::get().get_text().unwrap_or_default();
    if text.trim().is_empty() {
        app.borrow_mut()
            .say("The clipboard has no text. Copy a Heimdall link first.");
        return;
    }
    if !pasted_link(&text) {
        app.borrow_mut()
            .say("The clipboard has no Heimdall link. Copy one first.");
        return;
    }
    open_link(app, &text, false);
}

// ---------------------------------------------------------------------
// Creating an account.

/// Ask for a new account: address, password twice, an invitation and a
/// note for the admins, all optional but the first two. `problem` is a
/// field to start in and what to say: why the server turned it down, or
/// what the dialog was opened with.
pub(crate) fn signup_dialog(
    app: &Shared,
    form: SignupForm,
    problem: Option<(SignupField, String)>,
) {
    let frame = app.borrow().w.frame;
    let dialog = Dialog::builder(&frame, "Create an account").build();
    let sizer = BoxSizer::builder(Orientation::Vertical).build();
    text(
        &dialog,
        &sizer,
        "Create a new account on a Heimdall server. Some servers let anyone sign up, some have an admin approve each new account, and some need an invite.",
    );
    let address = field(
        &dialog,
        &sizer,
        "&Address you want, like kim@example.org",
        TextCtrlStyle::empty(),
    );
    let password = field(&dialog, &sizer, "&Password", TextCtrlStyle::Password);
    let again = field(
        &dialog,
        &sizer,
        "Confirm pass&word",
        TextCtrlStyle::Password,
    );
    let invite = field(
        &dialog,
        &sizer,
        "&Invite code or link (optional)",
        TextCtrlStyle::empty(),
    );
    let note = field(
        &dialog,
        &sizer,
        "&Note to the admins (if sign-ups need approval)",
        TextCtrlStyle::empty(),
    );
    let server = field(
        &dialog,
        &sizer,
        "&Server, only if it cannot be found from your address",
        TextCtrlStyle::empty(),
    );
    let status = text(&dialog, &sizer, "");
    let row = button_row(&dialog, &sizer);
    let create = button(&dialog, &row, "&Create account");
    create.set_default();
    cancel_button(&dialog, &row, "Cancel");
    finish(&dialog, sizer);

    address.change_value(&form.address);
    password.change_value(&form.password);
    again.change_value(&form.again);
    invite.change_value(&form.invite);
    note.change_value(&form.note);
    server.change_value(&form.server);
    let domain = Rc::new(RefCell::new(form.domain.clone()));
    // A login link pasted here is acted on once the dialog is closed.
    let login: Rc<RefCell<Option<LoginLink>>> = Rc::new(RefCell::new(None));

    let control = move |f: SignupField| match f {
        SignupField::Address => address,
        SignupField::Password => password,
        SignupField::Again => again,
        SignupField::Invite => invite,
    };
    let show_problem = {
        let app = app.clone();
        move |f: SignupField, why: &str| {
            status.set_label(why);
            status.wrap(dialog.from_dip_int(TEXT_WIDTH));
            dialog.fit();
            control(f).set_focus();
            tell(&app, why, true);
        }
    };

    // A link pasted into the address or invitation box: an invitation
    // fills in the code, the server and the domain; a login link logs in
    // instead, after asking; a channel link is kept for after logging in.
    let on_paste = {
        let app = app.clone();
        let domain = domain.clone();
        let login = login.clone();
        move |from: TextCtrl| {
            let pasted = from.get_value();
            if !pasted_link(&pasted) {
                return;
            }
            from.change_value("");
            match links::parse_link(&pasted) {
                Some(HeimdallLink::Invite(link)) => {
                    invite.change_value(&link.code);
                    server.change_value(link.server.as_deref().unwrap_or_default());
                    let typed = address.get_value();
                    if typed.contains('@') {
                        address.change_value(&address_on(&typed, &link.domain));
                    }
                    *domain.borrow_mut() = Some(link.domain.clone());
                    address.set_focus();
                    tell(
                        &app,
                        format!(
                            "Filled in the invite to sign up on {}. Type the name you want; the address ends in @{}.",
                            link.domain, link.domain
                        ),
                        true,
                    );
                }
                Some(HeimdallLink::Login(link)) => {
                    *login.borrow_mut() = Some(link);
                    dialog.end_modal(ID_CANCEL);
                }
                Some(HeimdallLink::Channel(channel)) => {
                    let what = HeimdallLink::Channel(channel.clone()).describe();
                    with_app(&app, move |a| a.pending_link = Some(channel.to_string()));
                    tell(
                        &app,
                        format!("Got {what}. You will join the channel once you are logged in."),
                        false,
                    );
                }
                None => tell(
                    &app,
                    "That Heimdall link is incomplete or not supported by this version, so it was removed.",
                    false,
                ),
            }
        }
    };
    {
        let on_paste = on_paste.clone();
        address.on_text_changed(move |_| on_paste(address));
    }
    invite.on_text_changed(move |_| on_paste(invite));

    let read = {
        move || SignupForm {
            address: address.get_value(),
            password: password.get_value(),
            again: again.get_value(),
            invite: invite.get_value(),
            note: note.get_value(),
            server: server.get_value().trim().to_string(),
            domain: domain.borrow().clone(),
        }
    };
    let checked: Rc<RefCell<Option<(SignupForm, Signup)>>> = Rc::new(RefCell::new(None));
    {
        let checked = checked.clone();
        create.on_click(move |_| {
            let form = read();
            match check_signup(&form) {
                Ok(signup) => {
                    *checked.borrow_mut() = Some((form, signup));
                    dialog.end_modal(ID_OK);
                }
                Err((field, why)) => show_problem(field, why),
            }
        });
    }

    match &problem {
        Some((f, why)) => {
            status.set_label(why);
            status.wrap(dialog.from_dip_int(TEXT_WIDTH));
            dialog.fit();
            control(*f).set_focus();
            let why = why.clone();
            // Said after the dialog opens, which the screen reader
            // announces first.
            with_app(app, move |a| a.answer(&why, true));
        }
        None => address.set_focus(),
    }
    dialog.show_modal();
    dialog.destroy();

    if let Some(link) = login.borrow_mut().take() {
        crate::confirm_login_link(app, link);
        return;
    }
    if let Some((form, signup)) = checked.borrow_mut().take() {
        app.borrow_mut().signup(form, signup);
    }
}

/// After the server turned a sign-up down: the dialog again, as it was,
/// with the reason and the focus on the field it is about.
pub(crate) fn signup_again(app: &Shared) {
    let Some((mut form, reason)) = app.borrow_mut().signup_failed.take() else {
        return;
    };
    let field = signup_field(&reason);
    if field == SignupField::Password {
        form.password.clear();
        form.again.clear();
    }
    signup_dialog(app, form, Some((field, reason)));
}

impl App {
    /// Starts the session that makes the account, then logs in to it.
    pub(crate) fn signup(&mut self, form: SignupForm, signup: Signup) {
        let remember = self.w.remember.is_checked();
        self.config.write_string("server", &form.server);
        self.config.write_bool("remember", remember);
        self.config.flush(false);
        self.w.username.set_value(&signup.address);
        self.w.server.set_value(&form.server);
        self.tokens = links::Tokens::default();
        self.link_login = false;
        let secret = Secret::Signup {
            password: form.password.clone().into(),
            invite: signup.invite,
            note: form.note.trim().to_string(),
        };
        self.signup = Some(form.clone());
        self.say(&format!("Creating the account {}...", signup.address));
        self.start(Login {
            server: form.server,
            username: signup.address,
            secret,
            remember_as: remember.then(links::device_label),
            key_store: None,
            keep_trying: false,
        });
    }
}

// ---------------------------------------------------------------------
// Logging in through the browser.

/// What a browser login waits on: one at a time, on the UI thread.
struct Waiting {
    /// Which try it is, so a late answer to one given up is dropped.
    try_no: u64,
    dialog: Dialog,
    cancel: Arc<AtomicBool>,
}

thread_local! {
    static BROWSER_TRY: Cell<u64> = const { Cell::new(0) };
    static WAITING: RefCell<Option<Waiting>> = const { RefCell::new(None) };
    static BROWSER_RESULT: RefCell<Option<(u64, anyhow::Result<Hidden>)>> =
        const { RefCell::new(None) };
}

/// The login page's Log in with your browser: asks which way (the browser
/// on this computer, or a code to approve on another device), finds the
/// server, and waits for the login to be approved.
pub(crate) fn browser_login(app: &Shared) {
    let (server, address, frame) = {
        let a = app.borrow();
        (
            a.w.server.get_value().trim().to_string(),
            a.w.username.get_value().trim().to_string(),
            a.w.frame,
        )
    };
    {
        let mut a = app.borrow_mut();
        if a.browser_busy {
            a.answer("Already logging in through the browser.", false);
            return;
        }
        if !heimdall_core::commands::is_address(address.trim()) {
            a.w.username.set_focus();
            a.status_line("Type your full address first, such as name@example.org, then choose Log in with your browser.");
            a.speech.focus_moved();
            return;
        }
    }
    let Some(other_device) = choose_browser_way(&frame, &address) else {
        return;
    };
    {
        let mut a = app.borrow_mut();
        a.browser_busy = true;
        a.status_line(&format!("Finding the server for {address}..."));
    }
    let try_no = BROWSER_TRY.with(|t| {
        t.set(t.get() + 1);
        t.get()
    });
    let cancel = Arc::new(AtomicBool::new(false));
    std::thread::spawn(move || {
        let name = links::device_label();
        if other_device {
            match DeviceLogin::start(&server, &address, &name) {
                Ok(login) => {
                    let shown = Shown::Code {
                        url: login.verification_uri.clone(),
                        complete: login.verification_uri_complete.clone(),
                        code: login.user_code.clone(),
                        minutes: login.expires_in.as_secs().div_ceil(60),
                    };
                    let websocket = login.websocket.clone();
                    let waiting = cancel.clone();
                    soon(move |app| {
                        browser_waiting(app, try_no, address, websocket, shown, waiting)
                    });
                    let token = login.finish(&cancel);
                    soon(move |app| browser_answered(app, try_no, token));
                }
                Err(e) => soon(move |app| browser_failed(app, &e)),
            }
        } else {
            match BrowserLogin::start(&server, &address, &name) {
                Ok(login) => {
                    let opened = webbrowser::open(&login.url).is_ok();
                    let shown = Shown::Page {
                        url: login.url.clone(),
                        opened,
                    };
                    let websocket = login.websocket.clone();
                    let waiting = cancel.clone();
                    soon(move |app| {
                        browser_waiting(app, try_no, address, websocket, shown, waiting)
                    });
                    let token = login.finish(&cancel, oauth::BROWSER_WAIT);
                    soon(move |app| browser_answered(app, try_no, token));
                }
                Err(e) => soon(move |app| browser_failed(app, &e)),
            }
        }
    });
}

/// Asks how to log in through the browser: Some(false) in the browser on
/// this computer, Some(true) with a code approved on another device.
fn choose_browser_way(frame: &Frame, address: &str) -> Option<bool> {
    let dialog = Dialog::builder(frame, "Log in with your browser").build();
    let sizer = BoxSizer::builder(Orientation::Vertical).build();
    text(
        &dialog,
        &sizer,
        &format!(
            "Log in as {address} on the server's web page, with your password or a passkey. The browser on this computer then returns you to Heimdall. Or Heimdall shows a short code, to approve on another device, such as your phone."
        ),
    );
    let row = button_row(&dialog, &sizer);
    let here = button(&dialog, &row, "In the &browser on this computer");
    here.set_default();
    let other = button(&dialog, &row, "Show a &code to approve on another device");
    cancel_button(&dialog, &row, "Cancel");
    finish(&dialog, sizer);
    here.on_click(move |_| dialog.end_modal(ID_YES));
    other.on_click(move |_| dialog.end_modal(ID_NO));
    here.set_focus();
    let answer = dialog.show_modal();
    dialog.destroy();
    match answer {
        a if a == ID_YES => Some(false),
        a if a == ID_NO => Some(true),
        _ => None,
    }
}

/// What the waiting dialog shows.
enum Shown {
    /// The login page, opened in the browser here or not.
    Page { url: String, opened: bool },
    /// The page to open elsewhere, and the code to type there.
    Code {
        url: String,
        complete: Option<String>,
        code: String,
        minutes: u64,
    },
}

fn browser_failed(app: &Shared, e: &anyhow::Error) {
    let mut a = app.borrow_mut();
    a.browser_busy = false;
    a.status_line(&browser_problem(&format!("{e:#}")));
}

/// Shows what to do while the login waits, until it is approved (the
/// answer closes the dialog) or given up.
fn browser_waiting(
    app: &Shared,
    try_no: u64,
    address: String,
    websocket: String,
    shown: Shown,
    cancel: Arc<AtomicBool>,
) {
    if BROWSER_TRY.with(Cell::get) != try_no {
        return;
    }
    app.borrow_mut().set_login_status("");
    let frame = app.borrow().w.frame;
    let dialog = Dialog::builder(&frame, "Log in with your browser").build();
    let sizer = BoxSizer::builder(Orientation::Vertical).build();
    match &shown {
        Shown::Page { url, opened } => {
            let first = if *opened {
                "Your browser now shows the server's login page."
            } else {
                "The browser did not open. Copy the login page's address below into a browser on this computer."
            };
            text(
                &dialog,
                &sizer,
                &format!(
                    "{first} Log in there as {address} and allow Heimdall. The browser then returns you here, and Heimdall logs in automatically."
                ),
            );
            let (page, copy) = copy_field(&dialog, &sizer, "Login page &address", "&Copy address");
            page.change_value(url);
            copy_on_click(app, page, copy, "login page's address");
        }
        Shown::Code {
            url,
            complete,
            code,
            minutes,
        } => {
            text(
                &dialog,
                &sizer,
                &format!(
                    "On any device, such as your phone, open the address below. Log in there as {address}, with your password or a passkey, and type the code. Heimdall logs in automatically once it is approved. The code works for {minutes} minutes."
                ),
            );
            let (page, copy) = copy_field(&dialog, &sizer, "&Address to open", "Copy a&ddress");
            page.change_value(url);
            copy_on_click(app, page, copy, "address");
            let (shown_code, copy) = copy_field(&dialog, &sizer, "C&ode to type", "Copy c&ode");
            shown_code.change_value(code);
            copy_on_click(app, shown_code, copy, "code");
            if let Some(complete) = complete {
                let row = button_row(&dialog, &sizer);
                let open = button(&dialog, &row, "Open in the browser &here instead");
                let complete = complete.clone();
                let app = app.clone();
                open.on_click(move |_| {
                    if webbrowser::open(&complete).is_err() {
                        tell(&app, "The browser did not open.", false);
                    }
                });
            }
        }
    }
    let row = button_row(&dialog, &sizer);
    cancel_button(&dialog, &row, "Cancel");
    finish(&dialog, sizer);
    WAITING.with(|w| {
        *w.borrow_mut() = Some(Waiting {
            try_no,
            dialog,
            cancel: cancel.clone(),
        })
    });
    tell(app, "Waiting for the login to be approved.", true);
    let answered = dialog.show_modal() == ID_OK;
    WAITING.with(|w| w.borrow_mut().take());
    dialog.destroy();
    let result = BROWSER_RESULT.with(|r| r.borrow_mut().take());
    match result {
        Some((n, token)) if answered && n == try_no => {
            browser_finished(app, address, websocket, token)
        }
        _ => {
            cancel.store(true, Ordering::Relaxed);
            let mut a = app.borrow_mut();
            a.browser_busy = false;
            a.status_line("Did not log in through the browser.");
        }
    }
}

/// The login was approved, turned down or failed: closes the waiting
/// dialog, which goes on with it.
fn browser_answered(app: &Shared, try_no: u64, token: anyhow::Result<Hidden>) {
    let open = WAITING.with(|w| {
        w.borrow()
            .as_ref()
            .filter(|w| w.try_no == try_no && !w.cancel.load(Ordering::Relaxed))
            .map(|w| w.dialog)
    });
    match open {
        Some(dialog) => {
            BROWSER_RESULT.with(|r| *r.borrow_mut() = Some((try_no, token)));
            dialog.end_modal(ID_OK);
        }
        None => {
            // Given up already, or not shown yet (it failed at once).
            if BROWSER_TRY.with(Cell::get) == try_no
                && let Err(e) = token
                && !e.to_string().contains("cancel")
            {
                browser_failed(app, &e);
            }
        }
    }
}

fn browser_finished(
    app: &Shared,
    address: String,
    websocket: String,
    token: anyhow::Result<Hidden>,
) {
    let (frame, remember) = {
        let mut a = app.borrow_mut();
        a.browser_busy = false;
        if let Err(e) = &token {
            a.status_line(&format!("{e:#}."));
            return;
        }
        if a.engine.is_some() {
            a.say("Already logging in another way, so the browser login was not used.");
            return;
        }
        (a.w.frame, a.w.remember.is_checked())
    };
    let Ok(token) = token else {
        return;
    };
    // Not asked to stay logged in: asked now, once the browser is done.
    let remember = remember
        || confirm(
            &frame,
            "Logged in through the browser. Stay logged in on this computer, so Heimdall logs in by itself next time?",
            "Stay logged in",
        );
    let mut a = app.borrow_mut();
    if a.engine.is_some() {
        a.say("Already logging in another way, so the browser login was not used.");
        return;
    }
    a.w.remember.set_value(remember);
    a.config.write_string("username", &address);
    a.config.write_bool("remember", remember);
    a.config.flush(false);
    a.tokens = links::Tokens::default();
    a.link_login = false;
    a.start(Login {
        server: websocket,
        username: address,
        secret: Secret::Token(token.clone()),
        // Named like any login kept on this computer, so the engine hands
        // the login over to save rather than giving it back on closing.
        remember_as: remember.then(links::device_label),
        key_store: None,
        keep_trying: false,
    });
    // Kept like a device token when staying logged in (a new one from the
    // server replaces it); otherwise given back when the session ends.
    if remember {
        a.tokens.pending = Some(token);
    } else {
        a.browser_temporary = true;
    }
}

// ---------------------------------------------------------------------
// Second factors.

/// Asks for one code: `intro` says what for. None if cancelled.
fn ask_code(app: &Shared, title: &str, intro: &str, label: &str, go: &str) -> Option<String> {
    let frame = app.borrow().w.frame;
    let dialog = Dialog::builder(&frame, title).build();
    let sizer = BoxSizer::builder(Orientation::Vertical).build();
    text(&dialog, &sizer, intro);
    let code = field(&dialog, &sizer, label, TextCtrlStyle::empty());
    let row = button_row(&dialog, &sizer);
    let ok = button(&dialog, &row, go);
    ok.set_default();
    cancel_button(&dialog, &row, "Cancel");
    finish(&dialog, sizer);
    {
        let app = app.clone();
        ok.on_click(move |_| {
            if code.get_value().trim().is_empty() {
                code.set_focus();
                tell(&app, "Type the code first.", true);
            } else {
                dialog.end_modal(ID_OK);
            }
        });
    }
    code.set_focus();
    let typed = (dialog.show_modal() == ID_OK).then(|| code.get_value().trim().to_string());
    dialog.destroy();
    typed
}

/// The password was right and the account asks for a second factor: the
/// code, or giving up the login.
pub(crate) fn second_factor_dialog(app: &Shared, totp: bool, problem: Option<String>) {
    if app.borrow().engine.is_none() {
        return;
    }
    let mut intro = problem.map(|p| format!("{p}\n\n")).unwrap_or_default();
    intro.push_str(if totp {
        "Two-step verification is on. Type the 6-digit code your authenticator app shows now, or one of your backup codes."
    } else {
        "Two-step verification is on. Type one of your backup codes. To use a passkey instead, cancel and choose Log in with your browser."
    });
    let code = ask_code(app, "Two-step verification", &intro, "&Code", "&Log in");
    let a = app.borrow();
    match code {
        Some(code) => a.send(Command::SecondFactor(code.into())),
        None => a.send(Command::Quit),
    }
}

/// The Login security dialog, while it is open.
struct SecurityView {
    summary: TextCtrl,
    passkeys: ListBox,
    remove: Button,
    status: SecurityStatus,
    filled: bool,
}

thread_local! {
    static SECURITY: RefCell<Option<SecurityView>> = const { RefCell::new(None) };
}

/// How the account's second factors read, a line each.
pub(crate) fn describe_security(status: &SecurityStatus) -> String {
    let mut lines = vec![if status.totp {
        "Authenticator app: on.".to_string()
    } else {
        "Authenticator app: off.".to_string()
    }];
    lines.push(match status.passkeys.len() {
        0 => "Passkeys: none. Add one on your account web page.".to_string(),
        1 => "Passkeys: 1.".to_string(),
        n => format!("Passkeys: {n}."),
    });
    if status.second_factor() {
        lines.push(format!("Backup codes left: {}.", status.backup_codes_left));
    } else {
        lines.push("Two-step verification is off: your password alone logs you in.".into());
    }
    lines.join("\n")
}

/// File, Account, Security, Authenticator app, backup codes and
/// passkeys: the authenticator app, backup codes and passkeys, and
/// approving a browser's login with the code its page shows. Passkeys are
/// added on the server's account page, offered only if it has web pages.
pub(crate) fn security_dialog(app: &Shared) {
    let (frame, logged_in, server, web) = {
        let a = app.borrow();
        (a.w.frame, a.logged_in(), a.server_url.clone(), a.web)
    };
    if !logged_in {
        app.borrow_mut().say("Log in first.");
        return;
    }
    let dialog = Dialog::builder(&frame, "Login security").build();
    let sizer = BoxSizer::builder(Orientation::Vertical).build();
    text(
        &dialog,
        &sizer,
        "Two-step verification asks for more than your password when you log in: a code from an authenticator app, or a passkey. Backup codes get you in if you lose them.",
    );
    let border = dialog.from_dip_int(crate::GAP);
    let summary = field(
        &dialog,
        &sizer,
        "&Status",
        TextCtrlStyle::MultiLine | TextCtrlStyle::ReadOnly,
    );
    summary.change_value("Loading...");
    let label = StaticText::builder(&dialog).with_label("&Passkeys").build();
    sizer.add(
        &label,
        0,
        SizerFlag::Left | SizerFlag::Right | SizerFlag::Top,
        border,
    );
    let passkeys = ListBox::builder(&dialog)
        .with_size(dialog.from_dip(Size::new(TEXT_WIDTH, 100)))
        .build();
    sizer.add(&passkeys, 1, SizerFlag::Expand | SizerFlag::All, border);
    let row = button_row(&dialog, &sizer);
    let remove = button(&dialog, &row, "&Remove passkey...");
    remove.enable(false);
    let add = web.then(|| button(&dialog, &row, "&Add a passkey in the browser"));
    let row = button_row(&dialog, &sizer);
    let totp_on = button(&dialog, &row, "Set up an au&thenticator app...");
    let totp_off = button(&dialog, &row, "Turn the authenticator app &off...");
    let row = button_row(&dialog, &sizer);
    let codes = button(&dialog, &row, "New &backup codes...");
    let approve = button(&dialog, &row, "Appro&ve a browser's login...");
    let row = button_row(&dialog, &sizer);
    cancel_button(&dialog, &row, "Close");
    finish(&dialog, sizer);

    SECURITY.with(|s| {
        *s.borrow_mut() = Some(SecurityView {
            summary,
            passkeys,
            remove,
            status: SecurityStatus::default(),
            filled: false,
        })
    });
    let security = |app: &Shared, request: SecurityRequest| {
        app.borrow().send_msg(ClientMessage::Security { request });
    };
    passkeys.on_selection_changed(move |_| {
        remove.enable(passkeys.get_selection().is_some());
    });
    {
        let app = app.clone();
        remove.on_click(move |_| {
            let chosen = SECURITY.with(|s| {
                let s = s.borrow();
                let view = s.as_ref()?;
                let i = view.passkeys.get_selection()? as usize;
                view.status.passkeys.get(i).cloned()
            });
            let Some(passkey) = chosen else {
                tell(&app, "Select a passkey first.", false);
                return;
            };
            let question = format!(
                "Remove the passkey {}? It will no longer log you in.",
                passkey.name
            );
            if confirm(&dialog, &question, "Remove passkey") {
                security(&app, SecurityRequest::RemovePasskey { id: passkey.id });
            }
        });
    }
    if let Some(add) = add {
        let app = app.clone();
        add.on_click(move |_| match engine::account_page(&server) {
            Some(page) if webbrowser::open(&page).is_ok() => tell(
                &app,
                "Your account page is open in the browser: add the passkey there, then open this dialog again to see it.",
                false,
            ),
            _ => tell(&app, "The browser did not open.", false),
        });
    }
    {
        let app = app.clone();
        totp_on.on_click(move |_| security(&app, SecurityRequest::TotpStart));
    }
    {
        let app = app.clone();
        totp_off.on_click(move |_| {
            if let Some(code) = ask_code(
                &app,
                "Turn the authenticator app off",
                "Type a code from your authenticator app, or a backup code, to turn the app off.",
                "&Code",
                "Turn &off",
            ) {
                security(&app, SecurityRequest::TotpOff { code });
            }
        });
    }
    {
        let app = app.clone();
        codes.on_click(move |_| {
            if let Some(code) = ask_code(
                &app,
                "New backup codes",
                "New backup codes replace the old ones. Type a code from your authenticator app, or a backup code, to create them.",
                "&Code",
                "C&reate new codes",
            ) {
                security(&app, SecurityRequest::NewBackupCodes { code });
            }
        });
    }
    {
        let app = app.clone();
        approve.on_click(move |_| {
            if let Some(code) = ask_code(
                &app,
                "Approve a browser's login",
                "A browser logging in with \"Log in with the app\" shows a code. Type it here to log that browser in to your account. Only do this for a browser you are using yourself.",
                "&Code the browser shows",
                "&Approve",
            ) {
                security(&app, SecurityRequest::ApproveBrowser { code });
            }
        });
    }
    security(app, SecurityRequest::Status);
    summary.set_focus();
    dialog.show_modal();
    SECURITY.with(|s| s.borrow_mut().take());
    dialog.destroy();
}

/// An answer about the account's second factors.
pub(crate) fn security_came(app: &Shared, event: SecurityEvent) {
    match event {
        SecurityEvent::Status { status } => {
            let said = SECURITY.with(|s| {
                let mut s = s.borrow_mut();
                let view = s.as_mut()?;
                let text = describe_security(&status);
                view.summary.change_value(&text);
                view.passkeys.clear();
                for p in &status.passkeys {
                    let used = p
                        .last_used_at
                        .map(|t| format!(", last used {}", heimdall_core::history::when(t)))
                        .unwrap_or_default();
                    view.passkeys.append(&format!(
                        "{}, added {}{used}",
                        p.name,
                        heimdall_core::history::when(p.created_at)
                    ));
                }
                view.remove.enable(false);
                view.status = status;
                let first = !std::mem::replace(&mut view.filled, true);
                Some((first, text))
            });
            match said {
                Some((true, text)) => tell(app, text.replace('\n', " "), false),
                Some((false, _)) => tell(app, "Updated.", false),
                None => {}
            }
        }
        SecurityEvent::TotpSetup { secret, uri } => totp_setup_dialog(app, &secret, &uri),
        SecurityEvent::BackupCodes { codes } => backup_codes_dialog(app, &codes),
        SecurityEvent::BrowserApproved => {
            tell(app, "The browser is logged in to your account.", false)
        }
    }
}

/// Setting up an authenticator app: the secret to type or copy into it,
/// then a code it shows, to turn it on.
fn totp_setup_dialog(app: &Shared, secret: &str, uri: &str) {
    let frame = app.borrow().w.frame;
    let dialog = Dialog::builder(&frame, "Set up an authenticator app").build();
    let sizer = BoxSizer::builder(Orientation::Vertical).build();
    text(
        &dialog,
        &sizer,
        "In your authenticator app, add an account by entering this setup key (time-based, 6 digits, every 30 seconds), or by opening the setup link with it. Then type the code it shows. Nothing changes until you do.",
    );
    let (secret_box, copy) = copy_field(&dialog, &sizer, "Setup &key", "&Copy key");
    secret_box.change_value(secret);
    copy_on_click(app, secret_box, copy, "setup key");
    let (link_box, copy) = copy_field(&dialog, &sizer, "Setup &link", "Copy l&ink");
    link_box.change_value(uri);
    copy_on_click(app, link_box, copy, "setup link");
    let code = field(
        &dialog,
        &sizer,
        "C&ode the app shows",
        TextCtrlStyle::empty(),
    );
    let row = button_row(&dialog, &sizer);
    let ok = button(&dialog, &row, "&Turn on");
    ok.set_default();
    cancel_button(&dialog, &row, "Cancel");
    finish(&dialog, sizer);
    {
        let app = app.clone();
        ok.on_click(move |_| {
            if code.get_value().trim().is_empty() {
                code.set_focus();
                tell(&app, "Type the code your authenticator app shows.", true);
            } else {
                dialog.end_modal(ID_OK);
            }
        });
    }
    secret_box.set_focus();
    let typed = (dialog.show_modal() == ID_OK).then(|| code.get_value().trim().to_string());
    dialog.destroy();
    if let Some(code) = typed {
        app.borrow().send_msg(ClientMessage::Security {
            request: SecurityRequest::TotpConfirm { code },
        });
    }
}

/// Shows a new recovery key, once.
pub(crate) fn recovery_key_dialog(app: &Shared, words: &Hidden) {
    let frame = app.borrow().w.frame;
    let dialog = Dialog::builder(&frame, "Your recovery key").build();
    let sizer = BoxSizer::builder(Orientation::Vertical).build();
    text(
        &dialog,
        &sizer,
        "Your recovery key is these twelve words, shown this once. If you lose your devices, they get you back into your account on a new one, with your contacts and channels. Anyone who has them can do the same, so keep them private: write them down, or keep them in a password manager, away from this computer.",
    );
    let shown = field(
        &dialog,
        &sizer,
        "Recovery &key",
        TextCtrlStyle::MultiLine | TextCtrlStyle::ReadOnly,
    );
    let numbered: Vec<String> = words
        .expose()
        .split_whitespace()
        .enumerate()
        .map(|(i, w)| format!("{}. {w}", i + 1))
        .collect();
    shown.change_value(&numbered.join("\n"));
    text(
        &dialog,
        &sizer,
        "It is not shown again. To create a new one, choose File, Account, Keys and devices, Create a new recovery key.",
    );
    let row = button_row(&dialog, &sizer);
    let copy = button(&dialog, &row, "&Copy to clipboard");
    cancel_button(&dialog, &row, "Close");
    finish(&dialog, sizer);
    {
        // The words alone, one space apart, as restoring takes them.
        let plain = words
            .expose()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let app = app.clone();
        copy.on_click(move |_| {
            if Clipboard::get().set_text(&plain) {
                tell(
                    &app,
                    "Copied the recovery key. Paste it somewhere safe, then copy something else over it: clipboard history may keep a copy.",
                    false,
                );
            } else {
                tell(&app, "Could not copy to the clipboard.", false);
            }
        });
    }
    shown.set_focus();
    dialog.show_modal();
    dialog.destroy();
}

/// New backup codes, shown once.
fn backup_codes_dialog(app: &Shared, codes: &[String]) {
    let frame = app.borrow().w.frame;
    let dialog = Dialog::builder(&frame, "Backup codes").build();
    let sizer = BoxSizer::builder(Orientation::Vertical).build();
    text(
        &dialog,
        &sizer,
        "Your backup codes, shown this once. Each logs you in one time if you lose your authenticator app or passkeys. Keep them somewhere safe and private, such as a password manager; older codes no longer work.",
    );
    let shown = field(
        &dialog,
        &sizer,
        "Backup &codes",
        TextCtrlStyle::MultiLine | TextCtrlStyle::ReadOnly,
    );
    shown.change_value(&codes.join("\n"));
    let row = button_row(&dialog, &sizer);
    let copy = button(&dialog, &row, "&Copy codes");
    cancel_button(&dialog, &row, "Close");
    finish(&dialog, sizer);
    copy_on_click(app, shown, copy, "backup codes");
    shown.set_focus();
    dialog.show_modal();
    dialog.destroy();
}

// ---------------------------------------------------------------------
// Changing the password.

/// File, Account, Security, Change password: the current one and the new
/// one twice, unseen.
/// The server answers with a new login for this device, or says why not.
pub(crate) fn change_password_dialog(app: &Shared) {
    let (frame, logged_in) = {
        let a = app.borrow();
        (a.w.frame, a.logged_in())
    };
    if !logged_in {
        app.borrow_mut().say("Log in first.");
        return;
    }
    let dialog = Dialog::builder(&frame, "Change password").build();
    let sizer = BoxSizer::builder(Orientation::Vertical).build();
    text(
        &dialog,
        &sizer,
        "Your other devices and browsers are logged out, and log in again with the new password. This one stays logged in.",
    );
    let current = field(
        &dialog,
        &sizer,
        "&Current password",
        TextCtrlStyle::Password,
    );
    let new = field(&dialog, &sizer, "&New password", TextCtrlStyle::Password);
    let again = field(
        &dialog,
        &sizer,
        "Confirm new pass&word",
        TextCtrlStyle::Password,
    );
    let row = button_row(&dialog, &sizer);
    let ok = button(&dialog, &row, "C&hange password");
    ok.set_default();
    cancel_button(&dialog, &row, "Cancel");
    finish(&dialog, sizer);
    {
        let app = app.clone();
        ok.on_click(move |_| {
            if current.get_value().is_empty() {
                current.set_focus();
                tell(&app, "Type your current password.", true);
                return;
            }
            if let Some((in_again, why)) =
                new_password_problem(&new.get_value(), &again.get_value())
            {
                if in_again {
                    again.change_value("");
                    again.set_focus();
                } else {
                    new.set_focus();
                }
                tell(&app, why, true);
                return;
            }
            if new.get_value() == current.get_value() {
                new.set_focus();
                tell(
                    &app,
                    "The new password is the same as the current one.",
                    true,
                );
                return;
            }
            dialog.end_modal(ID_OK);
        });
    }
    current.set_focus();
    let ok = dialog.show_modal() == ID_OK;
    let (old, new) = (current.get_value(), new.get_value());
    dialog.destroy();
    if ok {
        let mut a = app.borrow_mut();
        a.say("Changing your password...");
        a.send(Command::ChangePassword {
            current: old.into(),
            new: new.into(),
        });
    }
}

// ---------------------------------------------------------------------
// Devices.

/// The Devices dialog, while it is open: filled in as the list comes.
#[derive(Clone)]
pub(crate) struct DevicesView {
    list: ListBox,
    forget: Button,
    devices: Vec<DeviceInfo>,
    /// The first list has come, and been said.
    filled: bool,
}

impl DevicesView {
    fn selected(&self) -> Option<&DeviceInfo> {
        self.list
            .get_selection()
            .and_then(|i| self.devices.get(i as usize))
    }

    /// Only another device can be forgotten from here.
    fn update_button(&self) {
        self.forget.enable(forgettable(self.selected()));
    }
}

impl App {
    /// A new list of devices, for the Devices dialog if it is open.
    pub(crate) fn devices_came(&mut self, devices: Vec<DeviceInfo>) {
        let Some(view) = &mut self.devices_view else {
            return;
        };
        let keep = view.selected().map(|d| d.id);
        view.list.clear();
        for d in &devices {
            view.list.append(&engine::describe_device(d));
        }
        if let Some(i) = index_of(&devices, keep, |d| d.id) {
            view.list.set_selection(i, true);
        }
        view.devices = devices;
        view.update_button();
        let first = !view.filled;
        view.filled = true;
        let count = view.devices.len();
        if first {
            self.say(&match count {
                0 => "No devices are logged in.".to_string(),
                1 => "1 device is logged in.".to_string(),
                n => format!("{n} devices are logged in."),
            });
        }
    }
}

/// File, Account, Keys and devices, Devices: the devices and browsers that
/// stay logged in as you, and forgetting one, which logs it out.
pub(crate) fn devices_dialog(app: &Shared) {
    let (frame, logged_in) = {
        let a = app.borrow();
        (a.w.frame, a.logged_in())
    };
    if !logged_in {
        app.borrow_mut().say("Log in first.");
        return;
    }
    let dialog = Dialog::builder(&frame, "Devices").build();
    let sizer = BoxSizer::builder(Orientation::Vertical).build();
    text(
        &dialog,
        &sizer,
        "Devices and browsers logged in to your account. Logging one out means it must log in and be linked again. To log this one out, use File, Log out.",
    );
    let border = dialog.from_dip_int(crate::GAP);
    let label = StaticText::builder(&dialog).with_label("&Devices").build();
    sizer.add(
        &label,
        0,
        SizerFlag::Left | SizerFlag::Right | SizerFlag::Top,
        border,
    );
    let list = ListBox::builder(&dialog)
        .with_size(dialog.from_dip(Size::new(TEXT_WIDTH, 160)))
        .build();
    sizer.add(&list, 1, SizerFlag::Expand | SizerFlag::All, border);
    let row = button_row(&dialog, &sizer);
    let forget = button(&dialog, &row, "&Log out device...");
    forget.enable(false);
    let refresh = button(&dialog, &row, "&Refresh");
    cancel_button(&dialog, &row, "Close");
    finish(&dialog, sizer);

    app.borrow_mut().devices_view = Some(DevicesView {
        list,
        forget,
        devices: Vec::new(),
        filled: false,
    });
    {
        let app = app.clone();
        list.on_selection_changed(move |_| {
            with_app(&app, |a| {
                if let Some(view) = &a.devices_view {
                    view.update_button();
                }
            });
        });
    }
    {
        let app = app.clone();
        forget.on_click(move |_| {
            let device = app
                .borrow()
                .devices_view
                .as_ref()
                .and_then(|v| v.selected().cloned());
            let Some(device) = device.filter(|d| !d.this_device) else {
                tell(
                    &app,
                    "Select another device to log out. To log this one out, use File, Log out.",
                    false,
                );
                return;
            };
            let question = format!(
                "Log out {}? It must log in and be linked again to be used.",
                device.name
            );
            if confirm(&dialog, &question, "Log out device") {
                app.borrow().send_msg(ClientMessage::ForgetDevice {
                    device: Some(device.id),
                });
            }
        });
    }
    {
        let app = app.clone();
        refresh.on_click(move |_| app.borrow().send_msg(ClientMessage::ListDevices));
    }
    app.borrow().send_msg(ClientMessage::ListDevices);
    list.set_focus();
    dialog.show_modal();
    app.borrow_mut().devices_view = None;
    dialog.destroy();
}

// ---------------------------------------------------------------------
// Server invitations.

/// The invitations dialog, while it is open.
#[derive(Clone)]
pub(crate) struct InvitesView {
    link: TextCtrl,
    code: TextCtrl,
    copy_link: Button,
    status: StaticText,
    dialog: Dialog,
    list: ListBox,
    invites: Vec<InviteInfo>,
}

impl InvitesView {
    fn selected(&self) -> Option<&InviteInfo> {
        self.list
            .get_selection()
            .and_then(|i| self.invites.get(i as usize))
    }
}

impl App {
    /// An invitation was made: its link and code go in their boxes, and
    /// what it is for is said, without them. One a script asked for is
    /// that script's: only that it was made is said.
    pub(crate) fn invite_created(
        &mut self,
        invite: InviteInfo,
        code: String,
        link: String,
        scripted: bool,
    ) {
        let said = invite_made_text(&invite);
        match self.invites_view.clone().filter(|_| !scripted) {
            Some(view) => {
                view.link.change_value(&link);
                view.code.change_value(&code);
                view.status.set_label(&said);
                view.status.wrap(view.dialog.from_dip_int(TEXT_WIDTH));
                view.dialog.fit();
                view.copy_link.set_focus();
                self.answer(&said, true);
                self.send_msg(ClientMessage::Invite {
                    request: InviteRequest::List,
                });
            }
            // Made some other way, such as by a script: the code and link
            // are its to pass on, and are not shown here.
            None => self.say(&format!("Created invite {}.", invite.id)),
        }
    }

    /// The unused invites, for the dialog if it is open.
    pub(crate) fn invites_came(&mut self, invites: Vec<InviteInfo>) {
        let Some(view) = &mut self.invites_view else {
            return;
        };
        let keep = view.selected().map(|i| i.id);
        view.list.clear();
        if invites.is_empty() {
            view.list.append("No unused invites.");
        }
        for i in &invites {
            view.list.append(&engine::describe_invite(i));
        }
        if let Some(i) = index_of(&invites, keep, |i| i.id) {
            view.list.set_selection(i, true);
        }
        view.invites = invites;
    }
}

/// Invite someone to this server, in the Admin menu for admins and the
/// File menu for everyone else: makes an invitation, shows its code and
/// link to copy, and lists those waiting to withdraw one. Admins may say
/// how many people and days; others make one for one person, if the
/// server lets them, and hear why not if it does not.
pub(crate) fn invite_dialog(app: &Shared) {
    let (frame, logged_in, admin) = {
        let a = app.borrow();
        (
            a.w.frame,
            a.logged_in(),
            a.role >= Some(heimdall_proto::ServerRole::Admin),
        )
    };
    if !logged_in {
        app.borrow_mut().say("Log in first.");
        return;
    }
    let dialog = Dialog::builder(&frame, "Invite someone to this server").build();
    let sizer = BoxSizer::builder(Orientation::Vertical).build();
    text(
        &dialog,
        &sizer,
        if admin {
            "An invite lets people create an account on this server, even when sign-ups are closed or need approval. Leave the boxes empty for one person and the server's default time."
        } else {
            "An invite lets one person create an account on this server, even when sign-ups are closed or need approval. The server decides whether members can create them."
        },
    );
    let counts = admin.then(|| {
        (
            field(&dialog, &sizer, "How many &people", TextCtrlStyle::empty()),
            field(
                &dialog,
                &sizer,
                "For how many &days",
                TextCtrlStyle::empty(),
            ),
        )
    });
    let row = button_row(&dialog, &sizer);
    let make = button(&dialog, &row, "&Create invite");
    make.set_default();
    let status = text(&dialog, &sizer, "");
    let (link, copy_link) = copy_field(&dialog, &sizer, "Invite &link", "Copy li&nk");
    let (code, copy_code) = copy_field(&dialog, &sizer, "Invite c&ode", "Cop&y code");
    let border = dialog.from_dip_int(crate::GAP);
    let label = StaticText::builder(&dialog)
        .with_label("&Unused invites")
        .build();
    sizer.add(
        &label,
        0,
        SizerFlag::Left | SizerFlag::Right | SizerFlag::Top,
        border,
    );
    let list = ListBox::builder(&dialog)
        .with_size(dialog.from_dip(Size::new(TEXT_WIDTH, 120)))
        .build();
    sizer.add(&list, 1, SizerFlag::Expand | SizerFlag::All, border);
    let row = button_row(&dialog, &sizer);
    let withdraw = button(&dialog, &row, "&Revoke...");
    cancel_button(&dialog, &row, "Close");
    finish(&dialog, sizer);
    copy_on_click(app, link, copy_link, "invite link");
    copy_on_click(app, code, copy_code, "invite code");

    app.borrow_mut().invites_view = Some(InvitesView {
        link,
        code,
        copy_link,
        status,
        dialog,
        list,
        invites: Vec::new(),
    });
    {
        let app = app.clone();
        make.on_click(move |_| {
            let (people, days) = match counts {
                Some((people, days)) => match invite_counts(&people.get_value(), &days.get_value())
                {
                    Ok(counts) => counts,
                    Err((in_days, why)) => {
                        if in_days {
                            days.set_focus();
                        } else {
                            people.set_focus();
                        }
                        tell(&app, why, true);
                        return;
                    }
                },
                None => (None, None),
            };
            app.borrow().send_msg(ClientMessage::Invite {
                request: InviteRequest::Create { uses: people, days },
            });
        });
    }
    {
        let app = app.clone();
        withdraw.on_click(move |_| {
            let invite = app
                .borrow()
                .invites_view
                .as_ref()
                .and_then(|v| v.selected().cloned());
            let Some(invite) = invite else {
                tell(&app, "Select an invite to revoke first.", false);
                return;
            };
            let question = format!(
                "Revoke invite {}? It stops working, and nobody else can sign up with it.",
                invite.id
            );
            if confirm(&dialog, &question, "Revoke invite") {
                app.borrow().send_msg(ClientMessage::Invite {
                    request: InviteRequest::Revoke { id: invite.id },
                });
            }
        });
    }
    app.borrow().send_msg(ClientMessage::Invite {
        request: InviteRequest::List,
    });
    match counts {
        Some((people, _)) => people.set_focus(),
        None => make.set_focus(),
    }
    dialog.show_modal();
    app.borrow_mut().invites_view = None;
    dialog.destroy();
}

// ---------------------------------------------------------------------
// Logging in on a phone.

/// File, Log in on a phone: asks the server for a one-time login link,
/// shown as a QR code when it comes ([`phone_login_dialog`]).
pub(crate) fn phone_login(app: &Shared) {
    if !app.borrow().logged_in() {
        tell(app, "Log in here first.", false);
        return;
    }
    app.borrow_mut().phone_login_asked = true;
    app.borrow().send_msg(ClientMessage::LoginLink);
    tell(app, "Getting a login link.", false);
}

/// A QR code of `text`, as a bitmap, for a phone's camera.
fn qr_bitmap(text: &str) -> Option<Bitmap> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    let image = code
        .render::<image::Rgba<u8>>()
        .min_dimensions(280, 280)
        .build();
    Bitmap::from_rgba(image.as_raw(), image.width(), image.height())
}

/// Shows a one-time login link as a QR code for a phone to scan, with the
/// link to copy. The link is never logged or said aloud.
pub(crate) fn phone_login_dialog(app: &Shared, link: Hidden, seconds: u32) {
    let frame = app.borrow().w.frame;
    let address = app.borrow().address.clone();
    let minutes = seconds.div_ceil(60);
    let dialog = Dialog::builder(&frame, "Log in on a phone").build();
    let sizer = BoxSizer::builder(Orientation::Vertical).build();
    text(
        &dialog,
        &sizer,
        &format!(
            "Scan this QR code with Heimdall on your phone, from its login page, to log in there as {address}. It works once, for the next {minutes} minutes. Anyone who has it can log in as you: do not show it to anyone else. Then give the phone your keys from File, Link a device, with the code it shows."
        ),
    );
    match qr_bitmap(link.expose()) {
        Some(bitmap) => {
            let picture = StaticBitmap::builder(&dialog)
                .with_bitmap(Some(bitmap))
                .build();
            picture.set_name("QR code of the login link");
            sizer.add(
                &picture,
                0,
                SizerFlag::AlignCenterHorizontal | SizerFlag::All,
                dialog.from_dip_int(crate::GAP),
            );
        }
        None => {
            text(
                &dialog,
                &sizer,
                "The QR code could not be created; copy the link instead.",
            );
        }
    }
    let (boxed, copy) = copy_field(
        &dialog,
        &sizer,
        "Login &link, to send to your phone",
        "&Copy link",
    );
    boxed.change_value(link.expose());
    copy_on_click(app, boxed, copy, "login link");
    let row = button_row(&dialog, &sizer);
    cancel_button(&dialog, &row, "Close");
    finish(&dialog, sizer);
    copy.set_focus();
    dialog.show_modal();
    dialog.destroy();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(address: &str, password: &str, again: &str, invite: &str) -> SignupForm {
        SignupForm {
            address: address.into(),
            password: password.into(),
            again: again.into(),
            invite: invite.into(),
            ..SignupForm::default()
        }
    }

    const CODE: &str = "abcdefghijklmnopqrstuv";

    #[test]
    fn a_sign_up_is_checked_before_it_is_sent() {
        assert_eq!(
            check_signup(&form(" kim@example.org ", "secret one", "secret one", "")),
            Ok(Signup {
                address: "kim@example.org".into(),
                invite: None
            })
        );
        for address in ["", "kim", "@example.org", "kim@", "kim@a@b"] {
            assert_eq!(
                check_signup(&form(address, "password", "password", ""))
                    .unwrap_err()
                    .0,
                SignupField::Address,
                "{address}"
            );
        }
        assert_eq!(
            check_signup(&form("kim@example.org", "", "", ""))
                .unwrap_err()
                .0,
            SignupField::Password
        );
        assert_eq!(
            check_signup(&form("kim@example.org", "short", "short", ""))
                .unwrap_err()
                .0,
            SignupField::Password
        );
        assert_eq!(
            check_signup(&form("kim@example.org", "password one", "password two", ""))
                .unwrap_err()
                .0,
            SignupField::Again
        );
        assert_eq!(
            check_signup(&form(
                "kim@example.org",
                "password",
                "password",
                "not a code"
            ))
            .unwrap_err()
            .0,
            SignupField::Invite
        );
        // A code, or the link it came in.
        let link = format!("heimdall://invite?domain=heimdall.test&code={CODE}");
        for invite in [CODE.to_string(), link] {
            assert_eq!(
                check_signup(&form("kim@heimdall.test", "password", "password", &invite))
                    .unwrap()
                    .invite
                    .as_deref(),
                Some(CODE)
            );
        }
    }

    #[test]
    fn an_invitation_gives_the_domain() {
        let mut f = form("kim", "password", "password", CODE);
        f.domain = Some("heimdall.test".into());
        assert_eq!(check_signup(&f).unwrap().address, "kim@heimdall.test");
        // A whole address typed is kept.
        f.address = "kim@example.org".into();
        assert_eq!(check_signup(&f).unwrap().address, "kim@example.org");
        assert_eq!(
            address_on("kim@example.org", "heimdall.test"),
            "kim@heimdall.test"
        );
        assert_eq!(address_on(" kim ", "heimdall.test"), "kim@heimdall.test");
        assert_eq!(address_on("", "heimdall.test"), "");
        assert_eq!(address_on("@example.org", "heimdall.test"), "");
    }

    #[test]
    fn new_passwords_are_long_enough() {
        // The message names the rule's numbers.
        assert_eq!(
            (
                heimdall_core::MIN_PASSWORD_CHARS,
                heimdall_core::MAX_PASSWORD_CHARS
            ),
            (8, 256)
        );
        assert!(new_password_problem("short", "short").is_some());
        assert!(new_password_problem("long enough", "long enough").is_none());
    }

    #[test]
    fn new_passwords_are_typed_twice() {
        assert_eq!(new_password_problem("password", "password"), None);
        assert!(!new_password_problem("", "").unwrap().0);
        assert!(new_password_problem("password", "passworD").unwrap().0);
    }

    #[test]
    fn the_servers_reasons_point_at_their_field() {
        for (reason, field) in [
            (
                "Passwords need at least 8 characters",
                SignupField::Password,
            ),
            (
                "That invitation is not valid: it was used up, withdrawn or has expired",
                SignupField::Invite,
            ),
            (
                "sign-ups are closed on this server; ask an admin for an account or an invitation",
                SignupField::Invite,
            ),
            (
                "That invite is not valid: it was used up, revoked or has expired.",
                SignupField::Invite,
            ),
            (
                "sign-ups are closed on this server; ask an admin for an account or an invite",
                SignupField::Invite,
            ),
            ("The username kim is taken", SignupField::Address),
            (
                "too many attempts; wait a minute and try again",
                SignupField::Address,
            ),
            (
                "Could not find the server for heimdall.test",
                SignupField::Address,
            ),
        ] {
            assert_eq!(signup_field(reason), field, "{reason}");
        }
    }

    #[test]
    fn invitation_counts() {
        assert_eq!(invite_counts("", " "), Ok((None, None)));
        assert_eq!(invite_counts(" 5 ", "30"), Ok((Some(5), Some(30))));
        assert!(!invite_counts("five", "").unwrap_err().0);
        assert!(!invite_counts("0", "").unwrap_err().0);
        assert!(invite_counts("2", "-1").unwrap_err().0);
    }

    #[test]
    fn what_is_said_of_a_new_invitation_holds_no_secret() {
        let invite = InviteInfo {
            id: 3,
            uses_left: 1,
            used: 0,
            created_at: 0,
            expires_at: 86_400,
            by: Some("kim".into()),
        };
        let said = invite_made_text(&invite);
        assert!(
            said.starts_with("Created invite 3: one person can sign up"),
            "{said}"
        );
        let five = InviteInfo {
            uses_left: 5,
            ..invite
        };
        assert!(invite_made_text(&five).contains("5 people"));
    }

    #[test]
    fn pasted_links_are_noticed() {
        assert!(pasted_link(&format!(
            "heimdall://invite?domain=heimdall.test&code={CODE}"
        )));
        assert!(pasted_link("heimdall://channel/heimdall.test/Book%20club"));
        assert!(pasted_link(
            " <heimdall://login?address=kim%40heimdall.test&token=abc> "
        ));
        // A broken login link is a secret all the same.
        assert!(pasted_link("heimdall://login?address=kim"));
        for text in ["", "kim@heimdall.test", "heimdall", "https://example.org"] {
            assert!(!pasted_link(text), "{text}");
        }
    }

    #[test]
    fn browser_problems_are_plain() {
        let error = format!("finding the server: {}", oauth::NO_WEB_LOGIN);
        assert_eq!(browser_problem(&error), format!("{}.", oauth::NO_WEB_LOGIN));
        assert_eq!(
            browser_problem("connection refused"),
            "Could not log in through the browser: connection refused."
        );
    }

    #[test]
    fn only_other_devices_are_forgotten_from_here() {
        let device = |this_device| DeviceInfo {
            id: 1,
            name: "Phone".into(),
            created_at: 0,
            last_seen: None,
            this_device,
        };
        assert!(forgettable(Some(&device(false))));
        assert!(!forgettable(Some(&device(true))));
        assert!(!forgettable(None));
    }

    #[test]
    fn lists_keep_their_selection() {
        let ids = [4_i64, 7, 9];
        assert_eq!(index_of(&ids, Some(7), |i| *i), Some(1));
        assert_eq!(index_of(&ids, Some(5), |i| *i), Some(0));
        assert_eq!(index_of(&ids, None, |i| *i), Some(0));
        assert_eq!(index_of::<i64>(&[], Some(7), |i| *i), None);
    }
}
