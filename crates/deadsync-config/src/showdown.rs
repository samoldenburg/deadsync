//! Showdown: which stage this cabinet plays on, from `save/showdown.ini`. Only
//! read, never written. Without the file there is no Showdown.
use crate::ini::SimpleIni;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stage {
    /// The stage's page, as opened in a browser:
    /// `https://showdown.arrowcloud.dance/saltysummit`.
    pub address: String,
    /// What the stage asks of its cabinets. A server may ask for nothing.
    pub key: Option<String>,
    /// Tells this cabinet from the stage's others, and names it there. The
    /// machine's name when not set.
    pub cabinet: Option<String>,
    /// For trying Showdown out: a song on autoplay gets a pretend score.
    pub practice: bool,
}

#[must_use]
pub fn load(path: &Path) -> Option<Stage> {
    let mut ini = SimpleIni::new();
    ini.load(path).ok()?;
    read(&ini)
}

fn read(ini: &SimpleIni) -> Option<Stage> {
    let value = |key| {
        ini.get("Showdown", key)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    Some(Stage {
        address: value("Address")?,
        key: value("Key"),
        cabinet: value("Cabinet").or_else(machine_name),
        practice: value("Practice").is_some_and(|value| value == "1"),
    })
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

    fn parse(text: &str) -> Option<Stage> {
        let mut ini = SimpleIni::new();
        ini.load_str(text);
        read(&ini)
    }

    #[test]
    fn a_stage_needs_only_an_address() {
        assert_eq!(parse(""), None);
        assert_eq!(parse("[Showdown]\nAddress=\nKey=K\n"), None);
        let stage = parse("[Showdown]\nAddress=http://10.0.0.5:8787/salty\n").unwrap();
        assert_eq!((stage.key, stage.practice), (None, false));
        assert_eq!(
            parse("[Showdown]\nAddress=a/b\nKey= K7 \nCabinet=Left\nPractice=1\n"),
            Some(Stage {
                address: "a/b".into(),
                key: Some("K7".into()),
                cabinet: Some("Left".into()),
                practice: true,
            })
        );
    }
}
