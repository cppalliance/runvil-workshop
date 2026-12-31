//! A chat session outlives its sockets. Its driver reads Workshop
//! commands and publishes the events that make up the transcript.

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use tokio::sync::{broadcast, mpsc, watch};

use crate::protocol::{ChatCommand, ChatEvent, ConversationId, Delta, DeltaKind, SessionEvent};
use crate::state::{FailureKind, SessionFailure, SessionState};
use crate::table::Table;
use crate::transcript::Transcript;

/// Capacity of a conversation's event broadcast. The broadcast is the
/// wakeup; a receiver that lags repairs by reading the transcript past
/// its cursor.
const EVENT_CAPACITY: usize = 256;

/// Capacity of a conversation's delta broadcast. Deltas are ephemeral: a
/// receiver that lags loses chunks, and the completed-reply event is the
/// repair path.
const DELTA_CAPACITY: usize = 256;

/// Capacity of a conversation's failure broadcast. Failures are rare
/// one-off reports, and a receiver that lags misses only what the durable
/// transcript already shows as a turn without a reply.
const ERROR_CAPACITY: usize = 8;

/// A running chat. Every clone names the same conversation.
#[derive(Clone)]
pub struct Conversation {
    core: Arc<Core>,
}

impl fmt::Debug for Conversation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Conversation")
            .field("id", &self.core.id)
            .field("state", &self.state())
            .finish_non_exhaustive()
    }
}

/// The state behind every handle of one conversation.
struct Core {
    /// The Workshop-minted id, the run's name.
    id: ConversationId,
    /// Every event the run has reported, stamped as the live stream
    /// stamps it.
    transcript: Transcript,
    /// The live senders, until the conversation ends and drops them.
    channels: Mutex<Option<Channels>>,
    /// Where the run stands.
    state: watch::Sender<SessionState>,
    /// The first wait opens input. It stays open during turns.
    input: Mutex<Input>,
    terminal: Mutex<Option<String>>,
    /// The table the conversation leaves when it ends.
    table: Weak<Table>,
}

#[derive(Default)]
struct Input {
    commands: Option<mpsc::UnboundedSender<ChatCommand>>,
    ready: bool,
}

/// A conversation's live senders.
struct Channels {
    events: broadcast::Sender<SessionEvent>,
    deltas: broadcast::Sender<Delta>,
    errors: broadcast::Sender<SessionFailure>,
}

/// A receiver whose sender is already gone, for a subscription made
/// after the conversation ended.
fn closed<T: Clone>() -> broadcast::Receiver<T> {
    broadcast::channel(1).1
}

impl Conversation {
    /// A conversation with nothing reported yet, which leaves `table`
    /// when it ends.
    pub(crate) fn new(id: ConversationId, table: Weak<Table>) -> Self {
        let channels = Channels {
            events: broadcast::channel(EVENT_CAPACITY).0,
            deltas: broadcast::channel(DELTA_CAPACITY).0,
            errors: broadcast::channel(ERROR_CAPACITY).0,
        };
        Self {
            core: Arc::new(Core {
                id,
                transcript: Transcript::new(),
                channels: Mutex::new(Some(channels)),
                state: watch::Sender::new(SessionState::Alive),
                input: Mutex::default(),
                terminal: Mutex::new(None),
                table,
            }),
        }
    }

    /// The conversation's id.
    #[must_use]
    pub fn id(&self) -> &ConversationId {
        &self.core.id
    }

    /// Where the run stands: [`SessionState::Alive`] until a close,
    /// [`SessionState::Closing`] while a close drops the run, and
    /// [`SessionState::Closed`] once the run has ended or been dropped.
    #[must_use]
    pub fn state(&self) -> SessionState {
        *self.core.state.borrow()
    }

    /// A terminal failure is retained for sockets that missed its broadcast.
    #[must_use]
    pub fn terminal_failure(&self) -> Option<String> {
        lock(&self.core.terminal).clone()
    }

    /// Subscribes to the conversation's events from this call on.
    /// Subscribe first, then read [`Conversation::transcript`] past the
    /// last seen index, and skip live events below the cursor: nothing is
    /// lost between the two.
    #[must_use]
    pub fn subscribe_events(&self) -> broadcast::Receiver<SessionEvent> {
        lock(&self.core.channels)
            .as_ref()
            .map_or_else(closed, |channels| channels.events.subscribe())
    }

    /// Subscribes to the conversation's live deltas from this call on.
    #[must_use]
    pub fn subscribe_deltas(&self) -> broadcast::Receiver<Delta> {
        lock(&self.core.channels)
            .as_ref()
            .map_or_else(closed, |channels| channels.deltas.subscribe())
    }

    /// Subscribes to the conversation's failure reports from this call
    /// on. Ephemeral like the deltas.
    #[must_use]
    pub fn subscribe_errors(&self) -> broadcast::Receiver<SessionFailure> {
        lock(&self.core.channels)
            .as_ref()
            .map_or_else(closed, |channels| channels.errors.subscribe())
    }

    /// The transcript from index `from` on, read from memory. Each entry
    /// carries the index and reply stamp the live
    /// [`Conversation::subscribe_events`] stream gave the same event.
    #[must_use]
    pub fn transcript(&self, from: u64) -> Vec<SessionEvent> {
        self.core.transcript.since(from)
    }

    /// Queue a message once the driver has announced its first wait.
    #[must_use]
    pub fn send_input(&self, text: String) -> bool {
        self.send(ChatCommand::Input(text))
    }

    fn send(&self, command: ChatCommand) -> bool {
        let input = lock(&self.core.input);
        input.ready
            && self.state() == SessionState::Alive
            && input
                .commands
                .as_ref()
                .is_some_and(|queue| queue.send(command).is_ok())
    }

    /// Whether the driver has reached its first wait.
    #[must_use]
    pub fn input_opened(&self) -> bool {
        lock(&self.core.input).ready
    }

    /// Stop the current round without clearing queued input.
    pub fn stop_round(&self) {
        self.send(ChatCommand::Stop);
    }

    /// Cancel the run. An unstarted conversation closes immediately.
    /// An active one stays `Closing` until its driver drops.
    pub fn close(&self) {
        // Serialize cancellation with driver registration. Only a registered
        // driver has an Ending guard that can finish the close for us.
        let input = lock(&self.core.input);
        if self.state() != SessionState::Alive {
            return;
        }
        self.core
            .state
            .send_modify(|state| *state = state.canceled());
        if input.commands.is_none() {
            drop(input);
            self.end();
        }
    }

    /// Resolves once the conversation has ended and left its table.
    pub async fn ended(&self) {
        reached(&self.core.state, |state| state == SessionState::Closed).await;
    }

    /// Drive the conversation until completion, failure or close. A
    /// close drops the future, including pending setup and active work.
    pub async fn run<F>(&self, drive: impl FnOnce(mpsc::UnboundedReceiver<ChatCommand>) -> F)
    where
        F: Future<Output = Result<(), String>>,
    {
        let commands = {
            let mut input = lock(&self.core.input);
            if self.state() != SessionState::Alive || input.commands.is_some() {
                return;
            }
            let (send, commands) = mpsc::unbounded_channel();
            input.commands = Some(send);
            commands
        };
        let _ending = Ending(self);
        tokio::select! {
            biased;
            () = reached(&self.core.state, |state| state != SessionState::Alive) => {}
            result = drive(commands) => {
                if let Err(message) = result {
                    self.report(FailureKind::Terminal, message);
                }
            }
        }
    }

    /// Add a display event to both history and the live stream.
    pub fn publish(&self, event: ChatEvent) {
        match &event {
            ChatEvent::AwaitingInput => lock(&self.core.input).ready = true,
            ChatEvent::UserMessage(text) => {
                if let Some(table) = self.core.table.upgrade() {
                    table.message(self.id(), text);
                }
            }
            _ => {}
        }
        self.core.transcript.push(event, |entry| {
            if let Some(channels) = lock(&self.core.channels).as_ref()
                && channels.events.receiver_count() > 0
            {
                let _ = channels.events.send(entry.clone());
            }
        });
    }

    /// Send an ephemeral preview. Its final display event uses the same `reply`.
    pub fn publish_delta(&self, reply: u64, kind: DeltaKind, content: String) {
        // A Plugin produces progress inline. Drop a busy update rather than
        // waiting for an attachment or a closing conversation.
        let channels = match kind {
            DeltaKind::Tool(_) => {
                let Ok(channels) = self.core.channels.try_lock() else {
                    return;
                };
                channels
            }
            _ => lock(&self.core.channels),
        };
        if let Some(channels) = channels.as_ref() {
            // No receiver means no client is attached; deltas are
            // ephemeral and the completed-reply event is the repair.
            let _ = channels.deltas.send(Delta {
                kind,
                content,
                reply,
            });
        }
    }

    /// Reports one operator-facing failure of `kind` with its display
    /// `message`. No receiver means no client is attached; reports are
    /// ephemeral by design.
    pub fn report(&self, kind: FailureKind, message: String) {
        if kind == FailureKind::Terminal {
            *lock(&self.core.terminal) = Some(message.clone());
        }
        if let Some(channels) = lock(&self.core.channels).as_ref() {
            let _ = channels.errors.send(SessionFailure { kind, message });
        }
    }

    /// Ends the conversation once its run has: the state is `Closed`, the
    /// channels close, and the conversation leaves its table.
    fn end(&self) {
        if let Some(table) = self.core.table.upgrade() {
            table.remove(&self.core.id);
        }
        lock(&self.core.channels).take();
        let mut input = lock(&self.core.input);
        input.commands.take();
        self.core.state.send_modify(|state| *state = state.done());
    }
}

impl PartialEq for Conversation {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.core, &other.core)
    }
}

impl Eq for Conversation {}

async fn reached(state: &watch::Sender<SessionState>, goal: impl Fn(SessionState) -> bool) {
    let mut state = state.subscribe();
    let _ = state.wait_for(|state| goal(*state)).await;
}

struct Ending<'a>(&'a Conversation);

impl Drop for Ending<'_> {
    fn drop(&mut self) {
        self.0.end();
    }
}

/// Locks one of the core's slots. Every write is one store, so a poisoned
/// lock still holds a usable value.
fn lock<T>(slot: &Mutex<T>) -> MutexGuard<'_, T> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}
