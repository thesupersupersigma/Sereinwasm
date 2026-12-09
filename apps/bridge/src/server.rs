//! HTTP routes: `/healthz` (open), the web build at `/`, and the WebSocket, both behind Access.
use crate::{
	access::{self, Verifier},
	config::Config,
	discord::Discord,
	fake::Fake,
	hub::{self, Hub},
	log,
	media::{self, Media},
};
use axum::{
	Router,
	extract::{
		FromRef, Request, State,
		ws::{Message, WebSocket, WebSocketUpgrade},
	},
	http::StatusCode,
	middleware::{self, Next},
	response::{IntoResponse, Response},
	routing::get,
};
use bridge_protocol::{
	ActionResult, ClientMessage, ErrorCode, ErrorFrame, Hello, MAX_TEXT_FRAME_BYTES,
	MAX_UPLOAD_CHUNK, PROTOCOL_VERSION, ServerMessage, UploadState, UploadStatus, binary,
};
use client_core::Command;
use std::{
	path::{Path, PathBuf},
	sync::Arc,
	time::Duration,
};
use tokio::sync::{broadcast::error::RecvError, mpsc};

/// Where the session's commands go.
pub enum Backend {
	Fake(Arc<Fake>),
	Discord(Arc<Discord>),
}
impl Backend {
	fn execute(&self, command: Command) -> Result<(), String> {
		// Voice is postponed: never join a call nobody can hear, whatever a tab sends.
		if matches!(command, Command::Voice(_)) {
			return Err("Voice isn't available in the browser yet".into());
		}
		match self {
			Self::Fake(fake) => fake.execute(command),
			Self::Discord(discord) => discord.execute(command),
		}
	}

	/// A command that sends files the tab uploaded; `report` hears how the upload goes.
	fn upload(
		&self,
		command: Command,
		ready: crate::staging::Ready,
		report: impl Fn(UploadState) + Send + 'static,
	) -> Result<(), String> {
		match self {
			Self::Fake(fake) => {
				fake.send_files(command, &ready.files)?;
				let total = ready.files.iter().map(|file| file.size).sum();
				report(UploadState::Uploading { sent: total, total });
				report(UploadState::Finished);
				Ok(())
			}
			Self::Discord(discord) => discord.upload(command, ready, report),
		}
	}
}

#[derive(Clone)]
struct App {
	hub: Arc<Hub>,
	backend: Arc<Backend>,
	verifier: Option<Arc<Verifier>>,
	build_id: Arc<str>,
	media: Arc<Media>,
	/// Where tabs' uploads are staged until they are sent.
	upload_dir: PathBuf,
}

impl FromRef<App> for Arc<Media> {
	fn from_ref(app: &App) -> Self {
		app.media.clone()
	}
}

/// `dist/swasm-build.json`, written by `swasm-randomize`: the WebSocket path and build id.
#[derive(serde::Deserialize, Default)]
struct BuildInfo {
	ws_path: Option<String>,
	build_id: Option<String>,
}

fn build_info(dist: &Path) -> BuildInfo {
	std::fs::read(dist.join("swasm-build.json"))
		.ok()
		.filter(|bytes| bytes.len() < 64 * 1024)
		.and_then(|bytes| serde_json::from_slice(&bytes).ok())
		.unwrap_or_default()
}

pub fn router(
	hub: Arc<Hub>,
	backend: Arc<Backend>,
	verifier: Option<Arc<Verifier>>,
	media: Arc<Media>,
	upload_dir: PathBuf,
	dist: &Path,
) -> Router {
	let info = build_info(dist);
	let ws_path = match info.ws_path {
		Some(path)
			if path.starts_with("/ws/")
				&& path.len() < 128
				&& path.len() > 4
				&& path[4..].bytes().all(|b| b.is_ascii_alphanumeric()) =>
		{
			// The path itself stays out of the log: it is part of what the build randomizes.
			crate::log("WebSocket path from the build's swasm-build.json");
			path
		}
		Some(_) => {
			crate::log("swasm-build.json has an invalid ws_path; using /ws");
			"/ws".into()
		}
		None => "/ws".into(),
	};
	let app = App {
		hub,
		backend,
		verifier,
		build_id: info.build_id.unwrap_or_else(|| "dev".into()).into(),
		media,
		upload_dir,
	};
	let files = tower_http::services::ServeDir::new(dist).fallback(
		tower_http::services::ServeFile::new(dist.join("index.html")),
	);
	let protected = Router::new()
		.route(&ws_path, get(websocket))
		.route("/media", get(media::route))
		.route("/download", get(media::download))
		.fallback_service(files)
		.layer(middleware::from_fn_with_state(app.clone(), require_access));
	Router::new()
		.route("/healthz", get(|| async { "ok" }))
		.merge(protected)
		.with_state(app)
}

pub async fn run(config: Config) -> Result<(), String> {
	let hub = Hub::new();
	let backend = if config.fake {
		log("fake mode: synthetic data, no Discord connection");
		Backend::Fake(Fake::start(hub.clone()))
	} else {
		std::fs::create_dir_all(&config.data_dir)
			.map_err(|_| format!("cannot create data directory {}", config.data_dir.display()))?;
		let token = config.token.clone().ok_or("DISCORD_TOKEN is required")?;
		Backend::Discord(Discord::start(token, &config.data_dir, hub.clone())?)
	};
	let verifier = config.access.as_ref().map(|access| {
		Arc::new(Verifier::new(
			&access.team_domain,
			&access.aud,
			Verifier::http_fetch(&access.team_domain),
		))
	});
	if config.insecure_dev {
		log("SWASM_INSECURE_DEV: no authentication, listening on loopback only");
	}
	let media = Media::new(!config.fake)?;
	let upload_dir = if config.fake {
		std::env::temp_dir().join("swasm-uploads")
	} else {
		config.data_dir.join("uploads")
	};
	// Leftovers from a crash are never sent; start empty.
	let _ = std::fs::remove_dir_all(&upload_dir);
	let app = router(
		hub,
		Arc::new(backend),
		verifier,
		media,
		upload_dir,
		&config.dist,
	);
	let listener = tokio::net::TcpListener::bind(config.bind)
		.await
		.map_err(|_| format!("cannot listen on {}", config.bind))?;
	log(&format!("listening on {}", config.bind));
	axum::serve(listener, app)
		.await
		.map_err(|_| "server stopped".into())
}

async fn require_access(State(app): State<App>, request: Request, next: Next) -> Response {
	if let Some(verifier) = &app.verifier {
		let token = request
			.headers()
			.get(access::HEADER)
			.and_then(|value| value.to_str().ok());
		if let Err(rejection) = verifier.verify(token).await {
			log(&format!("rejected request: {rejection:?}"));
			return StatusCode::FORBIDDEN.into_response();
		}
	}
	next.run(request).await
}

async fn websocket(State(app): State<App>, upgrade: WebSocketUpgrade) -> Response {
	upgrade
		.max_message_size(MAX_TEXT_FRAME_BYTES)
		.max_frame_size(MAX_TEXT_FRAME_BYTES)
		.on_upgrade(move |socket| tab(app, socket))
}

async fn send(socket: &mut WebSocket, text: impl Into<String>) -> bool {
	socket.send(Message::Text(text.into().into())).await.is_ok()
}

fn error_frame(code: ErrorCode, message: &str) -> String {
	hub::frame(&ServerMessage::Error(ErrorFrame {
		code,
		message: message.into(),
	}))
	.unwrap_or_default()
}

/// One browser tab: hello, snapshot, then deltas out and actions in.
async fn tab(app: App, mut socket: WebSocket) {
	let hello = tokio::time::timeout(Duration::from_secs(10), socket.recv()).await;
	let Ok(Some(Ok(Message::Text(text)))) = hello else {
		return;
	};
	match bridge_protocol::decode::<ClientMessage>(&text) {
		Ok(ClientMessage::Hello(hello)) if hello.protocol_version == PROTOCOL_VERSION => {}
		Err(bridge_protocol::DecodeError::Version(_)) | Ok(ClientMessage::Hello(_)) => {
			let _ = send(
				&mut socket,
				error_frame(ErrorCode::Version, "unsupported protocol version"),
			)
			.await;
			return;
		}
		_ => {
			let _ = send(
				&mut socket,
				error_frame(ErrorCode::Malformed, "expected hello"),
			)
			.await;
			return;
		}
	}
	let hello = hub::frame(&ServerMessage::Hello(Hello {
		protocol_version: PROTOCOL_VERSION,
		build_id: app.build_id.to_string(),
	}));
	if !send(&mut socket, hello.unwrap_or_default()).await {
		return;
	}
	let (snapshot, mut live) = app.hub.join();
	if !send(&mut socket, snapshot).await {
		return;
	}
	let mut staging = crate::staging::Staging::new(&app.upload_dir);
	// Upload progress for this tab only.
	let (notify, mut notices) = mpsc::unbounded_channel::<ServerMessage>();
	loop {
		let reply = tokio::select! {
			frame = live.recv() => match frame {
				Ok(frame) => if send(&mut socket, frame.as_ref()).await { continue } else { return },
				// Too far behind: close, and the tab reconnects for a fresh snapshot.
				Err(RecvError::Lagged(_)) | Err(RecvError::Closed) => return,
			},
			Some(notice) = notices.recv() => notice,
			incoming = socket.recv() => {
				let Some(Ok(message)) = incoming else { return };
				match message {
					Message::Text(text) => match client_message(&app, &mut staging, &notify, &text).await {
						Some(reply) => reply,
						None => continue,
					},
					Message::Binary(bytes) => match upload_data(&mut staging, &bytes).await {
						Some(reply) => reply,
						None => continue,
					},
					Message::Close(_) => return,
					_ => continue,
				}
			}
		};
		if let Some(reply) = hub::frame(&reply)
			&& !send(&mut socket, reply).await
		{
			return;
		}
	}
}

/// One text frame from a tab; `None` when it needs no reply.
async fn client_message(
	app: &App,
	staging: &mut crate::staging::Staging,
	notify: &mpsc::UnboundedSender<ServerMessage>,
	text: &str,
) -> Option<ServerMessage> {
	let upload = |upload_id, state| Some(ServerMessage::Upload(UploadStatus { upload_id, state }));
	Some(match bridge_protocol::decode::<ClientMessage>(text) {
		Ok(ClientMessage::Action(action)) => {
			let result = match action.upload {
				None => app.backend.execute(action.command),
				Some(upload_id) => match staging.take(upload_id) {
					None => Err("The files were not received; attach them again".into()),
					Some(ready) => {
						let notify = notify.clone();
						app.backend.upload(action.command, ready, move |state| {
							let _ = notify
								.send(ServerMessage::Upload(UploadStatus { upload_id, state }));
						})
					}
				},
			};
			ServerMessage::ActionResult(ActionResult {
				request_id: action.request_id,
				result,
			})
		}
		Ok(ClientMessage::UploadBegin(begin)) => {
			let upload_id = begin.upload_id;
			return match staging.begin(begin).await {
				Ok(()) => None,
				Err(reason) => upload(upload_id, UploadState::Failed(reason.into())),
			};
		}
		Ok(ClientMessage::Ping { nonce }) => ServerMessage::Pong { nonce },
		Ok(ClientMessage::Hello(_)) => return None,
		Err(_) => ServerMessage::Error(ErrorFrame {
			code: ErrorCode::Malformed,
			message: "malformed frame".into(),
		}),
	})
}

/// One binary frame: upload bytes. Voice (channel 0x01) is reserved and dropped in v1.
async fn upload_data(staging: &mut crate::staging::Staging, frame: &[u8]) -> Option<ServerMessage> {
	let (binary::UPLOAD_DATA, payload) = binary::split(frame)? else {
		return None;
	};
	let Some((upload_id, bytes)) =
		binary::upload_payload(payload).filter(|(_, bytes)| bytes.len() <= MAX_UPLOAD_CHUNK)
	else {
		return Some(ServerMessage::Error(ErrorFrame {
			code: ErrorCode::Malformed,
			message: "malformed upload frame".into(),
		}));
	};
	let state = match staging.data(upload_id, bytes).await {
		Ok(false) => return None,
		Ok(true) => UploadState::Received,
		Err(reason) => UploadState::Failed(reason.into()),
	};
	Some(ServerMessage::Upload(UploadStatus { upload_id, state }))
}

#[cfg(test)]
mod tests {
	use super::{Backend, router};
	use crate::{fake::Fake, hub::Hub};
	use bridge_protocol::{Action, ClientMessage, ErrorCode, Hello, ServerMessage, decode, encode};
	use client_core::{Command, Event};
	use futures_util::{SinkExt as _, StreamExt as _};
	use model::Id;
	use std::sync::Arc;
	use tokio_tungstenite::tungstenite::Message;

	async fn serve() -> String {
		let hub = Hub::new();
		let backend = Arc::new(Backend::Fake(Fake::start(hub.clone())));
		let dist = std::env::temp_dir().join("swasm-bridge-test-dist");
		let app = router(
			hub,
			backend,
			None,
			crate::media::Media::new(false).unwrap(),
			std::env::temp_dir().join(format!("swasm-test-uploads-{}", std::process::id())),
			&dist,
		);
		let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
		let address = listener.local_addr().unwrap();
		tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
		format!("ws://{address}/ws")
	}

	fn hello(version: u32) -> Message {
		Message::text(
			encode(&ClientMessage::Hello(Hello {
				protocol_version: version,
				build_id: "test".into(),
			}))
			.unwrap(),
		)
	}

	async fn next<S>(socket: &mut S) -> ServerMessage
	where
		S: futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>>
			+ Unpin,
	{
		loop {
			match socket.next().await.unwrap().unwrap() {
				Message::Text(text) => return decode(&text).unwrap(),
				_ => continue,
			}
		}
	}

	#[tokio::test]
	async fn fake_session_over_the_websocket() {
		let url = serve().await;

		let (mut old, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
		old.send(hello(99)).await.unwrap();
		assert!(
			matches!(next(&mut old).await, ServerMessage::Error(e) if e.code == ErrorCode::Version)
		);

		let (mut tab, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
		tab.send(hello(bridge_protocol::PROTOCOL_VERSION))
			.await
			.unwrap();
		assert!(matches!(next(&mut tab).await, ServerMessage::Hello(_)));
		let ServerMessage::Snapshot(snapshot) = next(&mut tab).await else {
			panic!("snapshot")
		};
		assert!(matches!(snapshot.events.first(), Some(Event::Ready { .. })));

		let action = |request_id, command| {
			Message::text(
				encode(&ClientMessage::Action(Action {
					request_id,
					command,
					upload: None,
				}))
				.unwrap(),
			)
		};
		tab.send(action(
			1,
			Command::Send {
				sticker: None,
				channel: Id(21),
				content: "synthetic hello".into(),
				nonce: "n1".into(),
				reply: None,
			},
		))
		.await
		.unwrap();
		assert!(
			matches!(next(&mut tab).await, ServerMessage::ActionResult(r) if r.request_id == 1 && r.result.is_ok())
		);
		let ServerMessage::Event(sent) = next(&mut tab).await else {
			panic!("send result")
		};
		let Event::SendResult {
			result: Ok(message),
			..
		} = sent.event
		else {
			panic!("send result")
		};
		assert_eq!(message.content, "synthetic hello");
		assert!(
			matches!(next(&mut tab).await, ServerMessage::Event(e) if matches!(e.event, Event::Message(_)))
		);

		tab.send(action(
			2,
			Command::Edit {
				request: 5,
				channel: Id(21),
				message: message.id,
				content: "edited".into(),
			},
		))
		.await
		.unwrap();
		assert!(matches!(
			next(&mut tab).await,
			ServerMessage::ActionResult(_)
		));
		let ServerMessage::Event(edited) = next(&mut tab).await else {
			panic!("edit")
		};
		assert!(
			matches!(edited.event, Event::Edited { result: Ok(m), .. } if m.content == "edited" && m.edited)
		);

		// A second tab joining later replays the sent message in its snapshot.
		let (mut late, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
		late.send(hello(bridge_protocol::PROTOCOL_VERSION))
			.await
			.unwrap();
		next(&mut late).await;
		let ServerMessage::Snapshot(snapshot) = next(&mut late).await else {
			panic!("snapshot")
		};
		assert!(
			snapshot
				.events
				.iter()
				.any(|e| matches!(e, Event::Message(m) if m.id == message.id))
		);
	}

	#[tokio::test]
	async fn uploads_stage_bytes_then_send_them() {
		use bridge_protocol::{UploadBegin, UploadFile, UploadState, binary};
		let url = serve().await;
		let (mut tab, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
		tab.send(hello(bridge_protocol::PROTOCOL_VERSION))
			.await
			.unwrap();
		next(&mut tab).await;
		next(&mut tab).await;
		let begin = |upload_id, size| {
			Message::text(
				encode(&ClientMessage::UploadBegin(UploadBegin {
					upload_id,
					files: vec![UploadFile {
						name: "notes.txt".into(),
						size,
						spoiler: true,
					}],
				}))
				.unwrap(),
			)
		};
		let send = |request_id, upload| {
			Message::text(
				encode(&ClientMessage::Action(Action {
					request_id,
					command: Command::Send {
						sticker: None,
						channel: Id(21),
						content: "with a file".into(),
						nonce: format!("u{request_id}"),
						reply: None,
					},
					upload: Some(upload),
				}))
				.unwrap(),
			)
		};

		// Sending before the bytes are in is refused; nothing is posted.
		tab.send(begin(7, 6)).await.unwrap();
		tab.send(Message::binary(binary::upload_frame(7, b"abc")))
			.await
			.unwrap();
		tab.send(send(1, 7)).await.unwrap();
		assert!(
			matches!(next(&mut tab).await, ServerMessage::ActionResult(r) if r.result.is_err())
		);

		tab.send(Message::binary(binary::upload_frame(7, b"def")))
			.await
			.unwrap();
		assert!(matches!(
			next(&mut tab).await,
			ServerMessage::Upload(u) if u.upload_id == 7 && u.state == UploadState::Received
		));
		tab.send(send(2, 7)).await.unwrap();
		let mut seen = (false, false, false);
		while seen != (true, true, true) {
			match next(&mut tab).await {
				ServerMessage::ActionResult(r) => {
					assert!(r.result.is_ok());
					seen.0 = true;
				}
				ServerMessage::Event(e) => {
					if let Event::Message(m) = e.event {
						assert_eq!(m.attachments.len(), 1);
						assert_eq!(m.attachments[0].filename, "notes.txt");
						assert_eq!(m.attachments[0].size, 6);
						assert!(m.attachments[0].spoiler);
						seen.1 = true;
					}
				}
				ServerMessage::Upload(u) if u.state == UploadState::Finished => seen.2 = true,
				_ => {}
			}
		}
		// The staged bytes were used once; a second send of the same upload is refused.
		tab.send(send(3, 7)).await.unwrap();
		assert!(
			matches!(next(&mut tab).await, ServerMessage::ActionResult(r) if r.result.is_err())
		);

		// Announcing too much, or sending bytes for an unknown upload, fails that upload.
		tab.send(begin(8, bridge_protocol::MAX_UPLOAD_BYTES + 1))
			.await
			.unwrap();
		assert!(matches!(
			next(&mut tab).await,
			ServerMessage::Upload(u) if u.upload_id == 8 && matches!(u.state, UploadState::Failed(_))
		));
		tab.send(Message::binary(binary::upload_frame(99, b"x")))
			.await
			.unwrap();
		assert!(matches!(
			next(&mut tab).await,
			ServerMessage::Upload(u) if u.upload_id == 99 && matches!(u.state, UploadState::Failed(_))
		));
	}

	#[tokio::test]
	async fn forum_posts_carry_uploaded_files() {
		use bridge_protocol::{UploadBegin, UploadFile, UploadState, binary};
		let url = serve().await;
		let (mut tab, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
		tab.send(hello(bridge_protocol::PROTOCOL_VERSION))
			.await
			.unwrap();
		next(&mut tab).await;
		next(&mut tab).await;
		let begin = ClientMessage::UploadBegin(UploadBegin {
			upload_id: 21,
			files: vec![UploadFile {
				name: "forum.txt".into(),
				size: 2,
				spoiler: false,
			}],
		});
		tab.send(Message::text(encode(&begin).unwrap())).await.unwrap();
		tab.send(Message::binary(binary::upload_frame(21, b"ok")))
			.await
			.unwrap();
		assert!(matches!(
			next(&mut tab).await,
			ServerMessage::Upload(u) if u.upload_id == 21 && u.state == UploadState::Received
		));
		let post = ClientMessage::Action(Action {
			request_id: 1,
			command: Command::CreatePost {
				parent: Id(26),
				guild: Id(1),
				title: "A post with a file".into(),
				content: "see the file".into(),
				tags: Vec::new(),
				attachments: vec!["forum.txt".into()],
				request: 5,
			},
			upload: Some(21),
		});
		tab.send(Message::text(encode(&post).unwrap())).await.unwrap();
		let (mut created, mut starter, mut finished) = (None, false, false);
		while !(created.is_some() && starter && finished) {
			match next(&mut tab).await {
				ServerMessage::ActionResult(r) => assert!(r.result.is_ok()),
				ServerMessage::Event(e) => match e.event {
					Event::PostCreated {
						request: 5,
						result: Ok(thread),
						..
					} => created = Some(thread.id),
					Event::Message(m) if Some(m.channel) == created => {
						assert_eq!(m.attachments[0].filename, "forum.txt");
						starter = true;
					}
					_ => {}
				},
				ServerMessage::Upload(u) if u.state == UploadState::Finished => finished = true,
				_ => {}
			}
		}
	}

	#[tokio::test]
	async fn downloads_are_attachments_and_only_for_media_hosts() {
		use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
		let address = serve().await.trim_start_matches("ws://").trim_end_matches("/ws").to_owned();
		let get = |path: String| {
			let address = address.clone();
			async move {
				let mut stream = tokio::net::TcpStream::connect(&address).await.unwrap();
				stream
					.write_all(
						format!("GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
							.as_bytes(),
					)
					.await
					.unwrap();
				let mut response = Vec::new();
				stream.read_to_end(&mut response).await.unwrap();
				String::from_utf8_lossy(&response).into_owned()
			}
		};
		let cdn = "https%3A%2F%2Fcdn.discordapp.com%2Fattachments%2F21%2F42%2Fnotes.txt";
		let saved = get(format!("/download?url={cdn}&name=..%2Fnotes%20%C3%A9.txt")).await;
		assert!(saved.starts_with("HTTP/1.1 200"), "{saved}");
		let saved = saved.to_ascii_lowercase();
		assert!(saved.contains("content-disposition: attachment; filename=\"notes _.txt\"; filename*=utf-8''notes%20%c3%a9.txt"), "{saved}");
		assert!(saved.contains("content-type: application/octet-stream"));
		let refused = get("/download?url=https%3A%2F%2Fexample.com%2Fa&name=a".into()).await;
		assert!(refused.starts_with("HTTP/1.1 403"), "{refused}");
	}
}
