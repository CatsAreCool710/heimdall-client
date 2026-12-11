//! Drawing the model. One pane above another, each the full width, so a
//! screen reader reading a line reads one pane's row and nothing beside
//! it; no borders, whose line characters would be read out. The terminal's
//! cursor is put on the focused row, so screen readers follow focus.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use heimdall_core::engine::{self, printable};

use crate::model::{Focus, LoginMode, Model, Pane, Screen};

/// Marks the selected row of the focused list; other lists' selected rows
/// get [`OTHER_MARK`]. Never colour alone.
pub const MARK: &str = "> ";
pub const OTHER_MARK: &str = "* ";
const NO_MARK: &str = "  ";

/// How wide a character shows.
fn char_width(c: char) -> usize {
    Span::raw(&*c.encode_utf8(&mut [0; 4])).width()
}

fn text_width(text: &str) -> usize {
    Span::raw(text).width()
}

/// Breaks text into rows at most `width` wide, between words where it
/// can, and within a word too long for a row.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let rows: Vec<String> = textwrap::wrap(text, width.max(1))
        .into_iter()
        .map(|row| row.into_owned())
        .collect();
    if rows.is_empty() {
        vec![String::new()]
    } else {
        rows
    }
}

/// The rows of a list `height` rows high: each entry wrapped, its first
/// row marked if selected. Moves `pane.top` so the selection shows. Gives
/// the rows and which of them the selection starts on.
pub fn list_rows(
    entries: &[String],
    pane: &mut Pane,
    width: usize,
    height: usize,
    focused: bool,
) -> (Vec<(String, bool)>, usize) {
    if height == 0 || entries.is_empty() {
        return (Vec::new(), 0);
    }
    let inner = width.saturating_sub(MARK.len()).max(1);
    pane.selected = pane.selected.min(entries.len() - 1);
    pane.top = pane.top.min(pane.selected);
    let rows_of = |i: usize| wrap(&entries[i], inner);
    // Scroll down just enough for the selected entry to fit below the top
    // one: back from the selection, entry by entry, while they fit. At
    // most a screenful of entries is wrapped, however far the selection
    // jumped.
    let mut used = rows_of(pane.selected).len().min(height);
    let mut top = pane.selected;
    while top > pane.top {
        let above = rows_of(top - 1).len();
        if used + above > height {
            break;
        }
        used += above;
        top -= 1;
    }
    pane.top = top;
    let mut rows = Vec::new();
    let mut cursor = 0;
    for i in pane.top..entries.len() {
        if rows.len() >= height {
            break;
        }
        let selected = i == pane.selected;
        if selected {
            cursor = rows.len();
        }
        for (n, row) in rows_of(i).into_iter().enumerate() {
            if rows.len() >= height {
                break;
            }
            let mark = match (n, selected, focused) {
                (0, true, true) => MARK,
                (0, true, false) => OTHER_MARK,
                _ => NO_MARK,
            };
            rows.push((format!("{mark}{row}"), selected && focused));
        }
    }
    (rows, cursor)
}

pub fn draw(frame: &mut Frame, model: &mut Model) {
    match model.screen {
        Screen::Login => draw_login(frame, model),
        Screen::Main => draw_main(frame, model),
    }
}

/// A pane's heading: a bar across the screen, brighter for the pane with
/// focus, so sighted people see where they are. Colour only adds to the
/// focus mark and the cursor, which say the same.
fn heading_style(model: &Model, focused: bool) -> Style {
    match (model.plain, focused) {
        (true, _) => Style::new(),
        (false, true) => Style::new()
            .fg(Color::Black)
            .bg(Color::LightCyan)
            .add_modifier(Modifier::BOLD),
        (false, false) => Style::new()
            .fg(Color::White)
            .bg(Color::DarkGray)
            .add_modifier(Modifier::BOLD),
    }
}

/// The status line: a bar at the top, red while talking.
fn status_style(model: &Model) -> Style {
    match (model.plain, model.talking) {
        (true, _) => Style::new(),
        (false, true) => Style::new()
            .fg(Color::White)
            .bg(Color::Red)
            .add_modifier(Modifier::BOLD),
        (false, false) => Style::new().fg(Color::Black).bg(Color::Gray),
    }
}

/// Text padded with spaces to `width`, so a styled bar spans the screen.
/// Trailing spaces are not read out.
fn bar(text: &str, width: usize) -> String {
    let mut text: String = text.chars().take(width).collect();
    let pad = width.saturating_sub(text_width(&text));
    text.extend(std::iter::repeat_n(' ', pad));
    text
}

fn draw_login(frame: &mut Frame, model: &mut Model) {
    let area = frame.area();
    let width = usize::from(area.width);
    let form = &model.login;
    let (heading, keys) = match form.mode {
        LoginMode::LogIn => (
            "Heimdall: log in",
            "Enter logs in. Tab moves between the address and the password. A Heimdall link may be pasted at the address. F2 signs up for a new account. F3 logs in with your browser instead of the password. F10 quits.",
        ),
        LoginMode::SignUp => (
            "Heimdall: sign up for a new account",
            "Enter goes on to the next line; on the last, it signs up. Tab and Shift+Tab move between the lines. The invitation and the note may stay empty. F2 or Escape goes back to logging in. F10 quits.",
        ),
        LoginMode::Browser => (
            "Heimdall: log in with your browser",
            "Approve the login on the web page with the code shown. Escape goes back to logging in with the password. F10 quits.",
        ),
    };
    let mut lines = vec![
        Line::styled(bar(heading, width), heading_style(model, true)),
        Line::raw(""),
    ];
    let first_row = lines.len();
    let mut cursor_row = first_row;
    let mut cursor_x = 0;
    for (i, &field) in form.fields().iter().enumerate() {
        let typed = form.text(field);
        let hidden = form.shown_hidden(field);
        let shown = |text: &str| {
            if hidden {
                "*".repeat(text.chars().count())
            } else {
                text.to_string()
            }
        };
        lines.push(Line::raw(format!(
            "{}{}",
            field.label(),
            shown(typed.text())
        )));
        if field == form.field {
            cursor_row = first_row + i;
            cursor_x = text_width(field.label()) + text_width(&shown(typed.before_cursor()));
        }
    }
    lines.push(Line::raw(""));
    for message in &form.message {
        lines.extend(wrap(message, width).into_iter().map(Line::raw));
    }
    lines.push(Line::raw(""));
    lines.extend(wrap(keys, width).into_iter().map(Line::raw));
    frame.render_widget(Paragraph::new(lines), area);
    set_cursor(frame, area, cursor_x, cursor_row);
}

fn set_cursor(frame: &mut Frame, area: Rect, x: usize, y: usize) {
    let x = (x as u16).min(area.width.saturating_sub(1));
    let y = (y as u16).min(area.height.saturating_sub(1));
    frame.set_cursor_position(Position::new(area.x + x, area.y + y));
}

fn draw_main(frame: &mut Frame, model: &mut Model) {
    let area = frame.area();
    let [status, body, command] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
    ])
    .areas(area);
    frame.render_widget(
        Paragraph::new(Line::styled(
            bar(&model.status_line(), usize::from(status.width)),
            status_style(model),
        )),
        status,
    );

    let mut cursor = None;
    if model.focus == Focus::Help {
        let lines = model.help_lines();
        let mut pane = model.help_pane;
        cursor = draw_pane(
            frame,
            body,
            model,
            "Help. Escape or F12 closes it.",
            &lines,
            &mut pane,
            true,
            "",
        );
        model.help_pane = pane;
    } else if model.focus == Focus::Settings {
        let lines = model.settings_lines();
        let mut pane = model.settings_pane;
        cursor = draw_pane(
            frame,
            body,
            model,
            "Settings. Enter changes the one chosen; Escape or F9 closes them.",
            &lines,
            &mut pane,
            true,
            "",
        );
        model.settings_pane = pane;
    } else {
        let [list, history, log] = Layout::vertical([
            Constraint::Percentage(30),
            Constraint::Percentage(35),
            Constraint::Percentage(35),
        ])
        .areas(body);

        let labels: Vec<String> = model.items.iter().map(|i| model.item_label(i)).collect();
        let heading = format!("Conversations, {}:", labels.len());
        let mut pane = model.list;
        let c = draw_pane(
            frame,
            list,
            model,
            &heading,
            &labels,
            &mut pane,
            model.focus == Focus::List,
            "No conversations yet.",
        );
        model.list = pane;
        cursor = cursor.or(c);

        // Numbered, as `history reply N` and `history original N` count.
        let lines: Vec<String> = heimdall_core::commands::history_lines(&model.history)
            .iter()
            .map(|l| printable(l))
            .collect();
        let heading = match &model.history_of {
            Some(t) => format!(
                "History of {}, {}:",
                printable(engine::target_name(t)),
                lines.len()
            ),
            None => "History:".to_string(),
        };
        let empty = if model.history_of.is_some() {
            "Nothing kept on this computer."
        } else {
            "Choose a conversation to see its history."
        };
        let mut pane = model.history_pane;
        let c = draw_pane(
            frame,
            history,
            model,
            &heading,
            &lines,
            &mut pane,
            model.focus == Focus::History,
            empty,
        );
        model.history_pane = pane;
        cursor = cursor.or(c);

        let log_lines = std::mem::take(&mut model.log);
        let mut pane = model.log_pane;
        let c = draw_pane(
            frame,
            log,
            model,
            "Activity:",
            &log_lines,
            &mut pane,
            model.focus == Focus::Log,
            "Nothing yet.",
        );
        model.log = log_lines;
        model.log_pane = pane;
        cursor = cursor.or(c);
    }

    // The command line, scrolled sideways to keep the cursor in sight.
    let prompt = model.prompt();
    let width = usize::from(command.width);
    // A hidden answer, or a link that works like a password, shows as
    // stars.
    let (text, before_cursor) = if model.hides_input() {
        (
            "*".repeat(model.input.text().chars().count()),
            "*".repeat(model.input.before_cursor().chars().count()),
        )
    } else {
        (
            model.input.text().to_string(),
            model.input.before_cursor().to_string(),
        )
    };
    let before = text_width(prompt) + text_width(&before_cursor);
    let line = format!("{prompt}{text}");
    let skip = before.saturating_sub(width.saturating_sub(1));
    let shown: String = {
        let mut skipped = 0;
        line.chars()
            .skip_while(|c| {
                let go = skipped < skip;
                skipped += char_width(*c);
                go
            })
            .collect()
    };
    frame.render_widget(Paragraph::new(shown), command);
    if model.focus == Focus::Command {
        cursor = Some(Position::new(
            command.x + (before - skip).min(width.saturating_sub(1)) as u16,
            command.y,
        ));
    }
    if let Some(at) = cursor {
        frame.set_cursor_position(at);
    }
}

/// A heading row and a list under it. Gives where the cursor goes, if
/// focused.
#[allow(clippy::too_many_arguments)]
fn draw_pane(
    frame: &mut Frame,
    area: Rect,
    model: &Model,
    heading: &str,
    entries: &[String],
    pane: &mut Pane,
    focused: bool,
    empty: &str,
) -> Option<Position> {
    if area.height == 0 {
        return None;
    }
    let width = usize::from(area.width);
    let height = usize::from(area.height - 1);
    let mut lines = vec![Line::styled(
        bar(heading, width),
        heading_style(model, focused),
    )];
    let (rows, at) = list_rows(entries, pane, width, height, focused);
    let highlight = if model.plain {
        Style::new()
    } else {
        Style::new().add_modifier(Modifier::REVERSED)
    };
    if rows.is_empty() && height > 0 {
        lines.push(Line::raw(format!("{NO_MARK}{empty}")));
    }
    for (row, selected) in rows {
        lines.push(if selected {
            Line::styled(row, highlight)
        } else {
            Line::raw(row)
        });
    }
    frame.render_widget(Paragraph::new(lines), area);
    focused.then(|| {
        let y = if height == 0 { 0 } else { at + 1 };
        Position::new(area.x, area.y + y as u16)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Model;
    use heimdall_core::engine::Event;
    use heimdall_proto::{ChannelInfo, Status};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    #[test]
    fn wrapping_keeps_words_whole() {
        assert_eq!(wrap("one two three", 7), vec!["one two", "three"]);
        assert_eq!(wrap("abcdefgh", 3), vec!["abc", "def", "gh"]);
        assert_eq!(wrap("", 5), vec![""]);
    }

    #[test]
    fn lists_scroll_to_the_selection_and_mark_it() {
        let entries: Vec<String> = (0..10).map(|i| format!("row {i}")).collect();
        let mut pane = Pane {
            selected: 6,
            top: 0,
        };
        let (rows, at) = list_rows(&entries, &mut pane, 20, 3, true);
        assert_eq!(pane.top, 4);
        assert_eq!(at, 2);
        assert_eq!(rows[2].0, "> row 6");
        assert_eq!(rows[0].0, "  row 4");
        // Moving up within what shows does not scroll.
        pane.selected = 5;
        list_rows(&entries, &mut pane, 20, 3, false);
        assert_eq!(pane.top, 4);
        let (rows, _) = list_rows(&entries, &mut pane, 20, 3, false);
        assert_eq!(rows[1].0, "* row 5");
    }

    /// Jumping from the top of a long list to its end (End, or a long
    /// log) takes no longer than a screenful.
    #[test]
    fn a_far_jump_in_a_long_list_is_quick() {
        let entries: Vec<String> = (0..2000)
            .map(|i| format!("line {i} of the activity log, long enough to wrap onto a second row"))
            .collect();
        let mut pane = Pane {
            selected: 1999,
            top: 0,
        };
        let started = std::time::Instant::now();
        let (rows, at) = list_rows(&entries, &mut pane, 40, 10, true);
        assert!(
            started.elapsed() < std::time::Duration::from_millis(200),
            "{:?}",
            started.elapsed()
        );
        // Five entries of two rows each fill the ten rows.
        assert_eq!(pane.top, 1995);
        assert_eq!(rows.len(), 10);
        assert_eq!(at, 8);
        assert!(rows[8].0.starts_with("> line 1999"));
    }

    fn screen(model: &mut Model) -> (Vec<String>, Position) {
        let mut terminal = Terminal::new(TestBackend::new(60, 20)).unwrap();
        terminal.draw(|f| draw(f, model)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let rows = (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect();
        let cursor = terminal.get_cursor_position().unwrap();
        (rows, cursor)
    }

    #[test]
    fn the_cursor_follows_focus() {
        let mut m = Model::new(true);
        m.new_session(false);
        m.event(Event::Connected {
            name: "kim".into(),
            address: "kim@example.org".into(),
            server: "wss://heimdall.example.org/ws".into(),
            admin: false,
            owner: false,
            quic: true,
            web: true,
            resumed: false,
        });
        m.event(Event::Lists {
            channels: vec![ChannelInfo {
                name: "Lobby".into(),
                online: 1,
                can_hear: 1,
                admin: false,
                private: false,
                ..Default::default()
            }],
            contacts: vec![heimdall_proto::ContactInfo {
                name: "Echo".into(),
                online: true,
                mutual: true,
                status: Status::default(),
                verified: false,
                ..Default::default()
            }],
        });
        let (rows, cursor) = screen(&mut m);
        assert!(rows[0].starts_with("Connected as kim@example.org."));
        assert_eq!(rows[1], "Conversations, 2:");
        assert_eq!(rows[2], "  Lobby: channel, 1 can hear, 1 online");
        assert!(rows[3].starts_with("> Echo: test contact"));
        assert!(rows[3].ends_with(", chosen"));
        assert_eq!(cursor, Position::new(0, 3));
        assert_eq!(rows[19], "Command:");

        m.focus = Focus::Command;
        m.paste("go Lobby");
        let (rows, cursor) = screen(&mut m);
        assert_eq!(rows[19], "Command: go Lobby");
        assert_eq!(cursor, Position::new(17, 19));
    }

    #[test]
    fn the_login_screen_hides_the_password() {
        let mut m = Model::new(true);
        m.need_password("kim@example.org");
        m.paste("secret");
        let (rows, cursor) = screen(&mut m);
        assert_eq!(rows[2], "Address: kim@example.org");
        assert_eq!(rows[3], "Password: ******");
        assert_eq!(cursor, Position::new(16, 3));
    }

    #[test]
    fn the_sign_up_screen_hides_passwords_and_the_invitation() {
        let mut m = Model::new(true);
        m.paste("heimdall://invite?domain=example.org&code=abcdefghijklmnop");
        m.paste("kim");
        m.login.password.set("pw");
        m.login.again.set("pw");
        let (rows, cursor) = screen(&mut m);
        assert_eq!(rows[0], "Heimdall: sign up for a new account");
        assert_eq!(rows[2], "Address: kim");
        assert_eq!(rows[3], "Password: **");
        assert_eq!(rows[4], "Password again: **");
        assert_eq!(
            rows[5],
            format!("Invitation, if you have one: {}", "*".repeat(16))
        );
        assert_eq!(rows[6], "Note for the admins, if you like:");
        assert_eq!(cursor, Position::new(12, 2));
        assert!(!rows.iter().any(|r| r.contains("abcdefgh")));
    }

    #[test]
    fn hidden_answers_and_secret_links_show_as_stars() {
        let mut m = Model::new(true);
        m.new_session(false);
        m.event(Event::Connected {
            name: "kim".into(),
            address: "kim@example.org".into(),
            server: "wss://heimdall.example.org/ws".into(),
            admin: false,
            owner: false,
            quic: true,
            web: true,
            resumed: false,
        });
        m.submit("account password");
        m.paste("old");
        let (rows, cursor) = screen(&mut m);
        assert_eq!(rows[19], "Current password, not shown: ***");
        assert_eq!(cursor, Position::new(32, 19));
        m.key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Esc,
            crossterm::event::KeyModifiers::NONE,
        ));
        m.paste("heimdall://login?address=kim%40example.org&token=abc");
        let (rows, _) = screen(&mut m);
        // Scrolled sideways, as it is longer than the row.
        assert!(rows[19].ends_with("********"), "{}", rows[19]);
        assert!(!rows[19].contains("heimdall") && !rows[19].contains("abc"));
    }
}
