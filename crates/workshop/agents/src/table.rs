//! The conversation table: every running conversation by its id, which
//! is how a socket that reconnects finds its conversation again.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::watch;

use crate::conversation::Conversation;
use crate::protocol::ConversationId;
use crate::state::SessionState;

struct Entry {
    conversation: Conversation,
    last_message: u64,
    title: Option<String>,
}

#[derive(Default)]
struct Index {
    entries: HashMap<ConversationId, Entry>,
    sequence: u64,
}

pub(crate) struct Table {
    index: Mutex<Index>,
    changes: watch::Sender<()>,
}

impl Table {
    fn lock(&self) -> MutexGuard<'_, Index> {
        self.index.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Update the list at delivery, independent of socket or status
    /// subscribers that can lag behind the transcript.
    pub(crate) fn message(&self, id: &ConversationId, text: &str) {
        let mut index = self.lock();
        index.sequence += 1;
        let sequence = index.sequence;
        let Some(entry) = index.entries.get_mut(id) else {
            return;
        };
        let mut changed = entry.last_message == 0 || entry.last_message != sequence - 1;
        entry.last_message = sequence;
        if entry.title.is_none() {
            entry.title = conversation_title(text);
            changed |= entry.title.is_some();
        }
        drop(index);
        if changed {
            self.changes.send_replace(());
        }
    }

    pub(crate) fn remove(&self, id: &ConversationId) {
        self.lock().entries.remove(id);
        self.changes.send_replace(());
    }
}

/// A title is the first nonblank message, with whitespace folded and
/// the length bounded in characters so a paste cannot bloat every list.
fn conversation_title(text: &str) -> Option<String> {
    let mut title = String::new();
    let mut space = false;
    let mut remaining = 120;
    for ch in text.chars() {
        if ch.is_whitespace() {
            space = !title.is_empty();
            continue;
        }
        if space {
            if remaining < 2 {
                break;
            }
            title.push(' ');
            remaining -= 1;
            space = false;
        }
        title.push(ch);
        remaining -= 1;
        if remaining == 0 {
            break;
        }
    }
    (!title.is_empty()).then_some(title)
}

/// Workshop's running conversations, keyed by the id each launch mints.
/// Cheap to clone; every clone is the same table.
#[derive(Clone)]
pub struct Conversations {
    table: Arc<Table>,
}

impl Default for Conversations {
    fn default() -> Self {
        Self {
            table: Arc::new(Table {
                index: Mutex::default(),
                changes: watch::Sender::new(()),
            }),
        }
    }
}

impl fmt::Debug for Conversations {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Conversations")
            .field("running", &self.table.lock().entries.len())
            .finish()
    }
}

impl Conversations {
    /// An empty table.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Opens a conversation running the agent `agent` under a fresh id,
    /// and holds it until its run ends or [`close`](Self::close) ends it.
    /// Its run has not started: hand [`Conversation::run_harness`] the
    /// run's Harness.
    #[must_use]
    pub fn open(&self, agent: impl Into<String>) -> Conversation {
        let conversation = Conversation::new(
            ConversationId::fresh(),
            agent.into(),
            Arc::downgrade(&self.table),
        );
        self.table.lock().entries.insert(
            conversation.id().clone(),
            Entry {
                conversation: conversation.clone(),
                last_message: 0,
                title: None,
            },
        );
        conversation
    }

    /// The running conversation with this id, when one exists.
    #[must_use]
    pub fn get(&self, id: &ConversationId) -> Option<Conversation> {
        self.table
            .lock()
            .entries
            .get(id)
            .map(|entry| entry.conversation.clone())
    }

    /// Subscribe before reading the list so a concurrent change wakes the reader.
    #[must_use]
    pub fn subscribe_lists(&self) -> watch::Receiver<()> {
        self.table.changes.subscribe()
    }

    /// Conversations with operator input, most recently messaged first.
    #[must_use]
    pub fn list(&self) -> Vec<(Conversation, String)> {
        let mut rows: Vec<_> = self
            .table
            .lock()
            .entries
            .values()
            .filter(|entry| {
                entry.last_message != 0 && entry.conversation.state() == SessionState::Alive
            })
            .map(|entry| {
                (
                    entry.last_message,
                    entry.conversation.clone(),
                    entry
                        .title
                        .clone()
                        .unwrap_or_else(|| entry.conversation.agent().to_owned()),
                )
            })
            .collect();
        rows.sort_unstable_by_key(|row| std::cmp::Reverse(row.0));
        rows.into_iter()
            .map(|(_, conversation, title)| (conversation, title))
            .collect()
    }

    /// Drop every running conversation during server shutdown, including
    /// those waiting for a model and those detached from all sockets.
    pub async fn close_all(&self) {
        let entries = std::mem::take(&mut self.table.lock().entries);
        for entry in entries.values() {
            entry.conversation.close();
        }
        for entry in entries.into_values() {
            entry.conversation.ended().await;
        }
    }

    /// Ends the conversation with this id: its run is dropped unended, and
    /// it leaves the table once it is. Returns whether a conversation was
    /// ended. A handle still held sees the state reach `Closed` once the
    /// run is dropped.
    #[must_use]
    pub fn close(&self, id: &ConversationId) -> bool {
        let Some(conversation) = self.get(id) else {
            return false;
        };
        conversation.close();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversation_title_normalizes_whitespace_and_truncates_cleanly() {
        assert_eq!(conversation_title("   \n\t  "), None);
        assert_eq!(
            conversation_title("\n  line one\n\t line two  \n").as_deref(),
            Some("line one line two")
        );
        assert_eq!(
            conversation_title(&format!("{} tail", "é".repeat(119))),
            Some("é".repeat(119))
        );
        assert_eq!(
            conversation_title(&format!("{} bc", "a".repeat(118))),
            Some(format!("{} b", "a".repeat(118)))
        );
    }

    #[test]
    fn the_list_follows_operator_input_and_keeps_the_first_nonblank_title() {
        let sessions = Conversations::new();
        let first = sessions.open("chat");
        let second = sessions.open("chat");
        assert!(sessions.list().is_empty());
        sessions.table.message(first.id(), "   ");
        assert_eq!(sessions.list()[0].1, "chat");
        sessions.table.message(second.id(), "two");
        assert_eq!(sessions.list()[0].0, second);
        sessions.table.message(first.id(), "one");
        sessions.table.message(first.id(), "next");
        assert_eq!(
            sessions.list(),
            [(first, "one".to_owned()), (second, "two".to_owned())]
        );
    }
}
