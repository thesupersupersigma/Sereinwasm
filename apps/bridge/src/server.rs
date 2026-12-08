//! HTTP routes: `/healthz` (open), the web build at `/`, and the WebSocket, both behind Access.
use crate::{
	access::{self, Verifier},
	config::Config,
	discord::Discord,
	fake::Fake,
	hub::{self, Hub},
	log,
};
use axum::{
	Router,
	extract::{
		Request, State,
		ws::{Message, WebSocket, WebSocketUpgrade},
	},
	http::StatusCode,
	middleware::{self, Next},
	response::{IntoResponse, Response},
	routing::get,
};
use bridge_protocol::{
	ActionResult, ClientMessage, ErrorCode, ErrorFrame, Hello, MAX_TEXT_FRAME_BYTES,
	PROTOCOL_VERSION, ServerMessage,
};
use client_core::Command;
use std::{path::Path, sync::Arc, time::Duration};
use tokio::sync::broadcast::error::RecvError;

/// Where the session's commands go.
pub enum Backend {
	Fake(Arc<Fake>),
	Discord(Arc<Discord>),
}
impl Backend {
	fn execute(&self, command: Command) -> Result<(), String> {
		match self {
			Self::Fake(fake) => fake.execute(command),
			Self::Discord(discord) => discord.execute(command),
		}
	}
}

#[derive(Clone)]
struct App {
	hub: Arc<Hub>,
	backend: Arc<Backend>,
	verifier: Option<Arc<Verifier>>,
	build_id: Arc<str>,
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
	dist: &Path,
) -> Router {
	let info = build_info(dist);
	let ws_path = info
		.ws_path
		.filter(|path| {
			path.starts_with("/ws/")
				&& path.len() < 128
				&& path[4..].bytes().all(|b| b.is_ascii_alphanumeric())
		})
		.unwrap_or_else(|| "/ws".into());
	let app = App {
		hub,
		backend,
		verifier,
		build_id: info.build_id.unwrap_or_else(|| "dev".into()).into(),
	};
	let files = tower_http::services::ServeDir::new(dist).fallback(
		tower_http::services::ServeFile::new(dist.join("index.html")),
	);
	let protected = Router::new()
		.route(&ws_path, get(websocket))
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
	let app = router(hub, Arc::new(backend), verifier, &config.dist);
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
	loop {
		tokio::select! {
			frame = live.recv() => match frame {
				Ok(frame) => if !send(&mut socket, frame.as_ref()).await { return },
				// Too far behind: close, and the tab reconnects for a fresh snapshot.
				Err(RecvError::Lagged(_)) | Err(RecvError::Closed) => return,
			},
			incoming = socket.recv() => {
				let Some(Ok(message)) = incoming else { return };
				let text = match message {
					Message::Text(text) => text,
					Message::Close(_) => return,
					// Binary frames are reserved for voice (channel 0x01); dropped in v1.
					_ => continue,
				};
				let reply = match bridge_protocol::decode::<ClientMessage>(&text) {
					Ok(ClientMessage::Action(action)) => ServerMessage::ActionResult(ActionResult {
						request_id: action.request_id,
						result: app.backend.execute(action.command),
					}),
					Ok(ClientMessage::Ping { nonce }) => ServerMessage::Pong { nonce },
					Ok(ClientMessage::Hello(_)) => continue,
					Err(_) => ServerMessage::Error(ErrorFrame {
						code: ErrorCode::Malformed,
						message: "malformed frame".into(),
					}),
				};
				if let Some(reply) = hub::frame(&reply)
					&& !send(&mut socket, reply).await
				{
					return;
				}
			}
		}
	}
}
