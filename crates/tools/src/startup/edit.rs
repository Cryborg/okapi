//! Turning a file off or on, from text to text: only the keys that say it
//! change, every other byte stays.

use okapi_platform::{DesktopEntry, DesktopLine, desktop_lines};

/// `text`, a `.desktop` file, said on or off by `Hidden`, which every
/// session manager reads. Turned on, it loses GNOME's own key too when
/// `without_gnome_key`.
pub(super) fn with_state(text: &str, enabled: bool, without_gnome_key: bool) -> String {
    let mut edited = String::with_capacity(text.len());
    let mut said = enabled;
    for (whole, line) in desktop_lines(text) {
        if let DesktopLine::EntryKey { key, .. } = line
            && (key == DesktopEntry::HIDDEN_KEY
                || (enabled && without_gnome_key && key == DesktopEntry::GNOME_ENABLED_KEY))
        {
            continue;
        }
        edited.push_str(whole);
        if !said && line == DesktopLine::EntryHeader {
            said = true;
            let end = if whole.ends_with("\r\n") {
                "\r\n"
            } else {
                "\n"
            };
            if !whole.ends_with('\n') {
                edited.push_str(end);
            }
            edited.push_str(DesktopEntry::HIDDEN_KEY);
            edited.push_str("=true");
            edited.push_str(end);
        }
    }
    edited
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_is_said_once_in_the_entry_s_group_and_nothing_else_moves() {
        for hidden in [
            "",
            "Hidden=false\n",
            "Hidden=true\n",
            " Hidden = false \nHidden=true\n",
        ] {
            let text = format!(
                "# note\n[Desktop Entry]\nName=A\n{hidden}Name[fr]=É\n\n[Desktop Action x]\nHidden=false\n"
            );
            assert_eq!(
                with_state(&text, false, false),
                "# note\n[Desktop Entry]\nHidden=true\nName=A\nName[fr]=É\n\n[Desktop Action x]\nHidden=false\n",
                "{hidden}"
            );
        }
    }

    #[test]
    fn off_then_on_gives_the_file_back_byte_for_byte() {
        for text in [
            "[Desktop Entry]\r\nName=A\r\n#Hidden=true\r\nExec=a",
            // As Claude writes its own.
            "[Desktop Entry]\nType=Application\nX-GNOME-Autostart-enabled=true\nName=Claude\n",
            "\n[Other]\nHidden=true\n[Desktop Entry]\nName=A\n",
        ] {
            let off = with_state(text, false, false);
            assert_ne!(off, text);
            assert_eq!(with_state(&off, true, false), text);
        }
        assert!(with_state("[Desktop Entry]\r\n", false, false).ends_with("Hidden=true\r\n"));
    }

    #[test]
    fn on_drops_gnome_s_key_only_where_asked() {
        let text = "[Desktop Entry]\nX-GNOME-Autostart-enabled=false\nHidden=true\nName=A\n";
        assert_eq!(with_state(text, true, true), "[Desktop Entry]\nName=A\n");
        assert_eq!(
            with_state(text, true, false),
            "[Desktop Entry]\nX-GNOME-Autostart-enabled=false\nName=A\n"
        );
    }
}
