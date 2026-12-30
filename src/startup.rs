//! Starting with Windows, through the same registry key Task Manager's startup list shows.

use windows_registry::CURRENT_USER;

/// Passed at sign-in, so that Soundflux starts in the notification area.
pub const IN_TRAY: &str = "--tray";

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Where Task Manager notes that the user switched an entry off: an odd first byte.
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const NAME: &str = if cfg!(test) {
    "Soundflux test"
} else {
    "Soundflux"
};

pub fn enabled() -> bool {
    let listed = CURRENT_USER.open(RUN).and_then(|key| key.get_string(NAME));
    let switched_off = CURRENT_USER
        .open(APPROVED)
        .and_then(|key| key.get_value(NAME))
        .is_ok_and(|value| value.first().is_some_and(|byte| byte & 1 == 1));
    listed.is_ok() && !switched_off
}

pub fn set(on: bool) -> windows_registry::Result<()> {
    let run = CURRENT_USER.create(RUN)?;
    if !on {
        return run.remove_value(NAME);
    }
    let exe = std::env::current_exe().unwrap_or_default();
    run.set_string(NAME, format!("\"{}\" {IN_TRAY}", exe.display()))?;
    // Missing unless Task Manager was used, and then it must not win over this.
    let _ = CURRENT_USER.create(APPROVED)?.remove_value(NAME);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_on_and_off() {
        set(true).unwrap();
        assert!(enabled());
        let command = CURRENT_USER.open(RUN).unwrap().get_string(NAME).unwrap();
        assert!(
            command.starts_with('"') && command.ends_with("\" --tray"),
            "{command}"
        );
        set(false).unwrap();
        assert!(!enabled());
    }
}
