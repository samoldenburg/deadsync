//! Simply Love's sounds and icons for Requestline's alert choices.

use deadsync_config::requestline::{RequestlineSound, RequestlineVisual};

pub const REQUESTLINE_CHIME_SFX: &str = "assets/sounds/requestline/chime.ogg";
pub const REQUESTLINE_COIN_SFX: &str = "assets/sounds/requestline/coin.ogg";
pub const REQUESTLINE_DINGDONG_SFX: &str = "assets/sounds/requestline/dingdong.ogg";
pub const REQUESTLINE_POP_SFX: &str = "assets/sounds/requestline/pop.ogg";
pub const REQUESTLINE_SELECTOR_SFX: &str = "assets/sounds/requestline/selector.ogg";

/// The new-request sound, or `None` for Off.
#[must_use]
pub const fn sound_path(sound: RequestlineSound) -> Option<&'static str> {
    match sound {
        RequestlineSound::Off => None,
        RequestlineSound::Coin => Some(REQUESTLINE_COIN_SFX),
        RequestlineSound::Chime => Some(REQUESTLINE_CHIME_SFX),
        RequestlineSound::DingDong => Some(REQUESTLINE_DINGDONG_SFX),
        RequestlineSound::Pop => Some(REQUESTLINE_POP_SFX),
        RequestlineSound::Selector => Some(REQUESTLINE_SELECTOR_SFX),
    }
}

/// The emoji on the new-request popup, or `None` for Off. All five are in
/// the bitmap emoji font.
#[must_use]
pub const fn popup_icon(visual: RequestlineVisual) -> Option<&'static str> {
    match visual {
        RequestlineVisual::Off => None,
        RequestlineVisual::Notes => Some("\u{1F3B5}"),
        RequestlineVisual::Ticket => Some("\u{1F39F}"),
        RequestlineVisual::Disc => Some("\u{1F4BF}"),
        RequestlineVisual::Bell => Some("\u{1F514}"),
        RequestlineVisual::Radio => Some("\u{1F4FB}"),
    }
}

/// The pending-requests chip's icon: the popup's, or a note while the popup
/// is off.
#[must_use]
pub const fn chip_icon(visual: RequestlineVisual) -> &'static str {
    match popup_icon(visual) {
        Some(icon) => icon,
        None => "\u{1F3B5}",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_choice_but_off_has_a_sound_and_an_icon() {
        assert!(RequestlineSound::ALL[1..].iter().all(|s| sound_path(*s).is_some()));
        assert!(RequestlineVisual::ALL[1..].iter().all(|v| popup_icon(*v).is_some()));
    }
}
