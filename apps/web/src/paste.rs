//! Clipboard and drag-and-drop for the composer, in place of desktop's `clipboard.rs` (arboard)
//! and its native drop handling. Text copy and paste themselves go through eframe; this answers
//! the composer's `AttachmentPaste` requests the way desktop's clipboard worker does:
//! - pasted text goes back to the composer (`pasted_text`), or is attached as `message.txt` when
//!   it cannot fit one message, like Discord;
//! - pasted files (the browser's `paste` event, which eframe reads only for text) and dropped
//!   files go to the upload tray. As on desktop, a file list outranks the text a copied file
//!   also offers.
use crate::uploads::Uploads;
use client_core::State;
use std::{cell::RefCell, rc::Rc};
use wasm_bindgen::{JsCast as _, closure::Closure};

/// A key-triggered request and the browser's `paste` event carrying the files arrive on
/// neighbouring frames; within this window they belong to one paste.
const PAIR_MS: f64 = 1000.0;

/// Files from the latest `paste` event, with the time it arrived.
type Pasted = Rc<RefCell<Option<(f64, Vec<web_sys::File>)>>>;

#[derive(Default)]
pub struct Paste {
	files: Pasted,
	/// When the composer last asked for a paste.
	requested: Option<f64>,
	handler: Option<Closure<dyn FnMut(web_sys::ClipboardEvent)>>,
}

impl Paste {
	pub fn new(ctx: &egui::Context) -> Self {
		let mut paste = Self::default();
		let Some(document) = web_sys::window().and_then(|window| window.document()) else {
			return paste;
		};
		let (files, ctx) = (paste.files.clone(), ctx.clone());
		let handler = Closure::<dyn FnMut(web_sys::ClipboardEvent)>::new(
			move |event: web_sys::ClipboardEvent| {
				let Some(list) = event.clipboard_data().and_then(|data| data.files()) else {
					return;
				};
				if list.length() == 0 {
					return;
				}
				let pasted: Vec<_> = (0..list.length()).filter_map(|i| list.get(i)).collect();
				*files.borrow_mut() = Some((js_sys::Date::now(), pasted));
				// The file wins: eframe must not also paste the file's name as text.
				event.prevent_default();
				event.stop_immediate_propagation();
				ctx.request_repaint();
			},
		);
		// Capture phase on the document runs before eframe's own listener.
		let options = web_sys::AddEventListenerOptions::new();
		options.set_capture(true);
		if document
			.add_event_listener_with_callback_and_add_event_listener_options(
				"paste",
				handler.as_ref().unchecked_ref(),
				&options,
			)
			.is_ok()
		{
			paste.handler = Some(handler);
		}
		paste
	}

	/// Runs after the UI each frame, when its paste request and dropped files are known.
	pub fn update(
		&mut self,
		ctx: &egui::Context,
		messaging: &mut ui::MessagingUi,
		state: &mut State,
		uploads: &mut Uploads,
	) {
		let now = js_sys::Date::now();
		let attachable = state.user.is_some()
			&& state.gateway_connected
			&& state.freshness != model::Freshness::Unavailable
			&& !messaging.has_edit_in(state.selected)
			&& state
				.selected
				.is_some_and(|channel| state.can_attach(channel) || state.can_attach_post(channel));

		if let Some(request) = messaging.attachment_paste_requested.take()
			&& let Some(channel) = state.selected
			&& !messaging.has_edit_in(state.selected)
		{
			self.requested = Some(now);
			if let Some(text) = request.text {
				let draft = state.drafts.get(&channel).map_or("", String::as_str);
				let fits = model::message_options::content(draft).0.chars().count()
					+ text.chars().count()
					<= state.content_limit();
				if !fits && attachable {
					match text_file(&text) {
						Some(file) => uploads.stage(vec![file], messaging),
						None => messaging
							.toasts
							.push(ui::design::Level::Error, "Could not attach the pasted text"),
					}
				} else {
					messaging.pasted_text = Some((channel, request.target, text));
					ctx.request_repaint();
				}
			}
			// A request without text is a file or image paste: its files come from the
			// `paste` listener, handled below.
		}

		let pasted = self.files.borrow_mut().take();
		if let Some((at, files)) = pasted {
			let paired = self
				.requested
				.is_some_and(|requested| (at - requested).abs() <= PAIR_MS);
			if !paired && now - at <= PAIR_MS {
				// The request may come on the next frame; keep the files until then.
				*self.files.borrow_mut() = Some((at, files));
			} else if paired && attachable {
				self.requested = None;
				uploads.stage(files, messaging);
			} else if paired {
				self.requested = None;
				messaging.toasts.push(
					ui::design::Level::Error,
					"Attaching files is unavailable here",
				);
			}
			// Unpaired and stale: the paste went to another field, which takes no files.
		}

		let dropped = ctx.input_mut(|input| std::mem::take(&mut input.raw.dropped_files));
		if !dropped.is_empty() {
			let files: Vec<_> = dropped
				.iter()
				.filter_map(|file| file.web_file().cloned())
				.collect();
			if messaging.accepts_server_emoji_drops() {
				messaging.toasts.push(
					ui::design::Level::Error,
					"Adding server emoji from files isn't available in the browser yet",
				);
			} else if attachable && !files.is_empty() {
				uploads.stage(files, messaging);
			} else {
				messaging.toasts.push(
					ui::design::Level::Error,
					"File not attached; return to a connected conversation and drop it again",
				);
			}
		}
	}
}

/// Pasted text too long for one message, as the `message.txt` file Discord also makes.
fn text_file(text: &str) -> Option<web_sys::File> {
	let parts = js_sys::Array::of1(&text.into());
	let options = web_sys::FilePropertyBag::new();
	options.set_type("text/plain");
	web_sys::File::new_with_str_sequence_and_options(&parts, "message.txt", &options).ok()
}
