//! Background work: decoding, folder listing and saving.
//!
//! Two threads decode. Either may take the picture the user is waiting for, but only one
//! ever preloads neighbours, so preloading can not hold up what is on screen.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::codec::{Loaded, load_view};
use crate::error::Result;
use crate::folder::Folder;
use crate::geom::Size;
use crate::pixels::Op;
use crate::save::{Format, save};

/// Posted to the window whenever an event is ready to be collected.
pub const WM_EVENT: u32 = WM_APP + 1;

/// Identifies one picture exactly: file, edits and the size it must fit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub path: PathBuf,
    pub ops: Vec<Op>,
    pub bound: Size,
}

pub enum Event {
    Loaded(Request, Result<Loaded>),
    Folder(Folder),
    Saved(PathBuf, Result<()>),
}

#[derive(Default)]
pub struct Queue {
    current: Option<Request>,
    preload: VecDeque<Request>,
    running: Vec<Request>,
    closed: bool,
}

impl Queue {
    /// Replaces everything still waiting. Pictures already being decoded are not queued again.
    pub fn set(&mut self, current: Option<Request>, preload: Vec<Request>) {
        let idle = |r: &Request| !self.running.contains(r);
        self.preload = preload.into_iter().filter(idle).collect();
        self.current = current.filter(idle);
    }

    pub fn take(&mut self, may_preload: bool) -> Option<Request> {
        let next = match self.current.take() {
            None if may_preload => self.preload.pop_front(),
            other => other,
        }?;
        self.running.push(next.clone());
        Some(next)
    }

    pub fn finish(&mut self, request: &Request) {
        self.running.retain(|r| r != request);
    }
}

struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
    window: AtomicIsize,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn send(&self, sender: &Sender<Event>, event: Event) {
        // The receiver is gone only while the program is closing.
        if sender.send(event).is_err() {
            return;
        }
        let window = self.window.load(Ordering::Acquire);
        if window != 0 {
            // SAFETY: posting to a window that no longer exists only returns an error.
            let _ =
                unsafe { PostMessageW(Some(HWND(window as _)), WM_EVENT, WPARAM(0), LPARAM(0)) };
        }
    }
}

pub struct Loader {
    shared: Arc<Shared>,
    sender: Sender<Event>,
    receiver: Receiver<Event>,
}

impl Default for Loader {
    fn default() -> Self {
        Self::new()
    }
}

impl Loader {
    pub fn new() -> Self {
        let (sender, receiver) = channel();
        let shared = Arc::new(Shared {
            queue: Mutex::default(),
            wake: Condvar::new(),
            window: AtomicIsize::new(0),
        });
        for may_preload in [false, true] {
            let (shared, sender) = (Arc::clone(&shared), sender.clone());
            thread::spawn(move || work(&shared, &sender, may_preload));
        }
        Self {
            shared,
            sender,
            receiver,
        }
    }

    /// From now on `WM_EVENT` is posted to `window` for every event.
    pub fn attach(&self, window: HWND) {
        self.shared
            .window
            .store(window.0 as isize, Ordering::Release);
    }

    pub fn request(&self, current: Option<Request>, preload: Vec<Request>) {
        self.shared.lock().set(current, preload);
        self.shared.wake.notify_all();
    }

    pub fn poll(&self) -> Option<Event> {
        self.receiver.try_recv().ok()
    }

    pub fn wait(&self, timeout: Duration) -> Option<Event> {
        self.receiver.recv_timeout(timeout).ok()
    }

    pub fn scan_folder(&self, current: PathBuf) {
        self.spawn(move || Event::Folder(Folder::scan(&current)));
    }

    pub fn save(&self, src: PathBuf, ops: Vec<Op>, dst: PathBuf, format: Format, quality: f32) {
        self.spawn(move || {
            let result = save(&src, &ops, &dst, format, quality);
            Event::Saved(dst, result)
        });
    }

    fn spawn(&self, job: impl FnOnce() -> Event + Send + 'static) {
        let (shared, sender) = (Arc::clone(&self.shared), self.sender.clone());
        thread::spawn(move || shared.send(&sender, job()));
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        self.shared.lock().closed = true;
        self.shared.wake.notify_all();
    }
}

fn work(shared: &Shared, sender: &Sender<Event>, may_preload: bool) {
    loop {
        let mut queue = shared.lock();
        let request = loop {
            if queue.closed {
                return;
            }
            if let Some(request) = queue.take(may_preload) {
                break request;
            }
            queue = shared
                .wake
                .wait(queue)
                .unwrap_or_else(PoisonError::into_inner);
        };
        drop(queue);
        let result = load_view(&request.path, &request.ops, request.bound);
        shared.lock().finish(&request);
        shared.send(sender, Event::Loaded(request, result));
    }
}
