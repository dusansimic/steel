//! Reports readers and cards. It waits in `SCardGetStatusChange`, so it does
//! not poll the card.

use std::collections::VecDeque;
use std::ffi::CString;
use std::fmt;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use pcsc::{Context, PNP_NOTIFICATION, ReaderState, Scope, State};

/// The wait has a limit only as a safety net. Changes end it immediately.
const WAIT: Duration = Duration::from_secs(60);
/// The time between two tries to reach a service that does not run.
const RETRY: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReaderEvent {
    ServiceUnavailable,
    NoReader,
    NoCard { reader: String },
    CardInserted { reader: String },
    CardRemoved { reader: String },
}

#[derive(Default)]
struct Shared {
    state: Mutex<CancelState>,
    changed: Condvar,
}

#[derive(Default)]
struct CancelState {
    cancelled: bool,
    /// Set while the monitor thread is in a blocking PC/SC call.
    waiting: Option<Context>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, CancelState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Stops a [`Monitor`] from another thread.
#[derive(Clone)]
pub struct Canceller(Arc<Shared>);

impl Canceller {
    pub fn cancel(&self) {
        let mut state = self.0.lock();
        state.cancelled = true;
        self.0.changed.notify_all();
        // `SCardCancel` has no effect before the wait starts, so send it until
        // the monitor thread is out of the wait.
        while let Some(context) = &state.waiting {
            let _ = context.cancel();
            state = self
                .0
                .changed
                .wait_timeout(state, Duration::from_millis(10))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

impl fmt::Debug for Canceller {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Canceller")
    }
}

/// A blocking source of reader events. Run it on its own thread.
pub struct Monitor {
    shared: Arc<Shared>,
    context: Option<Context>,
    /// First the state of the reader list, then the state of each reader, as
    /// PC/SC last reported them. Keep these values: they are the input for the
    /// next wait, with the event counters that [`State`] does not have. Empty
    /// without a context.
    states: Vec<ReaderState>,
    tracker: Tracker,
    events: VecDeque<ReaderEvent>,
}

impl fmt::Debug for Monitor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Monitor")
    }
}

impl Default for Monitor {
    fn default() -> Self {
        Self::new()
    }
}

impl Monitor {
    /// Does not fail when the service does not run: the monitor reports it and
    /// connects when the service starts.
    #[must_use]
    pub fn new() -> Self {
        Self {
            shared: Arc::default(),
            context: None,
            states: Vec::new(),
            tracker: Tracker::default(),
            events: VecDeque::new(),
        }
    }

    #[must_use]
    pub fn canceller(&self) -> Canceller {
        Canceller(Arc::clone(&self.shared))
    }

    /// Blocks until the next event. `None` after a cancel.
    pub fn next_event(&mut self) -> Option<ReaderEvent> {
        loop {
            if self.shared.lock().cancelled {
                return None;
            }
            if let Some(event) = self.events.pop_front() {
                return Some(event);
            }
            if self.update().is_err() {
                // The service stopped or did not start. Connect again later.
                self.context = None;
                self.states.clear();
                self.events.extend(self.tracker.service_unavailable());
                if self.events.is_empty() {
                    self.pause();
                }
            }
        }
    }

    fn pause(&self) {
        let _unused = self
            .shared
            .changed
            .wait_timeout_while(self.shared.lock(), RETRY, |state| !state.cancelled);
    }

    /// Waits for one change and queues its events.
    fn update(&mut self) -> Result<(), pcsc::Error> {
        let context = if let Some(context) = &self.context {
            context.clone()
        } else {
            let context = Context::establish(Scope::User)?;
            // Before the first list of the readers, so no change is lost.
            self.states = vec![reader_list_state(&context)?];
            self.context.insert(context).clone()
        };
        let names = match context.list_readers_owned() {
            Err(pcsc::Error::NoReadersAvailable) => Vec::new(),
            names => names?,
        };

        // Keep the state of each reader that is still there.
        let mut known = self.states.split_off(1);
        self.states.extend(names.iter().map(|name| {
            match known.iter().position(|s| s.name() == name.as_c_str()) {
                Some(index) => known.swap_remove(index),
                None => ReaderState::new(name.clone(), State::UNAWARE),
            }
        }));

        // A change in the list must show now, not after the next change.
        let list_changed = !self.tracker.same_readers(&names);
        let all_known = self
            .states
            .iter()
            .skip(1)
            .all(|state| state.current_state() != State::UNAWARE);
        if !(list_changed && all_known) {
            match self.wait(&context) {
                Ok(()) => {}
                // A reader went away after the list. Read the list again.
                Err(pcsc::Error::Timeout | pcsc::Error::Cancelled | pcsc::Error::UnknownReader) => {
                    return Ok(());
                }
                Err(error) => return Err(error),
            }
            for state in &mut self.states {
                if state.event_state().contains(State::CHANGED) {
                    state.sync_current_state();
                }
            }
        }

        let readers = self
            .states
            .iter()
            .skip(1)
            .map(|state| Reader {
                name: state.name().to_owned(),
                present: state.current_state().contains(State::PRESENT),
                changes: state.event_count(),
            })
            .collect();
        self.events.extend(self.tracker.readers(readers));
        Ok(())
    }

    /// Blocks until a state changes or a [`Canceller`] ends the wait.
    fn wait(&mut self, context: &Context) -> Result<(), pcsc::Error> {
        {
            let mut shared = self.shared.lock();
            if shared.cancelled {
                return Err(pcsc::Error::Cancelled);
            }
            shared.waiting = Some(context.clone());
        }
        let result = context.get_status_change(WAIT, &mut self.states);
        self.shared.lock().waiting = None;
        self.shared.changed.notify_all();
        result
    }
}

/// PC/SC reports added and removed readers on a special name. The high word of
/// its state counts these events, not the readers. A wait with another number
/// returns at once, so ask for the current number first.
fn reader_list_state(context: &Context) -> Result<ReaderState, pcsc::Error> {
    let mut states = [ReaderState::new(PNP_NOTIFICATION(), State::UNAWARE)];
    match context.get_status_change(Duration::ZERO, &mut states) {
        Ok(()) | Err(pcsc::Error::Timeout) => {}
        Err(error) => return Err(error),
    }
    let [mut state] = states;
    state.sync_current_state();
    Ok(state)
}

struct Reader {
    name: CString,
    present: bool,
    /// The number of insertions and removals of cards in this reader.
    changes: u32,
}

impl Reader {
    fn label(&self) -> String {
        self.name.to_string_lossy().into_owned()
    }
}

/// Turns snapshots of the readers into events.
#[derive(Default)]
struct Tracker {
    /// `None` before the first snapshot and while the service does not answer.
    readers: Option<Vec<Reader>>,
    /// The readers that had a card when the service stopped.
    lost: Vec<Reader>,
    unavailable: bool,
}

impl Tracker {
    fn same_readers(&self, names: &[CString]) -> bool {
        self.readers
            .as_ref()
            .is_some_and(|readers| readers.iter().map(|r| &r.name).eq(names))
    }

    fn service_unavailable(&mut self) -> Option<ReaderEvent> {
        if let Some(mut readers) = self.readers.take() {
            readers.retain(|reader| reader.present);
            self.lost = readers;
        }
        (!std::mem::replace(&mut self.unavailable, true)).then_some(ReaderEvent::ServiceUnavailable)
    }

    fn readers(&mut self, now: Vec<Reader>) -> Vec<ReaderEvent> {
        self.unavailable = false;
        // A reader that went away with its card while the service did not run. The
        // other readers get an event as new ones.
        let mut events: Vec<_> = std::mem::take(&mut self.lost)
            .iter()
            .filter(|old| now.iter().all(|reader| reader.name != old.name))
            .map(|old| ReaderEvent::CardRemoved {
                reader: old.label(),
            })
            .collect();
        events.extend(changes(self.readers.as_deref(), &now));
        self.readers = Some(now);
        events
    }
}

/// `before` is `None` for the first snapshot.
fn changes(before: Option<&[Reader]>, now: &[Reader]) -> Vec<ReaderEvent> {
    use ReaderEvent::{CardInserted, CardRemoved, NoCard, NoReader};
    let first = before.is_none();
    let before = before.unwrap_or_default();
    let mut events = Vec::new();

    let mut lost_reader = false;
    for old in before {
        if now.iter().all(|r| r.name != old.name) {
            lost_reader = true;
            if old.present {
                events.push(CardRemoved {
                    reader: old.label(),
                });
            }
        }
    }
    if now.is_empty() && (first || lost_reader) {
        events.push(NoReader);
    }
    for reader in now {
        let label = reader.label();
        match before.iter().find(|r| r.name == reader.name) {
            None if reader.present => events.push(CardInserted { reader: label }),
            None => events.push(NoCard { reader: label }),
            Some(old) => match (old.present, reader.present) {
                (false, true) => events.push(CardInserted { reader: label }),
                (true, false) => events.push(CardRemoved { reader: label }),
                // Removed and inserted again between two snapshots.
                (true, true) if old.changes != reader.changes => {
                    events.push(CardRemoved {
                        reader: label.clone(),
                    });
                    events.push(CardInserted { reader: label });
                }
                // Say again which readers are left.
                (false, false) if lost_reader => events.push(NoCard { reader: label }),
                _ => {}
            },
        }
    }
    events
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::thread;

    use super::ReaderEvent::{CardInserted, CardRemoved, NoCard, NoReader, ServiceUnavailable};
    use super::*;

    fn reader(name: &str, present: bool, changes: u32) -> Reader {
        Reader {
            name: CString::new(name).unwrap(),
            present,
            changes,
        }
    }

    fn a() -> String {
        "A".to_owned()
    }

    #[test]
    fn card_in_and_out() {
        let mut tracker = Tracker::default();
        assert_eq!(tracker.readers(vec![]), [NoReader]);
        assert_eq!(tracker.readers(vec![]), []);
        assert_eq!(
            tracker.readers(vec![reader("A", false, 0)]),
            [NoCard { reader: a() }]
        );
        assert_eq!(
            tracker.readers(vec![reader("A", true, 1)]),
            [CardInserted { reader: a() }]
        );
        assert_eq!(tracker.readers(vec![reader("A", true, 1)]), []);
        assert_eq!(
            tracker.readers(vec![reader("A", true, 3)]),
            [CardRemoved { reader: a() }, CardInserted { reader: a() }]
        );
        assert_eq!(
            tracker.readers(vec![reader("A", false, 4)]),
            [CardRemoved { reader: a() }]
        );
    }

    #[test]
    fn reader_pulled_out_with_a_card() {
        let mut tracker = Tracker::default();
        tracker.readers(vec![reader("A", true, 1), reader("B", false, 0)]);
        assert_eq!(
            tracker.readers(vec![reader("B", false, 0)]),
            [
                CardRemoved { reader: a() },
                NoCard {
                    reader: "B".to_owned()
                }
            ]
        );
        assert_eq!(tracker.readers(vec![]), [NoReader]);
    }

    #[test]
    fn service_stops_and_starts_again() {
        let mut tracker = Tracker::default();
        assert_eq!(tracker.service_unavailable(), Some(ServiceUnavailable));
        assert_eq!(tracker.service_unavailable(), None);
        assert_eq!(
            tracker.readers(vec![reader("A", true, 1)]),
            [CardInserted { reader: a() }]
        );
        assert_eq!(tracker.service_unavailable(), Some(ServiceUnavailable));
        assert_eq!(tracker.service_unavailable(), None);
        assert_eq!(
            tracker.readers(vec![]),
            [CardRemoved { reader: a() }, NoReader]
        );
    }

    #[test]
    fn reader_pulled_out_while_the_service_does_not_run() {
        let mut tracker = Tracker::default();
        let other = || reader("B", true, 1);
        tracker.readers(vec![reader("A", true, 1), other(), reader("C", false, 0)]);
        tracker.service_unavailable();
        assert_eq!(
            tracker.readers(vec![other()]),
            [
                CardRemoved { reader: a() },
                CardInserted {
                    reader: "B".to_owned()
                }
            ]
        );
        // The removal is reported one time.
        tracker.service_unavailable();
        assert_eq!(
            tracker.readers(vec![other()]),
            [CardInserted {
                reader: "B".to_owned()
            }]
        );
    }

    /// Works with and without a running PC/SC service.
    #[test]
    fn cancel_ends_the_wait() {
        let mut monitor = Monitor::new();
        let canceller = monitor.canceller();
        let (done, finished) = mpsc::channel();
        thread::spawn(move || {
            while monitor.next_event().is_some() {}
            done.send(()).unwrap();
        });
        thread::sleep(Duration::from_millis(100));
        canceller.cancel();
        assert!(finished.recv_timeout(Duration::from_secs(5)).is_ok());
    }
}
