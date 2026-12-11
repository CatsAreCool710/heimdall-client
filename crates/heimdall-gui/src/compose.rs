//! Writing a message, and finding emoji for it or for a reaction.

use wxdragon::prelude::*;

use crate::account::{button, button_row, cancel_button, field, finish};

/// Asks for a message, with an Emoji button that finds one by name and
/// puts it where the cursor is. Short codes such as `:thumbsup:` work
/// too. `None` if cancelled or empty.
pub fn message(parent: &Frame, question: &str, title: &str) -> Option<String> {
    let dialog = Dialog::builder(parent, title).build();
    let sizer = BoxSizer::builder(Orientation::Vertical).build();
    let text = field(&dialog, &sizer, question, TextCtrlStyle::empty());
    let row = button_row(&dialog, &sizer);
    let emoji = button(&dialog, &row, "&Emoji...");
    let send = Button::builder(&dialog)
        .with_id(ID_OK)
        .with_label("&Send")
        .build();
    row.add(
        &send,
        0,
        SizerFlag::All,
        dialog.from_dip_int(crate::GAP) / 2,
    );
    send.set_default();
    cancel_button(&dialog, &row, "Cancel");
    finish(&dialog, sizer);
    emoji.on_click(move |_| {
        if let Some(found) = pick(&dialog) {
            text.write_text(&found);
        }
        text.set_focus();
    });
    text.set_focus();
    let sent = dialog.show_modal() == ID_OK;
    let value = text.get_value().trim().to_string();
    dialog.destroy();
    (sent && !value.is_empty()).then_some(value)
}

/// Finds an emoji by name, such as thumbs or heart, and lets the user
/// choose one; an emoji typed in instead is taken as it is.
pub fn pick(parent: &dyn WxWidget) -> Option<String> {
    let ask = TextEntryDialog::builder(
        parent,
        "Find an emoji by name, such as thumbs, heart or smile. Or type the emoji itself:",
        "Emoji",
    )
    .build();
    if ask.show_modal() != ID_OK {
        return None;
    }
    let query = ask.get_value().unwrap_or_default().trim().to_string();
    if query.is_empty() {
        return None;
    }
    // Typed or pasted as it is: no letters to search for.
    if !query.chars().any(|c| c.is_ascii_alphanumeric()) {
        return Some(query);
    }
    let found = heimdall_core::emoji::search(&query);
    if found.is_empty() {
        MessageDialog::builder(parent, &format!("No emoji is called {query}."), "Emoji")
            .with_style(MessageDialogStyle::OK)
            .build()
            .show_modal();
        return None;
    }
    let rows: Vec<String> = found
        .iter()
        .map(|e| heimdall_core::emoji::described(e))
        .collect();
    let refs: Vec<&str> = rows.iter().map(String::as_str).collect();
    let choose =
        SingleChoiceDialog::builder(parent, &format!("Emoji for {query}:"), "Emoji", &refs).build();
    if choose.show_modal() != ID_OK {
        return None;
    }
    let i = usize::try_from(choose.get_selection()).ok()?;
    found.get(i).map(|e| e.as_str().to_string())
}
