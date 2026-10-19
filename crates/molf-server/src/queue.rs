//! Durable messages waiting for an agent's next idle turn (D421).

use molf_proto::{Attachment, CallError, ErrorCode, QueuedMessage, RefusedReason};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub id: u64,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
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
    pub fn enqueue(&mut self, text: String, attachments: Vec<Attachment>) -> Result<u64, CallError> {
        crate::submit::check(&text, &attachments)?;
        let len = payload_len(&text, &attachments);
        if len > 1024 * 1024 {
            return Err(CallError::new(ErrorCode::TooLarge));
        }
        if self.items.len() >= 128
            || self.items.iter().map(|m| payload_len(&m.text, &m.attachments)).sum::<usize>() + len > 1024 * 1024
        {
            return Err(CallError::refused(RefusedReason::QueueFull));
        }
        let id = self.next_id;
        self.next_id = id
            .checked_add(1)
            .filter(|id| *id < (1 << 53))
            .ok_or_else(|| CallError::refused(RefusedReason::QueueFull))?;
        self.items.push(Message { id, text, attachments, delivery_failed: false });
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

fn payload_len(text: &str, attachments: &[Attachment]) -> usize {
    text.len() + attachments.iter().map(|a| a.path.as_path().as_os_str().len() + size_of::<u32>()).sum::<usize>()
}

#[cfg(test)]
mod tests {
    use super::*;
    use molf_proto::WirePath;

    #[test]
    fn attachment_metadata_counts_towards_the_queue_limit() {
        let mut queue = Queue::default();
        let attachment = |len| Attachment { at: 0, path: WirePath::from("x".repeat(len).as_str()) };
        assert_eq!(queue.enqueue(String::new(), vec![attachment(1024 * 1024)]).unwrap_err().code, ErrorCode::TooLarge);
        queue.enqueue(String::new(), vec![attachment(600_000)]).unwrap();
        assert_eq!(
            queue.enqueue(String::new(), vec![attachment(600_000)]).unwrap_err().reason(),
            Some(RefusedReason::QueueFull)
        );
    }

    #[test]
    fn old_queues_restore_without_attachments_and_new_ones_keep_them() {
        let mut queue: Queue = serde_json::from_str(r#"{"items":[{"id":1,"text":"old"}],"next_id":2}"#).unwrap();
        assert!(queue.items[0].attachments.is_empty());
        let attachments = vec![Attachment { at: 0, path: WirePath::from("/r/1.png") }];
        queue.enqueue("new".into(), attachments.clone()).unwrap();
        let back: Queue = serde_json::from_str(&serde_json::to_string(&queue).unwrap()).unwrap();
        assert_eq!(back, queue);
        assert_eq!(back.items[1].attachments, attachments);
    }
}
