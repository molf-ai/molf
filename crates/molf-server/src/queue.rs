//! Durable messages waiting for an agent's next idle turn (D421).

use molf_proto::{CallError, ErrorCode, QueuedMessage, RefusedReason};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub id: u64,
    pub text: String,
    /// A partial paste must never be retried automatically.
    #[serde(default)]
    pub delivery_failed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Queue {
    pub items: Vec<Message>,
    next_id: u64,
    #[serde(skip)]
    pub in_flight: Option<u64>,
    #[serde(skip)]
    pub awaiting_turn: bool,
}

impl Default for Queue {
    fn default() -> Self {
        Self { items: Vec::new(), next_id: 1, in_flight: None, awaiting_turn: false }
    }
}

impl Queue {
    pub fn enqueue(&mut self, text: String) -> Result<u64, CallError> {
        if text.len() > 1024 * 1024 {
            return Err(CallError::new(ErrorCode::TooLarge));
        }
        if self.items.len() >= 128 || self.items.iter().map(|m| m.text.len()).sum::<usize>() + text.len() > 1024 * 1024
        {
            return Err(CallError::refused(RefusedReason::QueueFull));
        }
        let id = self.next_id;
        self.next_id = id
            .checked_add(1)
            .filter(|id| *id < (1 << 53))
            .ok_or_else(|| CallError::refused(RefusedReason::QueueFull))?;
        self.items.push(Message { id, text, delivery_failed: false });
        Ok(id)
    }

    pub fn dequeue(&mut self, id: u64) -> Result<(), CallError> {
        if self.in_flight == Some(id) {
            return Err(CallError::refused(RefusedReason::Busy));
        }
        let index = self.items.iter().position(|m| m.id == id).ok_or_else(|| CallError::new(ErrorCode::Missing))?;
        self.items.remove(index);
        Ok(())
    }

    pub fn preview(&self) -> Vec<QueuedMessage> {
        self.items
            .iter()
            .map(|m| QueuedMessage {
                id: m.id,
                preview: m.text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(140).collect(),
                delivery_failed: m.delivery_failed,
            })
            .collect()
    }

    pub fn claim(&mut self, idle: bool) -> Option<Message> {
        if !idle || self.in_flight.is_some() || self.awaiting_turn {
            return None;
        }
        let message = self.items.first().filter(|m| !m.delivery_failed)?.clone();
        self.in_flight = Some(message.id);
        self.awaiting_turn = true;
        Some(message)
    }
}
