use core::fmt::Debug;
use core::hash::Hash;

use crate::compat::*;

/// An event accepted by a state machine.
///
/// Transitions match on [`Event::Key`], not on the payload. This keeps the
/// transition table deterministic and hashable while guards and actions still
/// receive the full event value.
pub trait Event: Clone + Debug + Send + Sync + 'static {
    /// Stable identity of the event.
    type Key: Clone + Eq + Hash + Debug + Send + Sync + 'static;

    /// Returns the event's transition key.
    fn key(&self) -> Self::Key;
}

/// A typed header value carried by an event envelope.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum HeaderValue {
    String(String),
    I64(i64),
    U64(u64),
    F64(f64),
    Bool(bool),
    Bytes(Vec<u8>),
    /// JSON-encoded text.
    Json(String),
}

impl HeaderValue {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(value) | Self::Json(value) => Some(value),
            _ => None,
        }
    }
}

impl From<&str> for HeaderValue {
    fn from(value: &str) -> Self {
        Self::String(value.to_string())
    }
}

impl From<String> for HeaderValue {
    fn from(value: String) -> Self {
        Self::String(value)
    }
}

impl From<i64> for HeaderValue {
    fn from(value: i64) -> Self {
        Self::I64(value)
    }
}

impl From<u64> for HeaderValue {
    fn from(value: u64) -> Self {
        Self::U64(value)
    }
}

impl From<f64> for HeaderValue {
    fn from(value: f64) -> Self {
        Self::F64(value)
    }
}

impl From<bool> for HeaderValue {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<Vec<u8>> for HeaderValue {
    fn from(value: Vec<u8>) -> Self {
        Self::Bytes(value)
    }
}

/// A string-keyed map of event metadata.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HeaderMap {
    values: HashMap<String, HeaderValue>,
}

impl HeaderMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, name: impl Into<String>, value: impl Into<HeaderValue>) {
        self.values.insert(name.into(), value.into());
    }

    pub fn get(&self, name: &str) -> Option<&HeaderValue> {
        self.values.get(name)
    }

    pub fn remove(&mut self, name: &str) -> Option<HeaderValue> {
        self.values.remove(name)
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &HeaderValue)> {
        self.values
            .iter()
            .map(|(name, value)| (name.as_str(), value))
    }
}

/// An event plus the metadata that travels with it.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, PartialEq)]
pub struct EventEnvelope<E> {
    payload: E,
    headers: HeaderMap,
    correlation_id: Option<String>,
    timestamp_millis: Option<u64>,
}

impl<E> EventEnvelope<E> {
    pub fn new(payload: E) -> Self {
        Self {
            payload,
            headers: HeaderMap::new(),
            correlation_id: None,
            timestamp_millis: None,
        }
    }

    pub fn payload(&self) -> &E {
        &self.payload
    }

    pub fn headers(&self) -> &HeaderMap {
        &self.headers
    }

    pub fn headers_mut(&mut self) -> &mut HeaderMap {
        &mut self.headers
    }

    pub fn correlation_id(&self) -> Option<&str> {
        self.correlation_id.as_deref()
    }

    pub fn timestamp_millis(&self) -> Option<u64> {
        self.timestamp_millis
    }

    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<HeaderValue>) -> Self {
        self.headers.insert(name, value);
        self
    }

    pub fn with_correlation_id(mut self, correlation_id: impl Into<String>) -> Self {
        self.correlation_id = Some(correlation_id.into());
        self
    }

    pub fn with_timestamp_millis(mut self, timestamp_millis: u64) -> Self {
        self.timestamp_millis = Some(timestamp_millis);
        self
    }
}

impl<E> From<E> for EventEnvelope<E> {
    fn from(payload: E) -> Self {
        Self::new(payload)
    }
}

/// Default capacity of the follow-up event queue.
pub const DEFAULT_EVENT_QUEUE_CAPACITY: usize = 1024;

pub(crate) struct EventQueue<E> {
    events: VecDeque<EventEnvelope<E>>,
    capacity: usize,
    overflowed: bool,
}

impl<E> EventQueue<E> {
    pub(crate) fn new() -> Self {
        Self::with_capacity(DEFAULT_EVENT_QUEUE_CAPACITY)
    }

    pub(crate) fn with_capacity(capacity: usize) -> Self {
        Self {
            events: VecDeque::new(),
            capacity,
            overflowed: false,
        }
    }

    pub(crate) fn capacity(&self) -> usize {
        self.capacity
    }

    pub(crate) fn push(&mut self, event: EventEnvelope<E>) {
        if self.events.len() >= self.capacity {
            self.overflowed = true;
            return;
        }
        self.events.push_back(event);
    }

    pub(crate) fn pop(&mut self) -> Option<EventEnvelope<E>> {
        self.events.pop_front()
    }

    pub(crate) fn is_full(&self) -> bool {
        self.events.len() >= self.capacity
    }

    pub(crate) fn take_overflow(&mut self) -> bool {
        core::mem::take(&mut self.overflowed)
    }

    pub(crate) fn clear(&mut self) {
        self.events.clear();
        self.overflowed = false;
    }
}
