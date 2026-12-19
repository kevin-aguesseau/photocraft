//! Select › By Description…: the dialog, the background job behind it and what the window says after.

use std::ops::ControlFlow;
use std::sync::Arc;

use photocraft_engine::named_cmds::{Failure, Finder, Found, GRID, Picture, Stage, Watch};
use serde_json::{Map, json};

use super::by_description::{COMMAND, check};
use crate::PhotocraftApp;

/// Finds a "ball" in the left half; asked for a "cloud", it looks until it is cancelled.
struct LeftHalf;

impl Finder for LeftHalf {
    fn ready(&self) -> bool {
        true
    }

    fn find(&self, _: &Picture, names: &[&str], watch: Watch) -> Result<Vec<Vec<Found>>, Failure> {
        while names.contains(&"cloud") {
            if watch(Stage::Studying, 0.5) == ControlFlow::Break(()) {
                return Err(Failure::Cancelled);
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let ball = || Found { score: 0.9, logits: (0..GRID * GRID).map(|i| if i % GRID < GRID / 2 { 8.0 } else { -8.0 }).collect() };
        Ok(names.iter().map(|n| if *n == "ball" { vec![ball()] } else { Vec::new() }).collect())
    }
}

fn app(finder: bool) -> Box<PhotocraftApp> {
    let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.background_jobs = true;
    if finder {
        app.session.set_finder(Arc::new(LeftHalf));
    }
    app
}

fn finish(app: &mut PhotocraftApp) {
    let ctx = app.ctx().clone();
    for _ in 0..2000 {
        crate::jobs_ui::tick(app, &ctx);
        if app.session.jobs().is_empty() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("the job never ended");
}

#[test]
fn the_window_says_how_the_search_ended() {
    let mut app = app(true);
    app.ui.view.extras = false;
    let started = app.run(COMMAND, json!({"name": "the ball"})).unwrap();
    assert!(crate::jobs_ui::pending_job(&started).is_some(), "it runs in the background: {started}");
    finish(&mut app);
    let found = app.session.active().unwrap().doc.selection.clone();
    assert!(found.as_ref().unwrap().sample_channel(40, 50, 0) > 0.9);
    assert!(app.ui.view.extras, "the outline shows");

    app.run(COMMAND, json!({"name": "a kite"})).unwrap();
    finish(&mut app);
    assert!(app.ui.status.contains("kite") && !app.ui.status_error, "{}", app.ui.status);
    assert_eq!(app.session.active().unwrap().doc.selection, found);

    for id in ["select.sky", "select.subject"] {
        app.ui.status.clear();
        app.run(id, json!({})).unwrap();
        finish(&mut app);
        assert!(!app.ui.status.is_empty(), "{id}");
    }

    let started = app.run(COMMAND, json!({"name": "the cloud"})).unwrap();
    assert!(crate::jobs_ui::cancel(&mut app, crate::jobs_ui::pending_job(&started).unwrap()));
    finish(&mut app);
    assert_eq!(app.session.active().unwrap().doc.selection, found, "cancelled: nothing changed");
}

#[test]
fn the_menu_item_needs_the_model_and_the_dialog_a_description() {
    assert!(!crate::menus::is_enabled(&app(false), COMMAND));
    let mut app = app(true);
    assert!(crate::menus::is_enabled(&app, COMMAND));
    super::filter_dialog::open(&mut app, COMMAND).unwrap();
    assert!(app.dialog_open());
    let filled = |name: &str| Map::from_iter([("name".to_owned(), json!(name))]);
    assert!(check(COMMAND, &filled(" ")).is_err());
    assert!(check(COMMAND, &filled("the ball")).is_ok());
}
