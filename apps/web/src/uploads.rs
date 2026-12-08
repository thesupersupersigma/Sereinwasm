//! Attachments from the browser: a file picker instead of the native dialog, the composer's
//! upload tray fed the way desktop's `uploads.rs` feeds it, and sending as `UploadBegin` + binary
//! `UPLOAD_DATA` frames + the `Send` action that uses them. Files are read slice by slice while
//! they are sent; nothing larger than one chunk is held in memory.
use crate::link::{Link, Status};
use bridge_protocol::{
	Action, ClientMessage, MAX_UPLOAD_BYTES, MAX_UPLOAD_CHUNK, MAX_UPLOAD_FILES, UploadBegin,
	UploadFile, UploadState, binary, encode,
};
use client_core::{Command, State};
use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc};
use wasm_bindgen::{JsCast as _, JsValue, closure::Closure};
use wasm_bindgen_futures::JsFuture;

/// Bytes queued in the socket before the sender waits, so a large file does not fill memory.
const HIGH_WATER: u32 = 4 * 1024 * 1024;
const NOT_SENT: &str = "File not sent; check the connection and attachment, then send again";

struct Staged {
	key: u64,
	file: web_sys::File,
	name: String,
	size: u64,
	spoiler: bool,
	/// Tray thumbnail: `None` until decoded (or for files that have none).
	preview: Picture,
	/// Full-size picture for the tray's viewer, decoded when first opened.
	view: Option<Picture>,
}

type Picture = Rc<RefCell<Option<Arc<egui::ColorImage>>>>;

/// Desktop's tray thumbnail edge (`uploads::decode_preview`) and the viewer's bound.
const PREVIEW_EDGE: u32 = 320;
const VIEW_EDGE: u32 = 4096;
/// Pictures the browser decodes for the tray; desktop's list without HEIC (`uploads::previewable`).
const PREVIEWABLE: [&str; 5] = ["png", "jpg", "jpeg", "gif", "webp"];
/// Bigger files are not decoded for a thumbnail (desktop's `PREVIEW_SOURCE_BYTES`).
const PREVIEW_BYTES: u64 = 64 * 1024 * 1024;

fn previewable(name: &str, size: u64) -> bool {
	size <= PREVIEW_BYTES
		&& name
			.rsplit_once('.')
			.is_some_and(|(_, ext)| PREVIEWABLE.contains(&ext.to_ascii_lowercase().as_str()))
}

/// Decodes `file` with the browser's image decoder into `into`, then asks for a frame.
fn decode_into(file: &web_sys::File, edge: u32, into: &Picture, ctx: &egui::Context) {
	let (blob, into, ctx) = (web_sys::Blob::from(file.clone()), into.clone(), ctx.clone());
	wasm_bindgen_futures::spawn_local(async move {
		if let Ok(Some(image)) = crate::images::decode(blob, edge, false).await {
			*into.borrow_mut() = Some(Arc::new(image));
			ctx.request_repaint();
		}
	});
}

/// A send waiting for the bridge. `Command` is not `Clone`, so the encoded action is kept and
/// decoded back into the command, which returns to the composer, if the upload fails.
struct InFlight {
	action: String,
	connection: u64,
	last: Option<UploadState>,
}

impl InFlight {
	/// Puts the caption, reply and pending row back for a retry, as desktop does.
	fn return_unsent(self, state: &mut State) -> bool {
		match bridge_protocol::decode::<ClientMessage>(&self.action) {
			Ok(ClientMessage::Action(action)) => post_failed(action.command, state)
				.unwrap_or_else(|command| state.return_unsent(command, NOT_SENT)),
			_ => false,
		}
	}
}

/// A forum post whose files did not go out fails like desktop's; other commands come back.
fn post_failed(command: Command, state: &mut State) -> Result<bool, Command> {
	match command {
		Command::CreatePost {
			parent, request, ..
		} => {
			state.apply_post(
				parent,
				request,
				Err(client_core::auth::Failure::ProtocolAt(
					"Post not created; reconnect and reselect the attachment",
				)),
			);
			Ok(true)
		}
		command => Err(command),
	}
}

#[derive(Default)]
pub struct Uploads {
	staged: Vec<Staged>,
	next_key: u64,
	/// Files the picker returned, taken on the next frame.
	picked: Rc<RefCell<Vec<web_sys::File>>>,
	/// The picker element and its change handler, kept alive while it is open.
	picker: Option<(web_sys::HtmlInputElement, Closure<dyn FnMut()>)>,
	in_flight: HashMap<u64, InFlight>,
	next_upload: u64,
	/// The channel the staged files were chosen in; switching conversations drops them.
	scope: Option<(u64, model::Id)>,
	/// For decodes that finish between frames.
	ctx: Option<egui::Context>,
}

impl Uploads {
	/// Runs before the UI each frame: picker results, tray edits, and the tray's projection.
	pub fn update(&mut self, messaging: &mut ui::MessagingUi, state: &mut State, link: &mut Link) {
		self.ctx.get_or_insert_with(|| link.ctx().clone());
		let scope = state.selected.map(|channel| (state.generation, channel));
		if self.scope != scope {
			self.staged.clear();
			self.scope = scope;
		}
		if std::mem::take(&mut messaging.attach_requested)
			&& let Some(channel) = state.selected
			&& (state.can_attach(channel) || state.can_attach_post(channel))
		{
			self.open_picker(link.ctx());
		}
		let picked = std::mem::take(&mut *self.picked.borrow_mut());
		self.stage(picked, messaging);
		for (key, spoiler) in std::mem::take(&mut messaging.attachment_spoiler_requests) {
			if let Some(staged) = self.staged.iter_mut().find(|staged| staged.key == key) {
				staged.spoiler = spoiler;
			}
		}
		if let Some(index) = messaging.remove_attachment_index.take()
			&& index < self.staged.len()
		{
			self.staged.remove(index);
		}
		if std::mem::take(&mut messaging.remove_attachment_requested) {
			self.staged.clear();
		}
		std::mem::take(&mut messaging.cancel_upload_requested);
		self.statuses(messaging, state, link);
		self.project(messaging);
		self.viewer(messaging, state, link.ctx());
	}

	/// One staged picture at full size (bounded), decoded when the tray's viewer opens it.
	fn viewer(&mut self, messaging: &mut ui::MessagingUi, state: &State, ctx: &egui::Context) {
		messaging.validate_attachment_view(state);
		let Some(index) = messaging.attachment_view_open else {
			messaging.attachment_view_image = None;
			return;
		};
		let Some(staged) = self.staged.get_mut(index) else {
			messaging.attachment_view_image = None;
			return;
		};
		let view = staged.view.get_or_insert_with(|| {
			let view = Picture::default();
			if previewable(&staged.name, staged.size) {
				decode_into(&staged.file, VIEW_EDGE, &view, ctx);
			}
			view
		});
		messaging.attachment_view_image = Some((index, view.borrow().clone()));
	}

	fn open_picker(&mut self, ctx: &egui::Context) {
		let Some(document) = web_sys::window().and_then(|window| window.document()) else {
			return;
		};
		let Ok(input) = document.create_element("input").and_then(|element| {
			element
				.dyn_into::<web_sys::HtmlInputElement>()
				.map_err(Into::into)
		}) else {
			return;
		};
		input.set_type("file");
		input.set_multiple(true);
		let (picked, chosen, ctx) = (self.picked.clone(), input.clone(), ctx.clone());
		let on_change = Closure::<dyn FnMut()>::new(move || {
			if let Some(files) = chosen.files() {
				let mut picked = picked.borrow_mut();
				for index in 0..files.length() {
					if let Some(file) = files.get(index) {
						picked.push(file);
					}
				}
			}
			ctx.request_repaint();
		});
		input.set_onchange(Some(on_change.as_ref().unchecked_ref()));
		input.click();
		self.picker = Some((input, on_change));
	}

	/// Pasted or dropped files, checked like picked ones.
	pub fn stage(&mut self, files: Vec<web_sys::File>, messaging: &mut ui::MessagingUi) {
		for file in files {
			if let Err(notice) = self.admit(file) {
				messaging.toasts.push(ui::design::Level::Error, notice);
				break;
			}
		}
		self.project(messaging);
	}

	fn admit(&mut self, file: web_sys::File) -> Result<(), &'static str> {
		let size = file.size() as u64;
		if size == 0 {
			return Err("Empty files cannot be sent");
		}
		if self.staged.len() >= MAX_UPLOAD_FILES {
			return Err("Up to 10 files per message");
		}
		let total = self.staged.iter().map(|staged| staged.size).sum::<u64>() + size;
		if total > MAX_UPLOAD_BYTES {
			return Err("Files sent from the browser are limited to 100 MB together");
		}
		self.next_key += 1;
		let name = file.name();
		let preview = Picture::default();
		if previewable(&name, size)
			&& let Some(ctx) = &self.ctx
		{
			decode_into(&file, PREVIEW_EDGE, &preview, ctx);
		}
		self.staged.push(Staged {
			key: self.next_key,
			spoiler: name.starts_with("SPOILER_"),
			name,
			size,
			file,
			preview,
			view: None,
		});
		Ok(())
	}

	/// What the composer's upload tray shows, as desktop projects its native selection.
	fn project(&self, messaging: &mut ui::MessagingUi) {
		messaging.attachment = self
			.staged
			.first()
			.map(|staged| (staged.name.clone(), staged.size));
		messaging.attachment_files = self
			.staged
			.iter()
			.map(|staged| (staged.name.clone(), staged.size))
			.collect();
		messaging.attachment_keys = self.staged.iter().map(|staged| staged.key).collect();
		messaging.attachment_spoilers = self.staged.iter().map(|staged| staged.spoiler).collect();
		messaging.attachment_previews = self
			.staged
			.iter()
			.map(|staged| staged.preview.borrow().clone())
			.collect();
		messaging.attachment_loading = 0;
		messaging.attach_busy = self.staged.len() >= MAX_UPLOAD_FILES;
		messaging.upload_busy = !self.in_flight.is_empty();
	}

	/// Sends that carry staged files go out as uploads; everything else passes through.
	pub fn intercept(
		&mut self,
		commands: Vec<Command>,
		state: &mut State,
		link: &mut Link,
	) -> Vec<Command> {
		let mut rest = Vec::with_capacity(commands.len());
		for command in commands {
			// A message or a new forum post with files takes the staged-upload path, as on desktop.
			let target = match &command {
				Command::Send { channel, nonce, .. }
					if state.pending.iter().any(|pending| {
						pending.nonce == *nonce && !pending.attachments.is_empty()
					}) =>
				{
					Some((*channel, state.can_attach(*channel)))
				}
				Command::CreatePost {
					parent,
					attachments,
					..
				} if !attachments.is_empty() => Some((*parent, state.can_attach_post(*parent))),
				_ => None,
			};
			let Some((channel, allowed)) = target else {
				rest.push(command);
				continue;
			};
			let socket = link.socket().filter(|_| link.status() == Status::Live);
			let ready = allowed
				&& !self.staged.is_empty()
				&& self.scope == Some((state.generation, channel));
			let (Some(socket), true) = (socket, ready) else {
				if let Err(command) = post_failed(command, state) {
					state.return_unsent(command, NOT_SENT);
				}
				continue;
			};
			let files = std::mem::take(&mut self.staged);
			self.next_upload += 1;
			let upload_id = self.next_upload;
			let Ok(action) = encode(&ClientMessage::Action(Action {
				request_id: link.next_request(),
				command,
				upload: Some(upload_id),
			})) else {
				continue;
			};
			self.in_flight.insert(
				upload_id,
				InFlight {
					action: action.clone(),
					connection: link.connection(),
					last: None,
				},
			);
			let ctx = link.ctx().clone();
			wasm_bindgen_futures::spawn_local(async move {
				// Failures surface as the socket closing or the bridge reporting the upload.
				let _ = send_files(&socket, upload_id, &files, &action).await;
				ctx.request_repaint();
			});
		}
		rest
	}

	/// The bridge's reports on this tab's uploads, and uploads lost with the connection.
	fn statuses(&mut self, messaging: &mut ui::MessagingUi, state: &mut State, link: &mut Link) {
		for status in link.take_upload_statuses() {
			let Some(flight) = self.in_flight.get_mut(&status.upload_id) else {
				continue;
			};
			match status.state {
				UploadState::Finished => {
					self.in_flight.remove(&status.upload_id);
				}
				UploadState::Failed(_) | UploadState::Cancelled => {
					let flight = self.in_flight.remove(&status.upload_id).expect("present");
					if flight.return_unsent(state) {
						messaging.toasts.push(ui::design::Level::Error, NOT_SENT);
					}
				}
				state => flight.last = Some(state),
			}
		}
		let connection = link.connection();
		let lost: Vec<u64> = self
			.in_flight
			.iter()
			.filter(|(_, flight)| flight.connection != connection)
			.map(|(id, _)| *id)
			.collect();
		for id in lost {
			let flight = self.in_flight.remove(&id).expect("listed above");
			flight.return_unsent(state);
		}
		let (progress, sending) = self
			.in_flight
			.values()
			.find_map(|flight| match flight.last {
				Some(UploadState::Uploading { sent, total }) => Some((Some((sent, total)), false)),
				Some(UploadState::Sending) => Some((None, true)),
				_ => None,
			})
			.unwrap_or((None, false));
		messaging.update_upload_progress(progress, sending);
	}
}

/// Announces the files, streams their bytes in order, then sends the action that uses them.
async fn send_files(
	socket: &web_sys::WebSocket,
	upload_id: u64,
	files: &[Staged],
	action: &str,
) -> Result<(), JsValue> {
	let begin = encode(&ClientMessage::UploadBegin(UploadBegin {
		upload_id,
		files: files
			.iter()
			.map(|staged| UploadFile {
				name: staged.name.clone(),
				size: staged.size,
				spoiler: staged.spoiler,
			})
			.collect(),
	}))
	.map_err(|_| "encode")?;
	socket.send_with_str(&begin)?;
	for staged in files {
		let mut offset = 0u64;
		while offset < staged.size {
			let end = (offset + MAX_UPLOAD_CHUNK as u64).min(staged.size);
			let slice = staged
				.file
				.slice_with_f64_and_f64(offset as f64, end as f64)?;
			let buffer = JsFuture::from(slice.array_buffer()).await?;
			let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
			if bytes.len() as u64 != end - offset {
				return Err("the file changed while it was being sent".into());
			}
			while socket.buffered_amount() > HIGH_WATER {
				if socket.ready_state() != web_sys::WebSocket::OPEN {
					return Err("closed".into());
				}
				sleep(50).await;
			}
			socket.send_with_u8_array(&binary::upload_frame(upload_id, &bytes))?;
			offset = end;
		}
	}
	socket.send_with_str(action)
}

async fn sleep(ms: i32) {
	let promise = js_sys::Promise::new(&mut |resolve, _| {
		if let Some(window) = web_sys::window() {
			let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
		}
	});
	let _ = JsFuture::from(promise).await;
}
