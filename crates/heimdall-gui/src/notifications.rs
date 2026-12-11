//! Desktop notifications: a message, a reaction to yours, a nudge, a
//! contact request or an invitation, while Heimdall's window is not in
//! front. Windows shows them as toasts, Linux through the desktop's
//! notification service. They make no sound: Heimdall's own sounds play.

/// Who the notifications come from, as Windows knows the app.
#[cfg(windows)]
const APP_ID: &str = "Heimdall.PushToTalk";

/// Tells Windows the app's name for its notifications, under the user's
/// own settings, so they say Heimdall. The uninstaller takes it away.
pub fn register() {
    #[cfg(windows)]
    {
        use winreg::RegKey;
        use winreg::enums::HKEY_CURRENT_USER;
        let path = format!(r"Software\Classes\AppUserModelId\{APP_ID}");
        match RegKey::predef(HKEY_CURRENT_USER).create_subkey(path) {
            Ok((key, _)) => {
                if let Err(e) = key.set_value("DisplayName", &"Heimdall") {
                    tracing::debug!("could not name the app for notifications: {e}");
                }
            }
            Err(e) => tracing::debug!("could not register the app for notifications: {e}"),
        }
    }
}

/// Shows one, away from the UI thread: the desktop's service may be slow
/// to answer, or missing.
pub fn show(title: &str, body: &str) {
    let (title, body) = (title.to_string(), body.to_string());
    // The desktop's service reads the body as markup: what others wrote
    // must not become a link, or a picture fetched from anywhere.
    #[cfg(target_os = "linux")]
    let body = quick_xml::escape::escape(body.as_str()).into_owned();
    std::thread::spawn(move || {
        let mut n = notify_rust::Notification::new();
        n.summary(&title).body(&body).appname("Heimdall");
        #[cfg(windows)]
        n.app_id(APP_ID);
        if let Err(e) = n.show() {
            tracing::debug!("a notification could not be shown: {e}");
        }
    });
}
