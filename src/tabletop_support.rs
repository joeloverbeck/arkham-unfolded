//! Artwork settings and text shared by the scenario presentation.
pub(crate) mod asset_settings;
pub(crate) mod symbols;
pub(crate) fn readable_text(value: String) -> String {
    value
        .replace(['−', '–'], "-")
        .replace('§', "section ")
        .replace('·', " / ")
        .replace('×', "x")
        .replace('—', " - ")
        .replace(['→', '▸'], ">")
        .replace('▾', "v")
        .replace('←', "<")
        .replace('…', "...")
}

/// `value` in the characters the interface's text face draws, which are printable
/// ASCII: the spelling of [`readable_text`], typographic quotes, apostrophes,
/// dashes and spaces as their plain forms, invisible joiners dropped, and any other
/// character the face lacks as `?`. For text the table does not author, such as
/// what players say at the table (#209, S2).
pub(crate) fn drawable_text(value: &str) -> String {
    unfolded_tabletop::drawable_text::ascii(&readable_text(value.to_owned()))
}
