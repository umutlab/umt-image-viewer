//! Background loading order and results.
mod common;
use common::*;
use std::time::Duration;
use umt_image_viewer::loader::{Event, Loader, Queue, Request};

fn req(name: &str) -> Request {
    Request {
        path: name.into(),
        ops: vec![],
        bound: (100, 100),
    }
}

#[test]
fn newer_request_replaces_waiting_ones() {
    let mut q = Queue::default();
    q.set(Some(req("a")), vec![req("b"), req("c")]);
    q.set(Some(req("d")), vec![req("e")]);
    assert_eq!(q.take(true), Some(req("d")));
    assert_eq!(q.take(true), Some(req("e")));
    assert_eq!(q.take(true), None);
}

#[test]
fn preloading_never_occupies_the_reserved_worker() {
    let mut q = Queue::default();
    q.set(None, vec![req("b")]);
    assert_eq!(q.take(false), None);
    assert_eq!(q.take(true), Some(req("b")));
}

#[test]
fn picture_already_being_loaded_is_not_loaded_twice() {
    let mut q = Queue::default();
    q.set(Some(req("a")), vec![req("b")]);
    let running = q.take(true).unwrap();
    q.set(Some(req("a")), vec![req("a"), req("c")]);
    assert_eq!(q.take(true), Some(req("c")));
    q.finish(&running);
    q.set(Some(req("a")), vec![]);
    assert_eq!(q.take(false), Some(req("a")));
}

#[test]
fn loader_reports_pictures_and_errors() {
    let dir = TempDir::new("loader");
    let path = dir.file("a.png");
    write(&halves(300, 100), &path);
    let loader = Loader::new();
    loader.request(
        Some(Request {
            path: path.clone(),
            ops: vec![],
            bound: (30, 30),
        }),
        vec![],
    );
    let Some(Event::Loaded(request, Ok(loaded))) = loader.wait(Duration::from_secs(20)) else {
        panic!("picture expected")
    };
    assert_eq!(request.path, path);
    assert_eq!((loaded.pixels.width, loaded.pixels.height), (30, 10));
    loader.request(Some(req("missing.png")), vec![]);
    assert!(matches!(
        loader.wait(Duration::from_secs(20)),
        Some(Event::Loaded(_, Err(_)))
    ));
}
