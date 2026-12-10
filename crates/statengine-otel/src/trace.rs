//! W3C trace context propagation through event headers.
//!
//! [`TraceContext`] parses and formats the `traceparent` header and carries an
//! optional `tracestate`. It is dependency-free so services can propagate
//! context without linking an OpenTelemetry SDK; an OTel subscriber can use the
//! extracted ids when creating spans.

use core::fmt;

use statengine_core::{HeaderMap, HeaderValue};

/// A W3C `traceparent` context carried by event headers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceContext {
    trace_id: [u8; 16],
    span_id: [u8; 8],
    sampled: bool,
    trace_state: Option<String>,
}

impl TraceContext {
    /// Creates a context from raw ids. Zero ids are rejected.
    pub fn new(trace_id: [u8; 16], span_id: [u8; 8], sampled: bool) -> Option<Self> {
        if trace_id == [0; 16] || span_id == [0; 8] {
            return None;
        }
        Some(Self {
            trace_id,
            span_id,
            sampled,
            trace_state: None,
        })
    }

    pub fn trace_id(&self) -> [u8; 16] {
        self.trace_id
    }

    pub fn span_id(&self) -> [u8; 8] {
        self.span_id
    }

    pub fn sampled(&self) -> bool {
        self.sampled
    }

    pub fn trace_state(&self) -> Option<&str> {
        self.trace_state.as_deref()
    }

    /// Attaches a `tracestate` value.
    pub fn with_trace_state(mut self, state: impl Into<String>) -> Self {
        self.trace_state = Some(state.into());
        self
    }

    /// Lowercase hexadecimal trace id.
    pub fn trace_id_hex(&self) -> String {
        encode_hex(&self.trace_id)
    }

    /// Lowercase hexadecimal parent span id.
    pub fn span_id_hex(&self) -> String {
        encode_hex(&self.span_id)
    }

    /// Formats the `traceparent` header value.
    pub fn traceparent(&self) -> String {
        let flags = if self.sampled { "01" } else { "00" };
        format!("00-{}-{}-{flags}", self.trace_id_hex(), self.span_id_hex())
    }

    /// Parses a `traceparent` header value.
    ///
    /// Only version `00` is supported. Ids must be lowercase hexadecimal and
    /// non-zero; version `00` must have exactly four dash-separated parts.
    pub fn parse_traceparent(value: &str) -> Result<Self, TraceError> {
        let mut parts = value.split('-');
        let version = parts.next().ok_or(TraceError::Format)?;
        let trace_id = parts.next().ok_or(TraceError::Format)?;
        let span_id = parts.next().ok_or(TraceError::Format)?;
        let flags = parts.next().ok_or(TraceError::Format)?;
        if parts.next().is_some() {
            return Err(TraceError::Format);
        }

        let version = decode_hex::<1>(version).ok_or(TraceError::Format)?[0];
        if version != 0 {
            return Err(TraceError::UnsupportedVersion(format!("{version:02x}")));
        }

        let trace_id = decode_hex::<16>(trace_id).ok_or(TraceError::TraceId)?;
        if trace_id == [0; 16] {
            return Err(TraceError::TraceId);
        }
        let span_id = decode_hex::<8>(span_id).ok_or(TraceError::SpanId)?;
        if span_id == [0; 8] {
            return Err(TraceError::SpanId);
        }
        let flags = decode_hex::<1>(flags).ok_or(TraceError::Flags)?[0];

        Ok(Self {
            trace_id,
            span_id,
            sampled: flags & 1 == 1,
            trace_state: None,
        })
    }

    /// Extracts a context from `traceparent` / `tracestate` headers.
    ///
    /// Missing or invalid headers yield `None`.
    pub fn extract(headers: &HeaderMap) -> Option<Self> {
        let value = headers.get("traceparent")?.as_str()?;
        let mut context = Self::parse_traceparent(value).ok()?;
        context.trace_state = headers
            .get("tracestate")
            .and_then(HeaderValue::as_str)
            .map(str::to_string);
        Some(context)
    }

    /// Writes `traceparent` and `tracestate` headers.
    ///
    /// A missing `tracestate` removes any stale value.
    pub fn inject(&self, headers: &mut HeaderMap) {
        headers.insert("traceparent", self.traceparent());
        match &self.trace_state {
            Some(state) => {
                headers.insert("tracestate", state.clone());
            }
            None => {
                headers.remove("tracestate");
            }
        }
    }
}

/// Why a `traceparent` value could not be parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TraceError {
    Format,
    UnsupportedVersion(String),
    TraceId,
    SpanId,
    Flags,
}

impl fmt::Display for TraceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Format => f.write_str("malformed traceparent"),
            Self::UnsupportedVersion(version) => {
                write!(f, "unsupported traceparent version `{version}`")
            }
            Self::TraceId => f.write_str("invalid trace id"),
            Self::SpanId => f.write_str("invalid span id"),
            Self::Flags => f.write_str("invalid trace flags"),
        }
    }
}

impl std::error::Error for TraceError {}

fn decode_hex<const N: usize>(value: &str) -> Option<[u8; N]> {
    if value.len() != N * 2 {
        return None;
    }
    let mut out = [0u8; N];
    let (pairs, _) = value.as_bytes().as_chunks::<2>();
    for (index, pair) in pairs.iter().enumerate() {
        out[index] = (hex_digit(pair[0])? << 4) | hex_digit(pair[1])?;
    }
    Some(out)
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[usize::from(byte >> 4)] as char);
        out.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    out
}
