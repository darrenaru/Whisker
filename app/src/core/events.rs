//! Background threads → the UI thread. Whatever a worker learns (a hook event,
//! a request the relay gave up on) is queued here and the UI thread is woken.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, OnceLock};

use serde_json::Value;

#[derive(Debug)]
pub enum AppEvent {
    /// A hook event from whisker-hook (already normalised by the relay).
    Hook(Value),
    /// The relay stopped waiting for this request: the terminal took over.
    ApprovalExpired(String),
    /// The relay pipe could not be opened (None: it is fine again).
    PipeError(Option<String>),
    /// A chat turn finished on its worker thread (the conversation epoch, the result).
    ChatDone(u64, Result<crate::core::chat::Answer, String>),
    /// News from the Shelf's worker (the room's list, a transfer).
    Shelf(crate::core::shelf::Event),
    /// What Windows is playing now.
    Media(crate::platform::media::MediaInfo),
    /// The spectrum's latest measurement.
    Audio(crate::platform::audio::Levels),
    /// Lyrics fetched for a track (None: none found).
    Lyrics { key: String, result: Option<std::sync::Arc<crate::core::lyrics::Lyrics>> },
    /// The weather worker found the place and fetched BMKG's forecast (or failed).
    Weather(Box<Result<crate::core::weather::Fetched, String>>),
}

static SENDER: OnceLock<Mutex<Sender<AppEvent>>> = OnceLock::new();
static WAKE: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// Creates the queue; the receiver belongs to the UI thread.
pub fn init() -> Receiver<AppEvent> {
    let (tx, rx) = channel();
    let _ = SENDER.set(Mutex::new(tx));
    rx
}

/// How to wake the UI thread (posts a message to its window).
pub fn set_waker(f: impl Fn() + Send + Sync + 'static) {
    let _ = WAKE.set(Box::new(f));
}

pub fn send(ev: AppEvent) {
    if let Some(tx) = SENDER.get() {
        let _ = tx.lock().unwrap_or_else(|e| e.into_inner()).send(ev);
    }
    if let Some(w) = WAKE.get() {
        w();
    }
}
