use i_slint_core::accessibility::AccessibleStringProperty;
use i_slint_core::item_tree::ItemRc;
use i_slint_core::window::WindowInner;
use slint::platform::{
    Platform, PointerEventButton, WindowAdapter, WindowEvent,
    software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
};
use slint::{Color, ComponentHandle, Rgb8Pixel};
use std::{cell::Cell, ops::ControlFlow, rc::Rc};

slint::slint! {
    #[edition = "1.19"]
    #[library_path(look) = "ui/looks/flectar"]
    import { Palette } from "std-widgets.slint";
    import { ThemeDraft, ThemeEditor } from "../../../ui/components/theme-editor.slint";
    import { Button } from "../../../ui/components/button.slint";
    import { IconButton } from "../../../ui/components/controls.slint";
    import { AppTheme } from "../../../ui/design-system.slint";

    export { AppTheme, ThemeDraft }

    export component ThemeHarness inherits Window {
        preferred-width: 920px;
        preferred-height: 1160px;
        callback save-palette(color, color) -> bool;
        init => {
            Palette.color-scheme = ColorScheme.light;
            AppTheme.preset = "custom";
            AppTheme.custom-light-text = #777777;
            AppTheme.custom-light-page-bg = #888888;
            AppTheme.custom-light-surface = #999999;
            AppTheme.custom-dark-text = #777777;
            AppTheme.custom-dark-page-bg = #888888;
            AppTheme.custom-dark-surface = #999999;
        }
        VerticalLayout {
            x: 20px; y: 20px; width: 880px;
            height: self.preferred-height;
            ThemeEditor {
                theme-mode: "light";
                save-custom-theme() => {
                    return root.save-palette(AppTheme.custom-light-primary, AppTheme.custom-light-text);
                }
            }
        }
        // Solid icons give a direct render check of the actual button foregrounds.
        Button {
            x: 20px; y: 1100px; width: 100px;
            primary: true;
            has-icon: true;
            icon: @image-url("../../../ui/icons/lucide/filled/mail.svg");
        }
        IconButton {
            x: 150px; y: 1100px;
            primary: true;
            primary-hover-background: black;
            primary-pressed-background: white;
            icon: @image-url("../../../ui/icons/lucide/filled/mail.svg");
        }
    }
}

struct Headless(Rc<MinimalSoftwareWindow>);
impl Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}

fn editor() -> (ThemeHarness, Rc<MinimalSoftwareWindow>) {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Headless(window.clone()))).unwrap();
    let ui = ThemeHarness::new().unwrap();
    ui.window().set_size(slint::PhysicalSize::new(920, 1160));
    ui.show().unwrap();

    (ui, window)
}

// The number of rows above the picker depends on the palette and text size.
// Send real pointer events to the current bounds of the requested control.
fn click(ui: &ThemeHarness, label: &str, fraction: f32) {
    let root = ItemRc::new_root(WindowInner::from_pub(ui.window()).component());
    let item = root
        .visit_descendants(|item| {
            if item
                .accessible_string_property(AccessibleStringProperty::Label)
                .as_deref()
                == Some(label)
            {
                ControlFlow::Break(item.clone())
            } else {
                ControlFlow::Continue(())
            }
        })
        .unwrap_or_else(|| panic!("missing control: {label}"));
    let bounds = item.geometry();
    let origin = item.map_to_window(bounds.origin);
    let position = slint::LogicalPosition::new(
        origin.x + bounds.size.width * fraction,
        origin.y + bounds.size.height / 2.0,
    );
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position,
        button: PointerEventButton::Left,
    });
    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position,
        button: PointerEventButton::Left,
    });
}

#[test]
fn the_picker_follows_a_synced_color_after_a_local_edit() {
    let (ui, _window) = editor();
    let draft = ui.global::<ThemeDraft>();
    let theme = ui.global::<AppTheme>();
    click(&ui, "Color saturation and brightness", 0.5);
    assert!(draft.get_dirty());

    // A sync replaces the preview while the saturation map still has focus.
    let red = Color::from_rgb_u8(255, 0, 0);
    draft.set_dirty(false);
    theme.set_custom_light_primary(red);
    let press = |key: slint::platform::Key| {
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
    };

    // Red is already at full brightness. A no-op must leave it saved.
    press(slint::platform::Key::UpArrow);
    assert_eq!(theme.get_custom_light_primary(), red);
    assert!(!draft.get_dirty());

    // The next edit and Revert both start from the new color.
    press(slint::platform::Key::DownArrow);
    let darker = theme.get_custom_light_primary();
    assert!(darker.red() < 255 && darker.red() > 0);
    assert_eq!((darker.green(), darker.blue()), (0, 0));
    assert!(draft.get_dirty());
    draft.invoke_revert();
    assert_eq!(theme.get_custom_light_primary(), red);
}

#[test]
fn low_contrast_palettes_save_retry_and_revert_and_primary_foregrounds_adapt() {
    let (ui, window) = editor();
    let calls = Rc::new(Cell::new(0));
    let succeeds = Rc::new(Cell::new(false));
    let saved_primary = Rc::new(Cell::new(Color::default()));
    let count = calls.clone();
    let success = succeeds.clone();
    let primary = saved_primary.clone();
    ui.on_save_palette(move |accent, text| {
        count.set(count.get() + 1);
        primary.set(accent);
        assert_eq!(text, Color::from_rgb_u8(119, 119, 119));
        success.get()
    });

    let save = || click(&ui, "Save palette", 0.5);
    let draw = || {
        slint::platform::update_timers_and_animations();
        ui.window().request_redraw();
        let mut pixels = vec![Rgb8Pixel::default(); 920 * 1160];
        window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, 920);
        });
        pixels
    };

    draw();
    save();
    assert_eq!(calls.get(), 0, "an unedited palette should not save");

    let theme = ui.global::<AppTheme>();
    let original = theme.get_custom_light_primary();
    // Editing the saturation/brightness picker must mark the palette dirty.
    click(&ui, "Color saturation and brightness", 0.5);
    let edited = theme.get_custom_light_primary();
    assert_ne!(edited, original);
    draw();
    save();
    assert_eq!(calls.get(), 1, "low contrast must not block persistence");
    assert_eq!(saved_primary.get(), edited);
    succeeds.set(true);
    save();
    assert_eq!(calls.get(), 2, "a failed save must remain retryable");
    save();
    assert_eq!(calls.get(), 2, "a successful save must clear dirty state");

    click(&ui, "Color saturation and brightness", 0.75);
    assert_ne!(theme.get_custom_light_primary(), edited);
    click(&ui, "Revert", 0.5);
    assert_eq!(
        theme.get_custom_light_primary(),
        edited,
        "Revert restores the saved palette"
    );
    save();
    assert_eq!(calls.get(), 2);

    // Remove hover from the buttons before sampling their rendered icon centers.
    ui.window().dispatch_event(WindowEvent::PointerExited);
    for (background, expected) in [
        (Color::from_rgb_u8(215, 153, 33), Rgb8Pixel::new(0, 0, 0)),
        (Color::from_rgb_u8(142, 192, 124), Rgb8Pixel::new(0, 0, 0)),
        (
            Color::from_rgb_u8(9, 105, 218),
            Rgb8Pixel::new(255, 255, 255),
        ),
    ] {
        theme.set_custom_light_primary(background);
        let pixels = draw();
        assert_eq!(pixels[1119 * 920 + 70], expected, "labeled primary icon");
        assert_eq!(pixels[1119 * 920 + 166], expected, "icon-only primary icon");
    }

    let position = slint::LogicalPosition::new(166.0, 1116.0);
    ui.window()
        .dispatch_event(WindowEvent::PointerMoved { position });
    let pixels = draw();
    assert_eq!(
        pixels[1119 * 920 + 166],
        Rgb8Pixel::new(255, 255, 255),
        "dark hover background needs a white icon"
    );
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position,
        button: PointerEventButton::Left,
    });
    let pixels = draw();
    assert_eq!(
        pixels[1120 * 920 + 166],
        Rgb8Pixel::new(0, 0, 0),
        "light pressed background needs a black icon"
    );
}
