//! Render the very first frame of each screen, including a quick Back.
use slint::platform::{
    Platform, WindowAdapter,
    software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
};
use slint::{ComponentHandle, Rgb8Pixel};
use std::{cell::Cell, rc::Rc, time::Duration};

slint::slint! {
    #[edition = "1.19"]
    #[library_path(look) = "ui/looks/material"]
    import { Palette } from "std-widgets.slint";
    import { AppTheme } from "../../../ui/design-system.slint";
    export { MotionSettings } from "../../../ui/design-system.slint";
    import { WorkspaceFrame } from "../../../ui/components/workspace-layout.slint";
    import { MailView } from "../../../ui/views/mail-view.slint";
    import { ReaderUi } from "../../../ui/reader-ui.slint";
    import { AppIcon } from "../../../ui/app-icon.slint";

    export component CompactHarness inherits Window {
        in-out property <string> page: "list";
        out property <length> frame-x: frame.x;
        out property <length> frame-height: frame.height;
        out property <float> frame-opacity: frame.opacity;
        out property <length> reader-x: view.dialog-area.x;
        init => {
            Palette.color-scheme = ColorScheme.light;
            AppIcon.platform = "android";
            ReaderUi.selected_sender = "Example";
            ReaderUi.selected_subject = "The new page is already readable";
        }
        frame := WorkspaceFrame {
            compact: true;
            available-width: root.width;
            available-height: root.height;
            view := MailView {
                width: parent.width;
                height: parent.height;
                available-width: self.width;
                compact: true;
                compact-page <=> root.page;
                has_selected: root.page == "message";
                emails: [{ id: 1, sender: "Example", subject: "Inbox message" }];
                list_entries: [{ email: { id: 1, sender: "Example", subject: "Inbox message" } }];
                surface: AppTheme.surface;
                surface-raised: AppTheme.surface-raised;
                title-color: AppTheme.title;
                body-text: AppTheme.body;
                secondary-text: AppTheme.secondary;
                heading: AppTheme.heading;
                muted-text: AppTheme.muted;
            }
        }
    }
}

struct Headless {
    window: Rc<MinimalSoftwareWindow>,
    clock: Rc<Cell<Duration>>,
}

impl Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.window.clone())
    }

    fn duration_since_start(&self) -> Duration {
        self.clock.get()
    }
}

#[test]
fn compact_navigation_never_starts_on_a_blank_page() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    let clock = Rc::new(Cell::new(Duration::ZERO));
    slint::platform::set_platform(Box::new(Headless {
        window: window.clone(),
        clock: clock.clone(),
    }))
    .unwrap();
    let ui = CompactHarness::new().unwrap();
    ui.window().set_size(slint::PhysicalSize::new(390, 640));
    ui.show().unwrap();
    let render = |name: &str, millis| {
        clock.set(clock.get() + Duration::from_millis(millis));
        slint::platform::update_timers_and_animations();
        ui.window().request_redraw();
        let mut pixels = vec![Rgb8Pixel::default(); 390 * 640];
        window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, 390);
        });
        assert_eq!(ui.get_frame_x(), 0.);
        assert_eq!(ui.get_frame_opacity(), 1.);
        if let Ok(dir) = std::env::var("FLECTAR_MAIL_TEST_SCREENSHOTS") {
            let bytes: Vec<u8> = pixels.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
            image::save_buffer(
                format!("{dir}/{name}.png"),
                &bytes,
                390,
                640,
                image::ColorType::Rgb8,
            )
            .unwrap();
        }
        // The light surface alone doesn't count. Detect actual text and
        // controls in the upper part of the destination, away from the edges.
        let ink = pixels
            .chunks_exact(390)
            .take(260)
            .flat_map(|row| &row[24..366])
            .filter(|p| p.r < 128 && p.g < 128 && p.b < 128)
            .count();
        assert!(ink > 100, "{name}: page appears blank ({ink} dark pixels)");
    };
    render("inbox", 0);
    render("settled-inbox", 300);
    ui.set_page("message".into());
    render("open", 0);
    assert!((0.0..=16.0).contains(&ui.get_reader_x()));
    render("opening", 48);
    ui.set_page("list".into());
    render("quick-back", 0);
    ui.set_page("message".into());
    render("reopen", 0);
    render("reader", 300);
    ui.set_page("list".into());
    render("back", 0);
    render("returned", 300);
    ui.global::<MotionSettings>().set_preference("on".into());
    ui.set_page("message".into());
    render("reduced", 0);
    assert_eq!(ui.get_reader_x(), 0.);
    ui.window().set_size(slint::PhysicalSize::new(390, 480));
    assert_eq!(ui.get_frame_height(), 480.);
    ui.hide().unwrap();
}
