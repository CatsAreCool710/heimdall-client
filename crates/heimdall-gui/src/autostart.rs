//! Starting Heimdall when the user logs in. On Windows this is the
//! user's own startup entry, which Settings, Apps, Startup and Task
//! Manager list and can switch off too; on Linux an XDG autostart file,
//! which desktops such as GNOME and KDE run at login. The installer's
//! "Start when I log in" makes the same entry.

use auto_launch::{AutoLaunch, AutoLaunchBuilder, LinuxLaunchMode, WindowsEnableMode};

fn launcher() -> Result<AutoLaunch, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    AutoLaunchBuilder::new()
        .set_app_name("Heimdall")
        .set_app_path(&exe.to_string_lossy())
        .set_windows_enable_mode(WindowsEnableMode::CurrentUser)
        .set_linux_launch_mode(LinuxLaunchMode::XdgAutostart)
        .build()
        .map_err(|e| e.to_string())
}

/// Heimdall starts at login, as the system has it now.
pub fn is_on() -> bool {
    launcher().and_then(|l| l.is_enabled().map_err(|e| e.to_string())) == Ok(true)
}

/// Starts Heimdall at login, or stops it.
pub fn set(on: bool) -> Result<(), String> {
    let l = launcher()?;
    if on { l.enable() } else { l.disable() }.map_err(|e| e.to_string())
}
