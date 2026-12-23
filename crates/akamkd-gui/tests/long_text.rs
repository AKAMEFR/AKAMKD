//! A text longer than its field, such as a path in Settings, can be read and edited to its end.

use akamkd_gui::slint::platform::{Key, PointerEventButton, WindowEvent};
use akamkd_gui::slint::{ComponentHandle, LogicalPosition, SharedString};
use akamkd_gui::{App, AppWindow, Offscreen, Page};

mod common;

fn search_end(ui: &AppWindow) -> LogicalPosition {
    let (x, y, w, h) = common::field_rect(ui, "Search settings");
    // Stay inside the clipped text area, just before the right padding and caret.
    LogicalPosition::new(x + w - 17.0, y + h / 2.0)
}

fn key(ui: &AppWindow, text: impl Into<SharedString>) {
    let text = text.into();
    ui.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    ui.window().dispatch_event(WindowEvent::KeyReleased { text });
}

fn click(ui: &AppWindow, position: LogicalPosition) {
    let button = PointerEventButton::Left;
    ui.window().dispatch_event(WindowEvent::PointerMoved { position });
    ui.window().dispatch_event(WindowEvent::PointerPressed { position, button });
    ui.window().dispatch_event(WindowEvent::PointerReleased { position, button });
}

fn wheel(ui: &AppWindow, delta_x: f32, delta_y: f32) {
    ui.window().dispatch_event(WindowEvent::PointerMoved { position: search_end(ui) });
    ui.window().dispatch_event(WindowEvent::PointerScrolled { position: search_end(ui), delta_x, delta_y });
}

/// Where a letter lands when it is typed after a click at the field's right end, from the text's end.
fn typed_from_the_end(scroll: fn(&AppWindow)) -> usize {
    let ui = AppWindow::new().expect("window");
    let app = ui.global::<App>();
    app.set_page(Page::Settings);
    app.set_settings_query("/home/player/.local/share/AKAMKD/a-folder-with-a-long-name/mods".into());
    ui.show().expect("show");
    scroll(&ui);
    click(&ui, search_end(&ui));
    key(&ui, "@");
    let text = app.get_settings_query();
    text.len() - 1 - text.find('@').expect("the letter was typed")
}

#[test]
fn a_text_longer_than_its_field_scrolls_to_its_end_and_back() {
    let _surface = Offscreen::new(1280, 800).expect("offscreen window");
    let hidden = typed_from_the_end(|_| {});
    assert!(hidden > 0, "the text must be longer than the field");
    let cases: [(&str, fn(&AppWindow), usize); 6] = [
        ("a sideways wheel", |ui| wheel(ui, -2000.0, 0.0), 0),
        (
            "there and back",
            |ui| {
                wheel(ui, -2000.0, 0.0);
                wheel(ui, 2000.0, 0.0);
            },
            hidden,
        ),
        (
            "Shift with the wheel",
            |ui| {
                ui.window().dispatch_event(WindowEvent::KeyPressed { text: Key::Shift.into() });
                wheel(ui, 0.0, -2000.0);
                ui.window().dispatch_event(WindowEvent::KeyReleased { text: Key::Shift.into() });
            },
            0,
        ),
        ("the wheel alone scrolls the page instead", |ui| wheel(ui, 0.0, -2000.0), hidden),
        (
            "the End key",
            |ui| {
                let (x, y) = common::field_center(ui, "Search settings");
                click(ui, LogicalPosition::new(x, y));
                key(ui, Key::End);
            },
            0,
        ),
        (
            "End, then Home",
            |ui| {
                let (x, y) = common::field_center(ui, "Search settings");
                click(ui, LogicalPosition::new(x, y));
                key(ui, Key::End);
                key(ui, Key::Home);
            },
            hidden,
        ),
    ];
    for (what, scroll, expected) in cases {
        assert_eq!(typed_from_the_end(scroll), expected, "{what}");
    }
}
