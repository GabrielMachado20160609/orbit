//! Messages of the Flow runner. English is the source text; an app with its own catalog can
//! register a translation with [`set_localizer`].

use std::fmt::Display;
use std::sync::OnceLock;

/// Maps an English template to the text in the language in use.
pub type Localizer = fn(&'static str) -> &'static str;

static LOCALIZER: OnceLock<Localizer> = OnceLock::new();

/// Register the translation of the runner messages. Only the first call counts.
pub fn set_localizer(localizer: Localizer) {
    let _ = LOCALIZER.set(localizer);
}

pub(crate) fn tr(en: &'static str) -> &'static str {
    LOCALIZER.get().map_or(en, |localize| localize(en))
}

/// [`tr`] with `{name}` fields filled in.
pub(crate) fn trf(en: &'static str, args: &[(&str, &dyn Display)]) -> String {
    orbit_core::i18n::fill(tr(en), args)
}
