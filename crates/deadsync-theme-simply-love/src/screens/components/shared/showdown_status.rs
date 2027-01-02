//! What a Showdown connection status means, as the title screen and Options'
//! Showdown Status row both say it.
use crate::i18n::{tr, tr_fmt};
use deadsync_score::showdown::Status;
use std::sync::Arc;

#[must_use]
pub fn status_label(status: &Status) -> Arc<str> {
    let key = match status {
        Status::Connected { code } => {
            return tr_fmt("OptionsShowdown", "StatusConnected", &[("code", code.as_str())]);
        }
        Status::Off => return tr("Common", "Off"),
        Status::NoAddress => "StatusNoAddress",
        Status::BadAddress => "StatusBadAddress",
        Status::Connecting => "StatusConnecting",
        Status::BadKey => "StatusBadKey",
        Status::NoStage => "StatusNoStage",
        Status::Unreachable => "StatusUnreachable",
    };
    tr("OptionsShowdown", key)
}
