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
	/// Progress of one staged upload (see [`UploadBegin`]); only to the tab that sent it.
	Upload(UploadStatus),
}

/// Browser → server.
#[derive(Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum ClientMessage {
	Hello(Hello),
	Action(Action),
	Ping {
		nonce: u64,
	},
	/// Announces files whose bytes follow as [`binary::UPLOAD_DATA`] frames.
	UploadBegin(UploadBegin),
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
	/// A completely received [`UploadBegin`] whose files this command sends (a `Send` with
	/// attachments). Absent for every other command.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub upload: Option<u64>,
}

/// Most files in one upload (Discord's own limit).
pub const MAX_UPLOAD_FILES: usize = 10;
/// Most bytes in one upload from the browser. Lower than Discord's own maximum: the bridge
/// stages the bytes on disk, and the browser reads them from the chosen files as it sends.
pub const MAX_UPLOAD_BYTES: u64 = 100 * 1024 * 1024;
/// Largest payload in one [`binary::UPLOAD_DATA`] frame.
pub const MAX_UPLOAD_CHUNK: usize = 256 * 1024;

/// Files the browser is about to send. Their bytes follow, in order and back to back, as
/// [`binary::UPLOAD_DATA`] frames tagged with `upload_id`; file boundaries come from `size`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadBegin {
	/// Chosen by the browser, unique per connection.
	pub upload_id: u64,
	pub files: Vec<UploadFile>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadFile {
	pub name: String,
	pub size: u64,
	pub spoiler: bool,
}

impl UploadBegin {
	/// Checks the limits both sides enforce.
	pub fn check(&self) -> Result<u64, &'static str> {
		if self.files.is_empty() || self.files.len() > MAX_UPLOAD_FILES {
			return Err("Choose between 1 and 10 files");
		}
		if self
			.files
			.iter()
			.any(|file| file.size == 0 || file.name.is_empty() || file.name.len() > 255)
		{
			return Err("Files must be nonempty, with names up to 255 bytes");
		}
		let total = self.files.iter().map(|file| file.size).sum::<u64>();
		if total > MAX_UPLOAD_BYTES {
			return Err("Files sent from the browser are limited to 100 MB together");
		}
		Ok(total)
	}
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadStatus {
	pub upload_id: u64,
	pub state: UploadState,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UploadState {
	/// The bridge has every byte; the `Action` that sends them may follow.
	Received,
	/// Discord is receiving the files.
	Uploading {
		sent: u64,
		total: u64,
	},
	/// Discord challenged the send; the browser cannot solve challenges yet.
	Verifying,
	Sending,
	Finished,
	Cancelled,
	Failed(String),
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
	/// Upload bytes, browser → bridge: `[0x02][upload_id: u64 big-endian][bytes]`.
	pub const UPLOAD_DATA: u8 = 0x02;

	/// One upload frame.
	pub fn upload_frame(upload_id: u64, bytes: &[u8]) -> Vec<u8> {
		let mut frame = Vec::with_capacity(9 + bytes.len());
		frame.push(UPLOAD_DATA);
		frame.extend(upload_id.to_be_bytes());
		frame.extend(bytes);
		frame
	}

	/// The upload id and bytes of an [`UPLOAD_DATA`] payload (after [`split`]).
	pub fn upload_payload(payload: &[u8]) -> Option<(u64, &[u8])> {
		let (id, bytes) = payload.split_first_chunk::<8>()?;
		Some((u64::from_be_bytes(*id), bytes))
	}

	/// Splits a binary frame into its channel byte and payload.
	pub fn split(frame: &[u8]) -> Option<(u8, &[u8])> {
		frame
			.split_first()
			.map(|(channel, payload)| (*channel, payload))
	}
}
