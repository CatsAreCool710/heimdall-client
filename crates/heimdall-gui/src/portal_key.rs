//! The global talk key under Wayland, where no program may watch keys
//! for itself: the desktop's GlobalShortcuts portal asks the person which
//! key to use, then says when it goes down and up. Supported by KDE
//! Plasma, GNOME 48 and later, Hyprland and others; where the desktop
//! has none, the compositor's own key bindings can run
//! `heimdall-cli talk on` and `heimdall-cli talk off` instead.

use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
use futures_util::StreamExt;
use tokio::sync::mpsc;

/// The shortcut's id with the desktop.
const TALK: &str = "talk";

/// Whether this is a Wayland session, where only the portal gives global
/// keys (an X11 key grab sees only keys typed into X11 windows).
pub fn wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
        || std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v == "wayland")
}

/// What the portal says, from its own thread.
pub enum Note {
    /// The key is set: the desktop's words for it, if it gave any.
    Bound(String),
    /// The talk key went down (true) or up.
    Pressed(bool),
    /// The portal is not there, or refused.
    Failed(String),
}

/// A session with the portal: dropped, it ends, and the key is let go.
pub struct PortalKey {
    configure: mpsc::UnboundedSender<()>,
}

impl PortalKey {
    /// Asks the desktop to show its settings for the key, to change it.
    pub fn configure(&self) {
        let _ = self.configure.send(());
    }
}

/// Opens a session and binds the talk key: the first time, the desktop
/// asks which key. `note` is called on the portal's thread.
pub fn start(note: impl Fn(Note) + Send + 'static) -> PortalKey {
    let (tx, rx) = mpsc::unbounded_channel();
    std::thread::Builder::new()
        .name("portal-key".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(r) => r,
                Err(e) => return note(Note::Failed(e.to_string())),
            };
            if let Err(e) = runtime.block_on(run(&note, rx)) {
                tracing::info!("global shortcuts portal: {e}");
                note(Note::Failed(e.to_string()));
            }
        })
        .ok();
    PortalKey { configure: tx }
}

async fn run(
    note: &impl Fn(Note),
    mut configure: mpsc::UnboundedReceiver<()>,
) -> Result<(), ashpd::Error> {
    let portal = GlobalShortcuts::new().await?;
    let session = portal.create_session().await?;
    let shortcut = NewShortcut::new(TALK, "Talk in Heimdall (hold to talk)");
    let bound = portal
        .bind_shortcuts(&session, &[shortcut], None)
        .await?
        .response()?;
    note(Note::Bound(trigger(bound.shortcuts())));
    let mut down = portal.receive_activated().await?;
    let mut up = portal.receive_deactivated().await?;
    let mut changed = portal.receive_shortcuts_changed().await?;
    loop {
        tokio::select! {
            Some(a) = down.next() => if a.shortcut_id() == TALK {
                note(Note::Pressed(true));
            },
            Some(d) = up.next() => if d.shortcut_id() == TALK {
                note(Note::Pressed(false));
            },
            Some(c) = changed.next() => note(Note::Bound(trigger(c.shortcuts()))),
            asked = configure.recv() => match asked {
                Some(()) => {
                    if let Err(e) = portal.configure_shortcuts(&session, None, None).await {
                        note(Note::Failed(e.to_string()));
                    }
                }
                // Dropped: the session ends.
                None => break,
            },
        }
    }
    session.close().await
}

/// The desktop's words for the talk key.
fn trigger(shortcuts: &[ashpd::desktop::global_shortcuts::Shortcut]) -> String {
    shortcuts
        .iter()
        .find(|s| s.id() == TALK)
        .map(|s| s.trigger_description().to_string())
        .unwrap_or_default()
}
