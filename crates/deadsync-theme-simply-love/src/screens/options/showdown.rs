//! Showdown rows inside ArrowCloud Options: the on/off switch, the stage's
//! address and key, both typed on a keyboard, and a read-only status line.
use super::*;
use crate::screens::components::shared::showdown_status;
use deadsync_config::showdown::Settings;
use deadsync_score::showdown::Status;

/// What an empty address starts from: only the stage's name is left to type.
const HOSTED: &str = "https://showdown.arrowcloud.dance/";
const MAX_ADDRESS: usize = 200;
const MAX_KEY: usize = 64;
/// How much of a key shows while it is typed, to check it by. The menu may be
/// on a stream.
const KEY_SHOWN: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Field {
    Address,
    Key,
}

#[derive(Clone, Debug)]
pub(super) struct Entry {
    field: Field,
    text: String,
    invalid: bool,
}

fn effect(state: &State) -> ThemeEffect {
    ThemeEffect::Runtime(crate::SimplyLoveRuntimeRequest::Online(
        crate::SimplyLoveOnlineRequest::Showdown(state.showdown.clone()),
    ))
}

/// Shell hands Options the settings and the latest status each frame it is open.
pub fn sync_showdown(state: &mut State, settings: &Settings, status: Status) {
    if state.showdown != *settings {
        state.showdown.clone_from(settings);
        let sub = &mut state.sub[SubmenuKind::ArrowCloud];
        for indices in [&mut sub.choice_indices, &mut sub.cursor_indices] {
            set_choice_by_id(
                indices,
                ARROWCLOUD_OPTIONS_ROWS,
                SubRowId::ShowdownEnabled,
                yes_no_choice_index(settings.enabled),
            );
        }
        clear_render_cache(state);
    }
    if state.showdown_status != status {
        state.showdown_status = status;
        clear_render_cache(state);
    }
}

pub(super) fn set_showdown_enabled(state: &mut State, enabled: bool) -> ThemeEffect {
    state.showdown.enabled = enabled;
    effect(state)
}

/// What a Showdown row shows as its value, for the rows that are not a choice.
pub(super) fn showdown_row_text(state: &State, row: SubRowId) -> Option<Arc<str>> {
    let set = |key| tr("OptionsShowdown", key);
    Some(match row {
        SubRowId::ShowdownAddress if state.showdown.address.is_empty() => set("PressStart"),
        SubRowId::ShowdownAddress => {
            let address = state.showdown.address.as_str();
            address.strip_prefix("https://").unwrap_or(address).into()
        }
        SubRowId::ShowdownKey if state.showdown.key.is_empty() => set("PressStart"),
        SubRowId::ShowdownKey => masked(&state.showdown.key).into(),
        SubRowId::ShowdownStatus => showdown_status::status_label(&state.showdown_status),
        _ => return None,
    })
}

/// Only its end, so that two cabinets' keys can be compared.
fn masked(key: &str) -> String {
    let hidden = key.chars().count().saturating_sub(KEY_SHOWN);
    key.chars()
        .enumerate()
        .map(|(at, ch)| if at < hidden { '*' } else { ch })
        .collect()
}

/// Opens the editor when `row` is one that is typed.
pub(super) fn begin_showdown_entry(state: &mut State, row: SubRowId) -> bool {
    let (field, text) = match row {
        SubRowId::ShowdownAddress if state.showdown.address.is_empty() => {
            (Field::Address, HOSTED.to_owned())
        }
        SubRowId::ShowdownAddress => (Field::Address, state.showdown.address.clone()),
        SubRowId::ShowdownKey => (Field::Key, state.showdown.key.clone()),
        _ => return false,
    };
    queue_sfx(state, "assets/sounds/start.ogg");
    clear_navigation_holds(state);
    state.showdown_entry = Some(Entry {
        field,
        text,
        invalid: false,
    });
    true
}

fn finish_entry(state: &mut State, save: bool) -> ThemeEffect {
    let Some(entry) = &mut state.showdown_entry else {
        return ThemeEffect::None;
    };
    if save
        && entry.field == Field::Address
        && !entry.text.is_empty()
        && deadsync_online::showdown::Stage::new(&entry.text, None).is_err()
    {
        entry.invalid = true;
        return ThemeEffect::None;
    }
    let entry = state.showdown_entry.take();
    clear_navigation_holds(state);
    clear_render_cache(state);
    let Some(entry) = entry.filter(|_| save) else {
        return ThemeEffect::None;
    };
    match entry.field {
        Field::Address => state.showdown.address = entry.text,
        Field::Key => state.showdown.key = entry.text,
    }
    effect(state)
}

/// Pads and menu buttons only finish an entry; typing is the keyboard's.
pub(super) fn handle_showdown_input(state: &mut State, ev: &InputEvent) -> Option<ThemeEffect> {
    state.showdown_entry.as_ref()?;
    Some(match ev.action {
        VirtualAction::p1_start | VirtualAction::p2_start if ev.pressed => {
            finish_entry(state, true)
        }
        VirtualAction::p1_back | VirtualAction::p2_back if ev.pressed => finish_entry(state, false),
        _ => ThemeEffect::None,
    })
}

pub(super) fn handle_showdown_key(
    state: &mut State,
    key: Option<&RawKeyboardEvent>,
    text: Option<&str>,
    effects: &mut Vec<ThemeEffect>,
) -> bool {
    let Some(entry) = &mut state.showdown_entry else {
        return false;
    };
    if let Some(key) = key.filter(|key| key.pressed) {
        match key.code {
            KeyCode::Enter | KeyCode::NumpadEnter if !key.repeat => {
                effects.push(finish_entry(state, true));
                return true;
            }
            KeyCode::Escape if !key.repeat => {
                effects.push(finish_entry(state, false));
                return true;
            }
            KeyCode::Backspace => {
                entry.text.pop();
                entry.invalid = false;
            }
            KeyCode::Delete => {
                entry.text.clear();
                entry.invalid = false;
            }
            _ => {}
        }
    }
    let max = match entry.field {
        Field::Address => MAX_ADDRESS,
        Field::Key => MAX_KEY,
    };
    for ch in text.unwrap_or_default().chars().filter(char::is_ascii_graphic) {
        if entry.text.len() < max {
            entry.text.push(ch);
            entry.invalid = false;
        }
    }
    true
}

pub(super) fn push_showdown_entry(actors: &mut Vec<Actor>, state: &State) {
    let Some(entry) = &state.showdown_entry else {
        return;
    };
    let (title, text, help) = match entry.field {
        Field::Address => ("AddressTitle", entry.text.clone(), "AddressEntryHelp"),
        Field::Key => ("KeyTitle", masked(&entry.text), "KeyEntryHelp"),
    };
    let help = if entry.invalid { "InvalidAddress" } else { help };
    push_text_entry(
        actors,
        tr("OptionsShowdown", title),
        &text,
        tr("OptionsShowdown", help),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(settings: &Settings) -> State {
        let mut state = super::super::tests::init();
        sync_showdown(&mut state, settings, Status::Connecting);
        state.view = OptionsView::Submenu(SubmenuKind::ArrowCloud);
        state
    }

    fn visible(state: &State) -> Vec<SubRowId> {
        submenu_visible_row_indices(state, SubmenuKind::ArrowCloud, ARROWCLOUD_OPTIONS_ROWS)
            .into_iter()
            .map(|i| ARROWCLOUD_OPTIONS_ROWS[i].id)
            .collect()
    }

    fn sent(effect: &ThemeEffect) -> Option<&Settings> {
        match effect {
            ThemeEffect::Runtime(crate::SimplyLoveRuntimeRequest::Online(
                crate::SimplyLoveOnlineRequest::Showdown(settings),
            )) => Some(settings),
            _ => None,
        }
    }

    fn type_text(state: &mut State, text: &str) {
        assert!(handle_showdown_key(state, None, Some(text), &mut Vec::new()));
    }

    #[test]
    fn the_switch_shows_and_hides_the_other_rows() {
        let mut state = state(&Settings::default());
        let rest = [
            SubRowId::ShowdownAddress,
            SubRowId::ShowdownKey,
            SubRowId::ShowdownStatus,
        ];
        assert!(visible(&state).contains(&SubRowId::ShowdownEnabled));
        assert!(rest.iter().all(|row| !visible(&state).contains(row)));

        state.sub_selected = visible(&state)
            .iter()
            .position(|row| *row == SubRowId::ShowdownEnabled)
            .unwrap();
        let effect =
            apply_submenu_choice_delta(&mut state, &AssetManager::<()>::new(), 1, NavWrap::Wrap)
                .unwrap();
        assert!(sent(&effect).unwrap().enabled);
        assert!(rest.iter().all(|row| visible(&state).contains(row)));
    }

    #[test]
    fn settings_from_the_file_reach_the_rows() {
        let mut state = state(&Settings {
            enabled: true,
            address: "https://showdown.arrowcloud.dance/saltysummit".into(),
            key: "ACDEFGHJKMNP".into(),
            ..Settings::default()
        });
        assert!(visible(&state).contains(&SubRowId::ShowdownKey));
        let text = |state: &State, row| showdown_row_text(state, row).unwrap();
        assert_eq!(
            &*text(&state, SubRowId::ShowdownAddress),
            "showdown.arrowcloud.dance/saltysummit"
        );
        assert_eq!(&*text(&state, SubRowId::ShowdownKey), "**********NP");
        let settings = state.showdown.clone();
        let code = "K7F3A".to_owned();
        sync_showdown(&mut state, &settings, Status::Connected { code });
        assert!(text(&state, SubRowId::ShowdownStatus).contains("K7F3A"));
    }

    #[test]
    fn an_address_is_typed_checked_and_saved() {
        let mut state = state(&Settings::default());
        assert!(begin_showdown_entry(&mut state, SubRowId::ShowdownAddress));
        // The hosted server without a stage is not an address yet.
        assert!(sent(&finish_entry(&mut state, true)).is_none());
        assert!(state.showdown_entry.as_ref().unwrap().invalid);
        type_text(&mut state, "salty summit\n");
        let effect = finish_entry(&mut state, true);
        assert_eq!(
            sent(&effect).unwrap().address,
            "https://showdown.arrowcloud.dance/saltysummit"
        );
        assert!(state.showdown_entry.is_none());
    }

    #[test]
    fn a_key_is_kept_as_typed_and_can_be_left_alone() {
        let mut state = state(&Settings {
            key: "OLD".into(),
            ..Settings::default()
        });
        assert!(begin_showdown_entry(&mut state, SubRowId::ShowdownKey));
        type_text(&mut state, "xyz");
        assert!(sent(&finish_entry(&mut state, false)).is_none());
        assert_eq!(state.showdown.key, "OLD");
        begin_showdown_entry(&mut state, SubRowId::ShowdownKey);
        state.showdown_entry.as_mut().unwrap().text.clear();
        type_text(&mut state, "A7c");
        assert_eq!(sent(&finish_entry(&mut state, true)).unwrap().key, "A7c");
    }
}
