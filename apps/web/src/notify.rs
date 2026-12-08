//! Message alerts through the Web Notifications API, from the same queue desktop's
//! `notification_runtime.rs` reads (`State::take_notification`), with the same rules for when a
//! message alerts: notifications on, not Do Not Disturb, and not the conversation in view.
//! Sounds and unread badges are desktop only for now. The browser asks for permission when the
//! owner turns notifications on or sends a test from settings (a click, as browsers require).
use client_core::State;
use model::{Id, PresenceStatus};
use std::{cell::Cell, rc::Rc};
use wasm_bindgen::{JsCast as _, closure::Closure};

pub struct Notify {
	was_enabled: bool,
	/// Permission was requested on a click this page load.
	asked: bool,
	/// A clicked alert's conversation, opened on the next frame.
	activated: Rc<Cell<Option<Id>>>,
	/// Click handlers live as long as their notification can be clicked.
	handlers: Vec<Closure<dyn FnMut()>>,
}

impl Notify {
	pub fn new(messaging: &mut ui::MessagingUi) -> Self {
		messaging.notification_test_available = supported();
		// Desktop's default preference, until the web app keeps settings across reloads.
		messaging.notifications_enabled = true;
		Self {
			was_enabled: true,
			asked: false,
			activated: Rc::default(),
			handlers: Vec::new(),
		}
	}

	/// Delivers queued alerts; returns the conversation a clicked alert asks to open.
	pub fn update(
		&mut self,
		ctx: &egui::Context,
		messaging: &mut ui::MessagingUi,
		state: &mut State,
	) -> Option<Id> {
		let enabled = messaging.notifications_enabled;
		// Browsers only ask in answer to a click: the first one on the page, or turning
		// notifications on in settings.
		let clicked = ctx.input(|input| input.pointer.any_pressed());
		if enabled && ((!self.was_enabled) || (clicked && !self.asked)) {
			self.asked |= clicked;
			request_permission();
		}
		self.was_enabled = enabled;
		if std::mem::take(&mut messaging.notification_test_requested) {
			request_permission();
			self.show(None, "Sereinwasm", "Notifications work in this browser.");
		}
		messaging.notification_status = status();
		let audible = messaging.own_presence.status != PresenceStatus::DoNotDisturb;
		let focused = web_sys::window()
			.and_then(|window| window.document())
			.and_then(|document| document.has_focus().ok())
			.unwrap_or(false);
		while let Some(notification) = state.take_notification() {
			let current = focused && messaging.viewing_latest(notification.channel);
			if enabled && audible && !current {
				self.show(
					Some(notification.channel),
					&notification.sender,
					&notification.preview,
				);
			}
		}
		self.activated.take()
	}

	fn show(&mut self, channel: Option<Id>, title: &str, body: &str) {
		if permission() != Some(web_sys::NotificationPermission::Granted) {
			return;
		}
		let options = web_sys::NotificationOptions::new();
		options.set_body(body);
		// One alert per conversation: a newer message replaces the older one.
		if let Some(channel) = channel {
			options.set_tag(&format!("swasm-{}", channel.0));
		}
		let Ok(notification) = web_sys::Notification::new_with_options(title, &options) else {
			return;
		};
		if let Some(channel) = channel {
			let activated = self.activated.clone();
			let on_click = Closure::<dyn FnMut()>::new(move || {
				activated.set(Some(channel));
				if let Some(window) = web_sys::window() {
					let _ = window.focus();
				}
			});
			notification.set_onclick(Some(on_click.as_ref().unchecked_ref()));
			// Bounded: old handlers go once their notifications are long replaced.
			if self.handlers.len() >= 64 {
				self.handlers.remove(0);
			}
			self.handlers.push(on_click);
		}
	}
}

fn supported() -> bool {
	web_sys::window().is_some_and(|window| {
		js_sys::Reflect::has(&window, &"Notification".into()).unwrap_or(false)
	})
}

fn permission() -> Option<web_sys::NotificationPermission> {
	supported().then(web_sys::Notification::permission)
}

fn request_permission() {
	if permission() == Some(web_sys::NotificationPermission::Default) {
		let _ = web_sys::Notification::request_permission();
	}
}

fn status() -> &'static str {
	match permission() {
		None => "This browser cannot show notifications",
		Some(web_sys::NotificationPermission::Granted) => "",
		Some(web_sys::NotificationPermission::Denied) => {
			"The browser blocks notifications for this site; allow them in its site settings"
		}
		Some(_) => "The browser will ask to allow notifications",
	}
}
