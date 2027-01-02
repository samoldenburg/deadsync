//! Showdown: which stage this cabinet plays on. Kept in `save/showdown.ini`
//! rather than with the other preferences, so that it can be copied to another
//! cabinet, and so that a shared `deadsync.ini` never holds a stage's key.
use crate::ini::SimpleIni;
use std::fmt;
use std::path::Path;

const SECTION: &str = "Showdown";

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Settings {
    pub enabled: bool,
    /// The stage's page, as opened in a browser:
    /// `https://showdown.arrowcloud.dance/saltysummit`. Empty when not set.
    pub address: String,
    /// What the stage asks of its cabinets. Empty when it asks for nothing.
    pub key: String,
    /// Tells this cabinet from the stage's others, and names it there. The
    /// machine's name when not set.
    pub cabinet: Option<String>,
    /// For trying Showdown out: a realistic autoplay's score counts.
    pub practice: bool,
}

/// Without the key, so that it can't end up in a log.
impl fmt::Debug for Settings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Settings")
            .field("enabled", &self.enabled)
            .field("address", &self.address)
            .field("has_key", &!self.key.is_empty())
            .field("cabinet", &self.cabinet)
            .field("practice", &self.practice)
            .finish()
    }
}

#[must_use]
pub fn load(path: &Path) -> Settings {
    let mut ini = SimpleIni::new();
    // No file is a cabinet that was never set up.
    let _ = ini.load(path);
    read(&ini)
}

/// Writes what the options menu can change. The rest of the file stays as it is.
pub fn save(path: &Path, settings: &Settings) -> std::io::Result<()> {
    let old = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error),
    };
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    deadlib_platform::atomic_write::write_atomic(path, updated(&old, settings).as_bytes())
}

fn updated(old: &str, settings: &Settings) -> String {
    let enabled = if settings.enabled { "1" } else { "0" };
    let values = [
        ("Enabled", enabled),
        ("Address", settings.address.as_str()),
        ("Key", settings.key.as_str()),
    ];
    let header = format!("[{SECTION}]");
    let mut lines: Vec<String> = Vec::new();
    let (mut inside, mut first) = (false, None);
    for line in old.lines() {
        let text = line.trim();
        if text.starts_with('[') {
            inside = text == header;
            if inside && first.is_none() {
                first = Some(lines.len() + 1);
            }
        } else if inside
            && let Some((key, _)) = text.split_once('=')
            && values.iter().any(|(name, _)| *name == key.trim())
        {
            continue;
        }
        lines.push(line.to_owned());
    }
    let at = first.unwrap_or_else(|| {
        lines.push(header);
        lines.len()
    });
    lines.splice(at..at, values.map(|(key, value)| format!("{key}={value}")));
    lines.join("\n") + "\n"
}

fn read(ini: &SimpleIni) -> Settings {
    let value = |key| {
        ini.get(SECTION, key)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    let address = value("Address").unwrap_or_default();
    Settings {
        // A file from before the switch existed is on when it has an address.
        enabled: value("Enabled").map_or(!address.is_empty(), |value| value == "1"),
        address,
        key: value("Key").unwrap_or_default(),
        cabinet: value("Cabinet").or_else(machine_name),
        practice: value("Practice").is_some_and(|value| value == "1"),
    }
}

fn machine_name() -> Option<String> {
    ["COMPUTERNAME", "HOSTNAME"]
        .into_iter()
        .find_map(|name| std::env::var(name).ok())
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Settings {
        let mut ini = SimpleIni::new();
        ini.load_str(text);
        read(&ini)
    }

    #[test]
    fn files_from_before_the_switch_keep_working() {
        assert!(!parse("").enabled);
        assert!(!parse("[Showdown]\nAddress=\nKey=K\n").enabled);
        assert_eq!(
            parse("[Showdown]\nAddress=a/b\nKey= K7 \nCabinet=Left\nPractice=1\n"),
            Settings {
                enabled: true,
                address: "a/b".into(),
                key: "K7".into(),
                cabinet: Some("Left".into()),
                practice: true,
            }
        );
        assert!(!parse("[Showdown]\nEnabled=0\nAddress=a/b\n").enabled);
    }

    #[test]
    fn saving_changes_only_what_the_menu_sets() {
        let old = "; Cab 2\r\n[Showdown]\r\nAddress=a/b\r\nKey=OLD\r\nCabinet=Left\r\nPractice=1\r\n\r\n[Other]\r\nKey=stays\r\n";
        let settings = Settings {
            enabled: false,
            address: "c/d".into(),
            key: "NEW".into(),
            ..parse(old)
        };
        let new = updated(old, &settings);
        assert_eq!(parse(&new), settings);
        assert_eq!(
            new,
            "; Cab 2\n[Showdown]\nEnabled=0\nAddress=c/d\nKey=NEW\nCabinet=Left\nPractice=1\n\n[Other]\nKey=stays\n"
        );
        assert_eq!(updated(&new, &settings), new);
        assert_eq!(
            updated("", &settings),
            "[Showdown]\nEnabled=0\nAddress=c/d\nKey=NEW\n"
        );
    }

    #[test]
    fn the_key_is_never_logged() {
        let settings = parse("[Showdown]\nAddress=a/b\nKey=SECRET\n");
        assert!(!format!("{settings:?}").contains("SECRET"));
    }

    #[test]
    fn a_cabinet_without_a_file_can_be_set_up() {
        let folder = std::env::temp_dir().join(format!("showdown-ini-{}", std::process::id()));
        let path = folder.join("save").join("showdown.ini");
        let settings = Settings {
            enabled: true,
            address: "a/b".into(),
            ..load(&path)
        };
        save(&path, &settings).unwrap();
        assert_eq!(load(&path), settings);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
