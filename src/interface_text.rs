//! Font choices available to the interface. See text_size for the independent
//! size preference and its integration with the platform accessibility size.

use crate::{AppWindow, InterfaceText};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

pub(crate) fn load_fonts(app: &AppWindow) {
    let text = app.global::<InterfaceText>();
    let default_family = app.get_interface_font_family();
    let mut collection = slint::fontique_012::shared_collection();
    let mut installed: Vec<_> = collection
        .family_names()
        .filter(|family| {
            // Android also lists hundreds of script-specific fallback faces
            // and aliases. Offer installed general-purpose text families.
            if cfg!(target_os = "android") {
                matches!(
                    *family,
                    "Roboto"
                        | "Roboto Flex"
                        | "Roboto Condensed"
                        | "Roboto Mono"
                        | "Noto Sans"
                        | "Noto Serif"
                        | "Droid Sans Mono"
                        | "Noto Sans Mono"
                )
            } else {
                !family.is_empty()
                    && !family.contains("Emoji")
                    && !family.contains("Symbol")
                    && *family != default_family.as_str()
            }
        })
        .map(SharedString::from)
        .collect();
    installed.sort_unstable_by(|left, right| left.as_str().cmp(right.as_str()));
    installed.dedup();
    let mut choices = vec![text.get_default_font_label(), text.get_system_font_label()];
    choices.extend(installed);
    text.set_font_options(ModelRc::new(VecModel::from(choices)));
}

pub(crate) fn refresh_font_labels(app: &AppWindow) {
    let text = app.global::<InterfaceText>();
    let options = text.get_font_options();
    if let Some(options) = options.as_any().downcast_ref::<VecModel<SharedString>>() {
        options.set_row_data(0, text.get_default_font_label());
        options.set_row_data(1, text.get_system_font_label());
    }
}

pub(crate) fn font_choice(app: &AppWindow, index: i32) -> Option<SharedString> {
    let text = app.global::<InterfaceText>();
    match index {
        0 => Some(SharedString::default()),
        1 => Some(text.get_system_font_key()),
        _ => text
            .get_font_options()
            .row_data(usize::try_from(index).ok()?),
    }
}

pub(crate) fn apply_font(app: &AppWindow, family: &str) {
    let text = app.global::<InterfaceText>();
    let options = text.get_font_options();
    let index = if family.is_empty() {
        0
    } else if family == text.get_system_font_key().as_str() {
        1
    } else {
        (2..options.row_count())
            .find(|&index| {
                options
                    .row_data(index)
                    .is_some_and(|name| name.as_str() == family)
            })
            .unwrap_or_default()
    };
    text.set_font_index(index as i32);
    text.set_font_family(if index == 0 { "" } else { family }.into());
}
