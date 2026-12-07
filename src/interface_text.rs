//! Interface typography. Every rem size in the interface and the
//! standard widgets follow the window's default font size, so the chosen step
//! multiplies the system's own text size there. At the default step the
//! window leaves that size unset and keeps following the system as it
//! changes. Message zoom and the composer's text size stay separate.

use crate::{AppWindow, InterfaceText};
use flectar_mail_core::models::InterfaceTextSize;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

pub(crate) fn load_fonts(app: &AppWindow) {
    let text = app.global::<InterfaceText>();
    let mut collection = slint::fontique_012::shared_collection();
    let bundled = crate::compose_editor::UI_FONT_FAMILY;
    let mut installed: Vec<_> = collection
        .family_names()
        .filter(|family| !family.is_empty() && *family != bundled)
        .map(SharedString::from)
        .collect();
    installed.sort_unstable_by(|left, right| left.as_str().cmp(right.as_str()));
    installed.dedup();
    let mut choices = vec![text.get_system_font_label(), bundled.into()];
    choices.extend(installed);
    text.set_font_options(ModelRc::new(VecModel::from(choices)));
}

pub(crate) fn refresh_system_label(app: &AppWindow) {
    let text = app.global::<InterfaceText>();
    let options = text.get_font_options();
    if let Some(options) = options.as_any().downcast_ref::<VecModel<SharedString>>() {
        options.set_row_data(0, text.get_system_font_label());
    }
}

pub(crate) fn apply_font(app: &AppWindow, family: &str) {
    let text = app.global::<InterfaceText>();
    let options = text.get_font_options();
    let index = if family.is_empty() {
        0
    } else {
        (1..options.row_count())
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

/// Show the interface at `size`.
pub(crate) fn apply_size(app: &AppWindow, size: InterfaceTextSize) {
    app.global::<InterfaceText>().set_size(size.as_str().into());
    // Unset, the window resolves rem to the system's text size, which is the
    // size to scale.
    app.set_interface_text_size(0.0);
    let factor = size.factor();
    if factor != 1.0 {
        let system = app.get_base_text_size();
        app.set_interface_text_size(system * factor);
    }
}

/// Scale the system's text size again. It may have changed while the app was
/// away, and a chosen step holds the size it scaled. UI thread only.
#[cfg(mobile)]
pub(crate) fn refresh(app: &AppWindow) {
    let size =
        InterfaceTextSize::parse(&app.global::<InterfaceText>().get_size()).unwrap_or_default();
    if size != InterfaceTextSize::Default {
        apply_size(app, size);
    }
}
