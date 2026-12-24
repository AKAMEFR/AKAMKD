//! A benchmark run is named on its details page: Enter, or leaving the field after typing, reports the name once,
//! and a field left as it was reports nothing.

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use akamkd_gui::slint::platform::{Key, PointerEventButton, WindowEvent};
use akamkd_gui::slint::{ComponentHandle, LogicalPosition, SharedString};
use akamkd_gui::{App, AppWindow, Ink, Offscreen, Page};

const RUN: &str = "0123456789abcdef0123456789abcdef";

fn press(ui: &AppWindow, (x, y): (f32, f32)) {
    let position = LogicalPosition::new(x, y);
    let window = ui.window();
    window.dispatch_event(WindowEvent::PointerMoved { position });
    window.dispatch_event(WindowEvent::PointerPressed {
        position,
        button: PointerEventButton::Left,
    });
    window.dispatch_event(WindowEvent::PointerReleased {
        position,
        button: PointerEventButton::Left,
    });
}

fn key(ui: &AppWindow, text: impl Into<SharedString>) {
    let text = text.into();
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text });
}

/// The run and the name each time the page reports one.
type Named = Rc<RefCell<Vec<(String, String)>>>;

/// The details page of `RUN`, whose name is `name`, in a 1280 by 800 window.
fn details(name: &str) -> (Offscreen, AppWindow, Named) {
    let surface = Offscreen::new(1280, 800).expect("offscreen window");
    let ui = AppWindow::new().expect("window");
    let app = ui.global::<App>();
    let named = Named::default();
    let seen = named.clone();
    app.on_rename_benchmark(move |run, name| {
        seen.borrow_mut().push((run.to_string(), name.to_string()))
    });
    app.set_page(Page::Details);
    app.set_benchmark_detail_id(RUN.into());
    app.set_benchmark_detail_name(name.into());
    ui.show().expect("show");
    ui.global::<Ink>().set_motion(false);
    ui.invoke_skip_intro();
    surface.frame();
    (surface, ui, named)
}

#[test]
fn enter_names_the_run_once() {
    let (_surface, ui, named) = details("");
    press(&ui, common::field_center(&ui, "Run name"));
    for letter in ["f", "s", "r"] {
        key(&ui, letter);
    }
    key(&ui, Key::Return);
    key(&ui, Key::Return);
    assert_eq!(*named.borrow(), [(RUN.to_owned(), "fsr".to_owned())]);
}

#[test]
fn leaving_the_field_after_typing_names_the_run() {
    let (_surface, ui, named) = details("");
    press(&ui, common::field_center(&ui, "Run name"));
    key(&ui, "x");
    // Another control takes the focus, as a click on Export or on a tab does.
    press(&ui, common::button_center(&ui, "Export JSON"));
    assert_eq!(*named.borrow(), [(RUN.to_owned(), "x".to_owned())]);
}

#[test]
fn a_field_left_as_it_was_names_nothing() {
    let (_surface, ui, named) = details("baseline");
    press(&ui, common::field_center(&ui, "Run name"));
    press(&ui, common::button_center(&ui, "Export JSON"));
    assert!(named.borrow().is_empty());
}

fn press_run_name(ui: &AppWindow, row: usize) {
    let mut names = common::text_rects(ui, "2026-12-13 13:48:31");
    names.sort_by(|a, b| a.1.total_cmp(&b.1));
    let (x, y, w, h) = names[row];
    press(ui, (x + w / 2.0, y + h / 2.0));
}

#[test]
fn clicking_a_runs_name_in_the_list_renames_it_in_place() {
    use akamkd_gui::BenchmarkRunItem;
    use akamkd_gui::slint::{ModelRc, VecModel};
    let surface = Offscreen::new(1280, 800).expect("offscreen window");
    let ui = AppWindow::new().expect("window");
    let app = ui.global::<App>();
    let named = Named::default();
    let seen = named.clone();
    app.on_rename_benchmark(move |run, name| seen.borrow_mut().push((run.to_string(), name.to_string())));
    let run = BenchmarkRunItem { id: RUN.into(), when: "2026-12-13 13:48:31".into(), ..Default::default() };
    app.set_benchmark_runs(ModelRc::new(VecModel::from(vec![run])));
    app.set_page(Page::Benchmark);
    ui.show().expect("show");
    ui.global::<Ink>().set_motion(false);
    ui.invoke_skip_intro();
    surface.frame();
    press_run_name(&ui, 0);
    surface.frame();
    key(&ui, "a");
    key(&ui, Key::Return);
    assert_eq!(*named.borrow(), [(RUN.to_owned(), "a".to_owned())]);
}

#[test]
fn the_save_button_waits_for_a_change_and_names_the_run_once() {
    let (_surface, ui, named) = details("");
    // As the launcher does: the name that was kept comes back to the page.
    let (window, seen) = (ui.as_weak(), named.clone());
    ui.global::<App>().on_rename_benchmark(move |run, name| {
        seen.borrow_mut().push((run.to_string(), name.to_string()));
        window.unwrap().global::<App>().set_benchmark_detail_name(name);
    });
    assert!(!common::button_enabled(&ui, "Save"), "nothing to save yet");
    press(&ui, common::field_center(&ui, "Run name"));
    key(&ui, "x");
    assert!(common::button_enabled(&ui, "Save"), "a typed name can be saved");
    press(&ui, common::button_center(&ui, "Save"));
    assert_eq!(*named.borrow(), [(RUN.to_owned(), "x".to_owned())], "one click, one save");
    assert!(!common::button_enabled(&ui, "Save"), "saved");
}

/// Two runs in the history list, in a 1280 by 800 window.
fn list() -> (Offscreen, AppWindow, Named) {
    use akamkd_gui::BenchmarkRunItem;
    use akamkd_gui::slint::{ModelRc, VecModel};
    let surface = Offscreen::new(1280, 800).expect("offscreen window");
    let ui = AppWindow::new().expect("window");
    let app = ui.global::<App>();
    let named = Named::default();
    let seen = named.clone();
    app.on_rename_benchmark(move |run, name| seen.borrow_mut().push((run.to_string(), name.to_string())));
    let rows = ["a", "b"].map(|id| BenchmarkRunItem { id: id.repeat(32).into(), when: "2026-12-13 13:48:31".into(), ..Default::default() });
    app.set_benchmark_runs(ModelRc::new(VecModel::from(rows.to_vec())));
    app.set_page(Page::Benchmark);
    ui.show().expect("show");
    ui.global::<Ink>().set_motion(false);
    ui.invoke_skip_intro();
    surface.frame();
    (surface, ui, named)
}

fn open_editors(ui: &AppWindow) -> usize {
    common::field_count(ui, "Run name")
}

#[test]
fn an_untouched_editor_closes_when_another_name_is_clicked() {
    let (surface, ui, named) = list();
    press_run_name(&ui, 0);
    surface.frame();
    assert_eq!(open_editors(&ui), 1);
    press_run_name(&ui, 1);
    surface.frame();
    assert_eq!(open_editors(&ui), 1, "only the row clicked last is open");
    assert!(named.borrow().is_empty(), "nothing was typed, nothing is saved");
}

#[test]
fn a_typed_name_is_saved_when_another_row_is_clicked() {
    let (surface, ui, named) = list();
    press_run_name(&ui, 0);
    surface.frame();
    key(&ui, "a");
    press_run_name(&ui, 1);
    surface.frame();
    assert_eq!(*named.borrow(), [("a".repeat(32), "a".to_owned())]);
    assert_eq!(open_editors(&ui), 1);
}

