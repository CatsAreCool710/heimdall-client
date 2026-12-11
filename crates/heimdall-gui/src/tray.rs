//! The notification area (system tray), on Windows and on Linux through
//! Ayatana AppIndicator: an icon whose menu
//! shows Heimdall, talks or stops, and quits, for when the window is
//! hidden there. Starting Heimdall again brings the window back too.

use wxdragon::prelude::*;

use crate::{ID_QUIT, ID_TALK, account, action};

/// The icon menu's Show Heimdall.
pub(crate) const ID_TRAY_SHOW: i32 = 1085;

/// The icon: a rounded dark blue square with a white H, drawn here, as
/// the app has no image files.
fn picture() -> Option<Bitmap> {
    const SIZE: u32 = 32;
    let mut rgba = vec![0u8; (SIZE * SIZE * 4) as usize];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let i = ((y * SIZE + x) * 4) as usize;
            // Rounded corners: leave them clear.
            let corner = |c: u32| !(4..=SIZE - 5).contains(&c);
            let (cx, cy) = (corner(x), corner(y));
            if cx && cy {
                let dx = if x < 4 { 4 - x } else { x - (SIZE - 5) };
                let dy = if y < 4 { 4 - y } else { y - (SIZE - 5) };
                if dx * dx + dy * dy > 16 {
                    continue;
                }
            }
            let h = (8..=11).contains(&x) || (20..=23).contains(&x);
            let bar = (14..=17).contains(&y) && (8..=23).contains(&x);
            let in_h = (6..=25).contains(&y) && (h || bar);
            let colour = if in_h { [255, 255, 255] } else { [22, 54, 110] };
            rgba[i..i + 3].copy_from_slice(&colour);
            rgba[i + 3] = 255;
        }
    }
    Bitmap::from_rgba(&rgba, SIZE, SIZE)
}

/// Puts Heimdall's icon in the notification area.
pub(crate) fn make() -> Option<TaskBarIcon> {
    let picture = picture()?;
    let icon = TaskBarIcon::builder()
        .with_icon(picture)
        .with_tooltip("Heimdall")
        .build();
    let mut menu = Menu::builder()
        .append_item(ID_TRAY_SHOW, "&Show Heimdall", "Bring the window back")
        .append_item(
            ID_TALK,
            "&Talk or stop talking",
            "To the selected conversation",
        )
        .append_separator()
        .append_item(ID_QUIT, "&Quit", "Close Heimdall")
        .build();
    icon.set_popup_menu(&mut menu);
    icon.on_menu(|event| {
        let id = event.get_id();
        account::soon(move |app| {
            if id == ID_TRAY_SHOW {
                crate::show_window(app);
            } else {
                action(app, id);
            }
        });
    });
    // A click, or Enter on the icon from the keyboard, brings it back.
    // AppIndicator on Linux has only the menu, which has Show Heimdall.
    #[cfg(windows)]
    icon.on_left_up(|_| account::soon(crate::show_window));
    Some(icon)
}
