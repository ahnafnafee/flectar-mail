use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, PlatformError, WindowAdapter};
use slint::{ComponentHandle, Model};
use std::rc::Rc;

slint::slint! {
    #[edition = "1.19"]
    import { Palette } from "std-widgets.slint";
    import { M3 } from "../../../ui/looks/material/m3.slint";
    import { ThemeCatalog } from "../../../ui/theme-catalog.slint";
    export { AppTheme, M3 } from "../../../ui/looks/material/m3.slint";
    export { ThemeCatalog } from "../../../ui/theme-catalog.slint";

    export component MaterialPaletteHarness inherits Window {
        callback select-dark(bool);
        select-dark(dark) => { Palette.color-scheme = dark ? ColorScheme.dark : ColorScheme.light; }
        out property <float> button-contrast: ThemeCatalog.contrast(M3.primary, M3.on-primary);
        out property <float> error-contrast: ThemeCatalog.contrast(M3.error, M3.on-error);
        out property <float> selected-contrast: ThemeCatalog.contrast(M3.secondary-container, M3.on-secondary-container);
    }
}

struct Headless;

impl Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer))
    }
}

#[test]
fn material_resolves_every_saved_palette_in_both_schemes() {
    slint::platform::set_platform(Box::new(Headless)).unwrap();
    let ui = MaterialPaletteHarness::new().unwrap();
    let theme = ui.global::<AppTheme>();
    let roles = ui.global::<M3>();
    let catalog = ui.global::<ThemeCatalog>();
    theme.set_custom_light_primary(slint::Color::from_rgb_u8(11, 107, 191));
    theme.set_custom_dark_primary(slint::Color::from_rgb_u8(153, 180, 215));

    for dark in [false, true] {
        ui.invoke_select_dark(dark);
        assert_eq!(roles.get_dark(), dark);
        for palette in [
            catalog.get_flectar(),
            catalog.get_material(),
            catalog.get_accessibility(),
            catalog.get_community(),
        ] {
            for preset in palette.iter() {
                theme.set_preset(preset.id.clone());
                let expected = if preset.id == "custom" {
                    if dark {
                        theme.get_custom_dark_primary()
                    } else {
                        theme.get_custom_light_primary()
                    }
                } else {
                    catalog
                        .invoke_foundation(preset.id.clone(), dark, theme.get_system_accent())
                        .primary
                };
                assert_eq!(roles.get_primary(), expected, "palette {}", preset.id);
                assert!(ui.get_button_contrast() >= 4.5, "palette {}", preset.id);
                assert!(ui.get_error_contrast() >= 4.5, "palette {}", preset.id);
                assert!(ui.get_selected_contrast() >= 4.5, "palette {}", preset.id);
            }
        }
    }

    theme.set_preset("material-you".into());
    let primary = roles.get_primary();
    theme.set_system_accent(slint::Color::from_rgb_u8(21, 96, 56));
    assert_ne!(roles.get_primary(), primary);
    let surface = roles.get_surface();
    theme.set_surface_tint("strong".into());
    assert_ne!(roles.get_surface(), surface);
    let old_outline = roles.get_outline_variant();
    theme.set_contrast("high".into());
    assert_ne!(roles.get_outline_variant(), old_outline);
    let previous_primary = roles.get_primary();
    theme.set_accent_override(slint::Color::from_rgb_u8(192, 77, 23));
    assert_ne!(roles.get_primary(), previous_primary);
    assert_eq!(roles.get_primary().to_argb_u8().alpha, 255);
}
