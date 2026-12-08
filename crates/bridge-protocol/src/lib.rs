//! The Sereinwasm bridge wire protocol, shared by the browser (`apps/web`, wasm32) and the
//! native bridge (`apps/bridge`).
//!
//! Text WebSocket frames carry one JSON envelope each: `{"v":1,"type":"...","data":{...}}`.
//! The payloads reuse `client-core`'s own `Command` and `Event` types (their `serde` feature),
//! so the browser applies exactly the events the desktop app's connection layer produces, and
//! the bridge executes exactly the commands the desktop UI emits.
//!
//! Binary frames are reserved for media; see [`binary`].
use serde::{Deserialize, Serialize};

/// Bumped on any incompatible change; both sides refuse other versions.
pub const PROTOCOL_VERSION: u32 = 1;
/// Largest text frame either side accepts. A snapshot of a large account is the biggest message.
pub const MAX_TEXT_FRAME_BYTES: usize = 32 * 1024 * 1024;

/// Server → browser.
#[derive(Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum ServerMessage {
	Hello(Hello),
	/// Complete state for a fresh `client_core::State`: apply `events` in order. Sent after every
	/// (re)connect; it replaces whatever the tab held before.
	Snapshot(Snapshot),
	/// One delta, in order, after the snapshot.
	Event(EventFrame),
	/// The bridge accepted or refused one `Action`. Its effects arrive as `Event`s.
	ActionResult(ActionResult),
	Error(ErrorFrame),
	Pong {
		nonce: u64,
	},
}

/// Browser → server.
#[derive(Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum ClientMessage {
	Hello(Hello),
	Action(Action),
	Ping { nonce: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
	pub protocol_version: u32,
	/// Identifies the build that produced the sender, for diagnostics only.
	pub build_id: String,
}

#[derive(Serialize, Deserialize)]
pub struct Snapshot {
	/// The connection generation the events belong to (`client_core::Envelope::generation`).
	pub generation: u64,
	pub events: Vec<client_core::Event>,
}

#[derive(Serialize, Deserialize)]
pub struct EventFrame {
	pub generation: u64,
	pub event: client_core::Event,
}

/// One command the browser's UI produced, exactly as the desktop app would dispatch it.
#[derive(Serialize, Deserialize)]
pub struct Action {
	/// Chosen by the browser, unique per connection; echoed in `ActionResult`.
	pub request_id: u64,
	pub command: client_core::Command,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionResult {
	pub request_id: u64,
	pub result: Result<(), String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
	/// The peer speaks another protocol version.
	Version,
	/// A frame could not be decoded or broke a limit.
	Malformed,
	/// The bridge cannot reach Discord right now.
	Unavailable,
	Internal,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorFrame {
	pub code: ErrorCode,
	pub message: String,
}

#[derive(Serialize)]
struct OutEnvelope<'a, T> {
	v: u32,
	#[serde(flatten)]
	body: &'a T,
}

#[derive(Debug, PartialEq, Eq)]
pub enum DecodeError {
	TooLarge(usize),
	Version(u32),
	Json(String),
}
impl std::fmt::Display for DecodeError {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			Self::TooLarge(bytes) => write!(f, "frame of {bytes} bytes exceeds the limit"),
			Self::Version(v) => write!(f, "unsupported protocol version {v}"),
			Self::Json(error) => write!(f, "malformed frame: {error}"),
		}
	}
}
impl std::error::Error for DecodeError {}

/// Encodes one message into its text-frame envelope.
pub fn encode<T: Serialize>(message: &T) -> Result<String, serde_json::Error> {
	serde_json::to_string(&OutEnvelope {
		v: PROTOCOL_VERSION,
		body: message,
	})
}

/// Decodes one text frame, enforcing the size limit and protocol version.
///
/// The envelope is read first with `data` left raw, then the message is decoded from
/// `{"type":..,"data":..}` with the tag ahead of the content, so serde streams it without
/// buffering (buffering cannot hold the `i128` timestamps messages carry).
pub fn decode<T: for<'de> Deserialize<'de>>(text: &str) -> Result<T, DecodeError> {
	if text.len() > MAX_TEXT_FRAME_BYTES {
		return Err(DecodeError::TooLarge(text.len()));
	}
	#[derive(Deserialize)]
	struct Raw<'a> {
		v: u32,
		#[serde(rename = "type", borrow)]
		kind: std::borrow::Cow<'a, str>,
		#[serde(borrow)]
		data: Option<&'a serde_json::value::RawValue>,
	}
	let json = |error: serde_json::Error| DecodeError::Json(error.to_string());
	let raw: Raw<'_> = serde_json::from_str(text).map_err(json)?;
	if raw.v != PROTOCOL_VERSION {
		return Err(DecodeError::Version(raw.v));
	}
	let kind = serde_json::to_string(raw.kind.as_ref()).map_err(json)?;
	let data = raw.data.map_or("null", serde_json::value::RawValue::get);
	let mut tagged = String::with_capacity(kind.len() + data.len() + 20);
	tagged.push_str("{\"type\":");
	tagged.push_str(&kind);
	tagged.push_str(",\"data\":");
	tagged.push_str(data);
	tagged.push('}');
	serde_json::from_str(&tagged).map_err(json)
}

/// Binary WebSocket frames: `[channel byte][payload]`.
///
/// Reserved, not implemented in v1: channel [`binary::VOICE_AUDIO`] will carry voice audio
/// between the browser (Web Audio/WebCodecs) and the bridge's native voice session, so adding
/// voice later does not change the text protocol. Until then both sides drop binary frames.
pub mod binary {
	/// Voice audio frames (reserved).
	pub const VOICE_AUDIO: u8 = 0x01;

	/// Splits a binary frame into its channel byte and payload.
	pub fn split(frame: &[u8]) -> Option<(u8, &[u8])> {
		frame
			.split_first()
			.map(|(channel, payload)| (*channel, payload))
	}
}
