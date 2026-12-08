//! Every message type survives encode → decode, and the frame guards hold.
use bridge_protocol::{
	Action, ActionResult, ClientMessage, DecodeError, ErrorCode, ErrorFrame, EventFrame, Hello,
	ServerMessage, Snapshot, decode, encode,
};
use client_core::{Command, Event};
use model::{Id, MessagePatch, Patch};

/// Encodes, decodes and re-encodes; the two encodings must match byte for byte, which also
/// proves nothing was dropped on the way through.
fn round_trip<T: serde::Serialize + for<'de> serde::Deserialize<'de>>(message: &T) -> String {
	let first = encode(message).expect("encode");
	let decoded: T = decode(&first).expect("decode");
	let second = encode(&decoded).expect("re-encode");
	assert_eq!(first, second);
	first
}

fn hello() -> Hello {
	Hello {
		protocol_version: bridge_protocol::PROTOCOL_VERSION,
		build_id: "test".into(),
	}
}

fn sample_events() -> Vec<Event> {
	let channel = Id(21);
	let mut message = test_support::message(500, channel);
	message.edited = true;
	message.edited_at = Some(1_700_000_000_000);
	let state = test_support::demo_state();
	let user = state.user.clone().expect("demo user");
	vec![
		Event::Ready {
			permissions: Default::default(),
			user,
			guilds: state.guilds.clone(),
			channels: state.channels.clone(),
		},
		Event::History {
			channel,
			request: 7,
			older: true,
			messages: vec![message.clone(), test_support::message(2, channel)],
		},
		Event::Message(message),
		Event::Patch(MessagePatch {
			poll: Patch::Value(None),
			sticker_items: Patch::Absent,
			flags: Patch::Null,
			components: Patch::Absent,
			application_id: Patch::Value(Id(9)),
			extra_content: Default::default(),
			reactions: Patch::Absent,
			id: Id(500),
			channel,
			content: Patch::Value("edited".into()),
			mentions: Patch::Absent,
			edited: Patch::Value(-5),
			embeds: Patch::Absent,
			embeds_suppressed: Patch::Value(true),
			attachments: Patch::Absent,
		}),
		Event::Delete { channel, id: Id(3) },
		Event::Typing(client_core::typing::Signal {
			channel,
			user: Id(2),
			timestamp: 1,
		}),
		Event::SendResult {
			nonce: "n".into(),
			result: Err(client_core::auth::Failure::ProtocolAt("Fixture label")),
		},
		Event::Failure(client_core::auth::Failure::CapacityAt("Another label")),
		Event::Disconnected,
		Event::Resumed,
	]
}

#[test]
fn server_messages_round_trip() {
	round_trip(&ServerMessage::Hello(hello()));
	round_trip(&ServerMessage::Snapshot(Snapshot {
		generation: 3,
		events: sample_events(),
	}));
	for event in sample_events() {
		round_trip(&ServerMessage::Event(EventFrame {
			generation: 3,
			event,
		}));
	}
	for result in [Ok(()), Err("refused".to_owned())] {
		round_trip(&ServerMessage::ActionResult(ActionResult {
			request_id: 1,
			result,
		}));
	}
	round_trip(&ServerMessage::Error(ErrorFrame {
		code: ErrorCode::Version,
		message: "x".into(),
	}));
	round_trip(&ServerMessage::Pong { nonce: 5 });
}

#[test]
fn client_messages_round_trip() {
	round_trip(&ClientMessage::Hello(hello()));
	round_trip(&ClientMessage::Ping { nonce: 9 });
	for command in [
		Command::Send {
			sticker: None,
			channel: Id(21),
			content: "hello <@2>".into(),
			nonce: "123".into(),
			reply: None,
		},
		Command::History {
			channel: Id(21),
			before: Some(Id(500)),
			after: None,
			request: 4,
		},
	] {
		round_trip(&ClientMessage::Action(Action {
			request_id: 2,
			command,
			upload: None,
		}));
	}
}

#[test]
fn envelope_shape_is_versioned_and_tagged() {
	let text = encode(&ClientMessage::Ping { nonce: 1 }).unwrap();
	let value: serde_json::Value = serde_json::from_str(&text).unwrap();
	assert_eq!(value["v"], 1);
	assert_eq!(value["type"], "ping");
	assert_eq!(value["data"]["nonce"], 1);
}

#[test]
fn rejects_other_versions_and_oversized_frames() {
	let text = encode(&ClientMessage::Ping { nonce: 1 })
		.unwrap()
		.replacen("\"v\":1", "\"v\":2", 1);
	assert_eq!(
		decode::<ClientMessage>(&text).err(),
		Some(DecodeError::Version(2))
	);
	let huge = " ".repeat(bridge_protocol::MAX_TEXT_FRAME_BYTES + 1);
	assert!(matches!(
		decode::<ClientMessage>(&huge),
		Err(DecodeError::TooLarge(_))
	));
	assert!(matches!(
		decode::<ClientMessage>("{\"v\":1,\"type\":\"nope\"}"),
		Err(DecodeError::Json(_))
	));
}

#[test]
fn session_secrets_never_encode() {
	let secret = client_core::auth::SessionSecret::from_owner_input(
		"MTIzNDU2Nzg5MDEyMzQ1Njc4.Synthc.not-a-real-token-only-a-fixture".into(),
	)
	.expect("synthetic token shape");
	let frame = ServerMessage::Event(EventFrame {
		generation: 1,
		event: Event::TokenRefreshed(std::sync::Arc::new(secret)),
	});
	let error = encode(&frame).expect_err("secrets must not serialize");
	assert!(!error.to_string().contains("not-a-real-token"));
}

#[test]
fn binary_frames_split_by_channel() {
	assert_eq!(
		bridge_protocol::binary::split(&[bridge_protocol::binary::VOICE_AUDIO, 7, 8]),
		Some((0x01, &[7_u8, 8][..]))
	);
	assert_eq!(bridge_protocol::binary::split(&[]), None);
}

#[test]
fn uploads_round_trip_and_check_limits() {
	use bridge_protocol::{
		MAX_UPLOAD_BYTES, UploadBegin, UploadFile, UploadState, UploadStatus, binary,
	};
	let begin = UploadBegin {
		upload_id: 9,
		files: vec![UploadFile {
			name: "photo.png".into(),
			size: 12,
			spoiler: true,
		}],
	};
	assert_eq!(begin.check(), Ok(12));
	round_trip(&ClientMessage::UploadBegin(begin.clone()));
	round_trip(&ServerMessage::Upload(UploadStatus {
		upload_id: 9,
		state: UploadState::Uploading { sent: 3, total: 12 },
	}));
	round_trip(&ServerMessage::Upload(UploadStatus {
		upload_id: 9,
		state: UploadState::Failed("no".into()),
	}));
	// An action without an upload keeps the old shape (no `upload` key).
	let plain = encode(&ClientMessage::Ping { nonce: 1 }).unwrap();
	assert!(!plain.contains("upload"));

	let empty = UploadBegin {
		files: vec![],
		..begin.clone()
	};
	assert!(empty.check().is_err());
	let mut big = begin.clone();
	big.files[0].size = MAX_UPLOAD_BYTES + 1;
	assert!(big.check().is_err());
	let mut many = begin.clone();
	many.files = vec![begin.files[0].clone(); 11];
	assert!(many.check().is_err());
	let mut unnamed = begin;
	unnamed.files[0].name.clear();
	assert!(unnamed.check().is_err());

	let frame = binary::upload_frame(0x0102_0304_0506_0708, b"abc");
	let (channel, payload) = binary::split(&frame).unwrap();
	assert_eq!(channel, binary::UPLOAD_DATA);
	assert_eq!(
		binary::upload_payload(payload),
		Some((0x0102_0304_0506_0708, &b"abc"[..]))
	);
	assert_eq!(binary::upload_payload(&[1, 2, 3]), None);
}
