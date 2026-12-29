//! What the file of a service, or of its socket, says of it, by systemd's grammar.

/// What the list needs of a unit's file.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Unit {
    /// On one line, without control characters.
    pub(super) description: Option<String>,
    /// It does one thing and ends (`Type=oneshot`).
    pub(super) one_shot: bool,
    /// It says what it is started with, once enabled.
    pub(super) installable: bool,
}

/// Reads `text`: of a value given twice the last one counts, an empty one
/// takes back those before it.
pub(super) fn parse(text: &str) -> Unit {
    let mut unit = Unit::default();
    let mut section = String::new();
    let (mut wanted, mut required) = (false, false);
    for line in logical_lines(text) {
        let line = line.trim();
        if let Some(name) = line
            .strip_prefix('[')
            .and_then(|line| line.strip_suffix(']'))
        {
            name.clone_into(&mut section);
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match (section.as_str(), key.trim_end()) {
            ("Unit", "Description") => unit.description = shown(value),
            ("Service", "Type") => unit.one_shot = value == "oneshot",
            ("Install", "WantedBy") => wanted = !value.is_empty(),
            ("Install", "RequiredBy") => required = !value.is_empty(),
            _ => {}
        }
    }
    unit.installable = wanted || required;
    unit
}

/// The lines of `text`, one ended by a backslash joined to the next by a
/// space; a comment, even among them, is left out.
fn logical_lines(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut open: Option<String> = None;
    for line in text.lines() {
        if line.trim_start().starts_with(['#', ';']) {
            continue;
        }
        let mut whole = open.take().unwrap_or_default();
        if let Some(cut) = line.strip_suffix('\\') {
            whole.push_str(cut);
            whole.push(' ');
            open = Some(whole);
        } else {
            whole.push_str(line);
            lines.push(whole);
        }
    }
    lines.extend(open);
    lines
}

fn shown(value: &str) -> Option<String> {
    let text: String = value
        .chars()
        .filter(|character| !character.is_control())
        .collect();
    Some(text).filter(|text| !text.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_service_says_its_name_its_kind_and_what_starts_it() {
        assert_eq!(
            parse(
                "# A comment\n[Unit]\nDescription = MySQL \u{1b}Community\\\n; between\n  Server\n\
                 [Service]\nType=notify\nDescription=not here\n[Install]\nWantedBy=multi-user.target\n"
            ),
            Unit {
                description: Some("MySQL Community   Server".to_owned()),
                one_shot: false,
                installable: true,
            }
        );
        assert!(parse("[Service]\nType=oneshot\n").one_shot);
        assert!(parse("[Install]\nRequiredBy=a.target\n").installable);
    }

    #[test]
    fn the_last_value_counts_and_a_key_only_in_its_section() {
        let unit = parse(
            "[Unit]\nDescription=\nWantedBy=a.target\nType=oneshot\n\
             [Service]\nType=oneshot\nType=simple\n\
             [Install]\nWantedBy=a.target\nWantedBy=\nAlias=b.service\n",
        );
        assert_eq!(unit, Unit::default());
    }
}
