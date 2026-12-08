//! The browser's end of the bridge WebSocket: hello, snapshot, live events, actions, and
//! reconnecting with backoff. Each fresh snapshot replaces the client state.
use bridge_protocol::{
	Action, ClientMessage, Hello, PROTOCOL_VERSION, ServerMessage, UploadStatus, decode, encode,
};
use client_core::{Command, Envelope, State};
use std::{cell::RefCell, collections::VecDeque, rc::Rc};
use wasm_bindgen::{JsCast as _, closure::Closure};
use web_time::{Duration, Instant};

/// Name of the `<meta>` carrying the WebSocket path; the build randomizer rewrites both.
pub const WS_META: &str = "swasm-ws";
const MAX_BACKOFF: Duration = Duration::from_secs(30);
/// Shown when a voice control is used; voice gets its own browser transport later.
pub const VOICE_UNAVAILABLE: &str = "Voice isn't available in the browser yet";
/// Frames applied per UI frame, so a large snapshot does not stall input for long.
const FRAMES_PER_UPDATE: usize = 64;

enum Inbound {
	Open,
	Text(String),
	Closed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Status {
	Connecting,
	/// Hello sent; waiting for the snapshot.
	Syncing,
	Live,
	/// Lost; retrying at the given time.
	Waiting(Instant),
}

pub struct Link {
	url: String,
	socket: Option<web_sys::WebSocket>,
	inbox: Rc<RefCell<VecDeque<Inbound>>>,
	status: Status,
	backoff: Duration,
	next_request: u64,
	/// Why the bridge last refused us, shown until the next snapshot.
	pub notice: Option<String>,
	ctx: egui::Context,
	/// Counts sockets; an upload started on an older one is lost.
	connection: u64,
	upload_statuses: Vec<UploadStatus>,
	/// Counts applied snapshots; each one starts a fresh `State`.
	snapshots: u64,
}

fn socket_url() -> String {
	let window = web_sys::window().expect("window");
	let location = window.location();
	let scheme = if location.protocol().as_deref() == Ok("https:") {
		"wss"
	} else {
		"ws"
	};
	let host = location.host().unwrap_or_default();
	let path = window
		.document()
		.and_then(|document| {
			document
				.query_selector(&format!("meta[name=\"{WS_META}\"]"))
				.ok()
				.flatten()
		})
		.and_then(|meta| meta.get_attribute("content"))
		.filter(|path| path.starts_with('/'))
		.unwrap_or_else(|| "/ws".into());
	format!("{scheme}://{host}{path}")
}

impl Link {
	pub fn new(ctx: &egui::Context) -> Self {
		let mut link = Self {
			url: socket_url(),
			socket: None,
			inbox: Rc::default(),
			status: Status::Connecting,
			backoff: Duration::from_secs(1),
			next_request: 1,
			notice: None,
			ctx: ctx.clone(),
			connection: 0,
			upload_statuses: Vec::new(),
			snapshots: 0,
		};
		link.connect();
		link
	}

	pub fn status(&self) -> Status {
		self.status
	}

	pub fn ctx(&self) -> &egui::Context {
		&self.ctx
	}

	/// The current socket, for uploads that stream binary frames on it.
	pub fn socket(&self) -> Option<web_sys::WebSocket> {
		self.socket.clone()
	}

	pub fn connection(&self) -> u64 {
		self.connection
	}

	pub fn next_request(&mut self) -> u64 {
		let id = self.next_request;
		self.next_request += 1;
		id
	}

	pub fn snapshots(&self) -> u64 {
		self.snapshots
	}

	pub fn take_upload_statuses(&mut self) -> Vec<UploadStatus> {
		std::mem::take(&mut self.upload_statuses)
	}

	fn connect(&mut self) {
		self.status = Status::Connecting;
		self.connection += 1;
		let Ok(socket) = web_sys::WebSocket::new(&self.url) else {
			self.lost();
			return;
		};
		socket.set_binary_type(web_sys::BinaryType::Arraybuffer);
		let push = |inbox: &Rc<RefCell<VecDeque<Inbound>>>, ctx: &egui::Context| {
			let (inbox, ctx) = (inbox.clone(), ctx.clone());
			move |item: Inbound| {
				inbox.borrow_mut().push_back(item);
				ctx.request_repaint();
			}
		};
		let on_open = push(&self.inbox, &self.ctx);
		let on_open = Closure::<dyn FnMut()>::new(move || on_open(Inbound::Open));
		let on_message = push(&self.inbox, &self.ctx);
		let on_message = Closure::<dyn FnMut(web_sys::MessageEvent)>::new(
			move |event: web_sys::MessageEvent| {
				// Binary frames are reserved for voice (channel 0x01) and ignored in v1.
				if let Some(text) = event.data().as_string() {
					on_message(Inbound::Text(text));
				}
			},
		);
		let on_close = push(&self.inbox, &self.ctx);
		let on_close = Closure::<dyn FnMut()>::new(move || on_close(Inbound::Closed));
		socket.set_onopen(Some(on_open.as_ref().unchecked_ref()));
		socket.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
		socket.set_onclose(Some(on_close.as_ref().unchecked_ref()));
		// The socket owns its handlers for its whole life; a reconnect makes a new socket.
		on_open.forget();
		on_message.forget();
		on_close.forget();
		self.socket = Some(socket);
	}

	fn lost(&mut self) {
		if let Some(socket) = self.socket.take() {
			socket.set_onopen(None);
			socket.set_onmessage(None);
			socket.set_onclose(None);
			let _ = socket.close();
		}
		self.inbox.borrow_mut().clear();
		self.status = Status::Waiting(Instant::now() + self.backoff);
		self.backoff = (self.backoff * 2).min(MAX_BACKOFF);
		self.ctx.request_repaint_after(self.backoff);
	}

	fn send(&self, message: &ClientMessage) {
		if let (Some(socket), Ok(text)) = (&self.socket, encode(message)) {
			let _ = socket.send_with_str(&text);
		}
	}

	/// Applies what arrived since the last frame and reconnects when due.
	pub fn update(&mut self, state: &mut State) {
		if let Status::Waiting(at) = self.status {
			if Instant::now() >= at {
				self.connect();
			} else {
				self.ctx.request_repaint_after(at - Instant::now());
				return;
			}
		}
		for _ in 0..FRAMES_PER_UPDATE {
			let Some(item) = self.inbox.borrow_mut().pop_front() else {
				return;
			};
			match item {
				Inbound::Open => {
					self.status = Status::Syncing;
					self.send(&ClientMessage::Hello(Hello {
						protocol_version: PROTOCOL_VERSION,
						build_id: env!("CARGO_PKG_VERSION").into(),
					}));
				}
				Inbound::Closed => {
					self.lost();
					return;
				}
				Inbound::Text(text) => match decode::<ServerMessage>(&text) {
					Ok(ServerMessage::Snapshot(snapshot)) => {
						*state = State {
							generation: snapshot.generation,
							..State::default()
						};
						for event in snapshot.events {
							state.apply(Envelope {
								generation: snapshot.generation,
								event,
							});
						}
						// Replayed history is not news: only live events alert, as on desktop.
						while state.take_notification().is_some() {}
						self.snapshots += 1;
						self.status = Status::Live;
						self.backoff = Duration::from_secs(1);
						self.notice = None;
					}
					Ok(ServerMessage::Event(frame)) => state.apply(Envelope {
						generation: frame.generation,
						event: frame.event,
					}),
					Ok(ServerMessage::ActionResult(result)) => {
						if let Err(reason) = result.result {
							state.status = "The bridge refused an action";
							self.notice = Some(reason);
						}
					}
					Ok(ServerMessage::Error(error)) => self.notice = Some(error.message),
					Ok(ServerMessage::Upload(status)) => self.upload_statuses.push(status),
					Ok(ServerMessage::Hello(_) | ServerMessage::Pong { .. }) => {}
					Err(error) => self.notice = Some(error.to_string()),
				},
			}
		}
		if !self.inbox.borrow().is_empty() {
			self.ctx.request_repaint();
		}
	}

	/// Forwards the UI's commands to the bridge, exactly as the desktop app hands them to
	/// its connection.
	pub fn dispatch(&mut self, state: &mut State, commands: Vec<Command>) {
		for command in commands {
			// Voice is postponed: the bridge must not join a call the browser cannot hear.
			if matches!(command, Command::Voice(_)) {
				state.command_rejected(command);
				state.status = VOICE_UNAVAILABLE;
				continue;
			}
			if self.status != Status::Live {
				state.command_rejected(command);
				continue;
			}
			let request_id = self.next_request();
			self.send(&ClientMessage::Action(Action {
				request_id,
				command,
				upload: None,
			}));
		}
	}
}
