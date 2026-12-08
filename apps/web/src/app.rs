//! The browser app: owns the client state and draws `ui::MessagingUi` every frame.
use client_core::State;

pub struct WebApp {
	messaging: ui::MessagingUi,
	state: State,
	#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
	link: crate::link::Link,
	#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
	images: crate::images::Images,
	#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
	uploads: crate::uploads::Uploads,
	#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
	notify: crate::notify::Notify,
	#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
	paste: crate::paste::Paste,
	#[cfg(target_arch = "wasm32")]
	prefs: crate::prefs::Prefs,
	#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
	account: crate::account::Account,
	#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
	downloads: crate::downloads::Downloads,
	/// A channel named by the page's `#/channels/..` hash, opened once the session has it.
	#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
	pending_route: Option<model::Id>,
}

impl WebApp {
	pub fn new(ctx: &egui::Context) -> Self {
		ui::fonts::install(ctx);
		ui::design::apply(ctx);
		#[allow(unused_mut, reason = "only the bridge build adjusts the UI here")]
		let mut messaging = ui::MessagingUi::default();
		#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
		let notify = crate::notify::Notify::new(&mut messaging);
		// After the notification default, so a saved choice wins.
		#[cfg(target_arch = "wasm32")]
		let prefs = crate::prefs::Prefs::load(&mut messaging, ctx);
		Self {
			#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
			notify,
			#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
			paste: crate::paste::Paste::new(ctx),
			#[cfg(target_arch = "wasm32")]
			prefs,
			#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
			account: crate::account::Account::default(),
			#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
			downloads: crate::downloads::Downloads::default(),
			messaging,
			state: initial_state(),
			#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
			link: crate::link::Link::new(ctx),
			#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
			images: crate::images::Images::new(ctx),
			#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
			uploads: crate::uploads::Uploads::default(),
			#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
			pending_route: crate::route::parse(&crate::route::browser::current()),
		}
	}

	/// One frame of the interface; returns what the user asked the client to do.
	pub fn frame(&mut self, ui: &mut egui::Ui) -> Vec<client_core::Command> {
		// As desktop does every frame: zoom follows the browser, GIF playback follows settings.
		self.messaging.sync_reading_zoom(ui.ctx());
		self.messaging.show(ui, &mut self.state)
	}
}

#[cfg(feature = "demo")]
fn initial_state() -> State {
	test_support::demo_state()
}

#[cfg(not(feature = "demo"))]
fn initial_state() -> State {
	State::default()
}

#[cfg(target_arch = "wasm32")]
impl eframe::App for WebApp {
	fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
		#[cfg(not(feature = "demo"))]
		{
			use crate::link::Status;
			self.link.update(&mut self.state);
			let status = self.link.status();
			if self.state.user.is_none() {
				connecting_screen(ui, status, self.link.notice.as_deref());
				return;
			}
			self.uploads
				.update(&mut self.messaging, &mut self.state, &mut self.link);
			let mut commands = self.open_pending_route(status);
			if let Some(channel) =
				self.notify
					.update(ui.ctx(), &mut self.messaging, &mut self.state)
				&& let Some(command) = self.state.select(channel)
			{
				commands.push(command);
			}
			commands.extend(self.frame(ui));
			self.paste.update(
				ui.ctx(),
				&mut self.messaging,
				&mut self.state,
				&mut self.uploads,
			);
			self.account.update(
				self.link.snapshots(),
				&mut self.messaging,
				&mut self.state,
			);
			commands.extend(self.state_hooks(ui.ctx()));
			self.downloads
				.update(&mut self.messaging, &self.state, ui.ctx());
			let commands = self
				.uploads
				.intercept(commands, &mut self.state, &mut self.link);
			self.link.dispatch(&mut self.state, commands);
			self.images.update(&mut self.messaging);
			if self.pending_route.is_none()
				&& let Some(hash) = crate::route::hash_for(&self.state)
			{
				crate::route::browser::replace(&hash);
			}
			if status != Status::Live {
				reconnecting_badge(ui.ctx());
			}
		}
		#[cfg(feature = "demo")]
		{
			let _commands = self.frame(ui);
		}
		self.prefs.update(&self.messaging, ui.ctx());
	}
}

#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
impl WebApp {
	/// What desktop's frame loop asks of the client state after drawing: removed reply targets,
	/// GIF favourite and emoji-usage saves to Discord, and preload retries.
	fn state_hooks(&mut self, ctx: &egui::Context) -> Vec<client_core::Command> {
		let deleted = self.state.take_reply_deletions();
		if let Some(&(channel, _)) = deleted.first() {
			let ids: Vec<_> = deleted.into_iter().map(|(_, id)| id).collect();
			self.messaging.messages_deleted(ctx, channel, &ids);
		}
		let mut commands: Vec<_> = self.state.take_gif_favorites_command().into_iter().collect();
		let now = web_time::Instant::now();
		if let Some(command) = self.state.take_emoji_frecency_command(now) {
			commands.push(command);
		} else if let Some(due) = self.state.emoji_frecency_due()
			&& due > now
		{
			ctx.request_repaint_after(due - now);
		}
		commands.extend(self.state.take_preload_retries());
		self.picture_pickers(ctx);
		commands
	}

	/// Desktop opens a native file dialog for these and resizes the picture natively; the browser
	/// build does not yet, so each request ends at once with a clear error instead of hanging.
	fn picture_pickers(&mut self, ctx: &egui::Context) {
		const NOT_YET: &str = "Choosing pictures isn't available in the browser yet";
		let ui = &mut self.messaging;
		if let Some(scope) = ui.take_profile_picture_request() {
			ui.accept_profile_picture(ctx, scope, Err(NOT_YET));
		}
		if let Some(scope) = ui.take_group_icon_request() {
			ui.accept_group_icon(ctx, scope, Err(NOT_YET));
		}
		if let Some(scope) = ui.take_create_server_icon_request() {
			ui.accept_create_server_icon(ctx, scope, Err(NOT_YET));
		}
		if let Some(scope) = ui.take_server_role_icon_request() {
			ui.accept_server_role_icon(ctx, scope, Err(NOT_YET));
		}
		if let Some(scope) = ui.take_server_icon_request() {
			ui.accept_server_icon(ctx, scope, Err(NOT_YET));
		}
		if let Some((generation, guild, request, _paths)) = ui.take_server_emoji_request() {
			ui.accept_server_emojis(ctx, (generation, guild, request), Err(NOT_YET));
		}
		if let Some(scope) = ui.take_server_sticker_request() {
			ui.accept_server_sticker(ctx, scope, Err(NOT_YET));
		}
	}

	/// Opens the deep-linked channel as soon as the live session knows it. A link to a channel
	/// the session never shows is dropped when the session is live and has its channel list.
	fn open_pending_route(&mut self, status: crate::link::Status) -> Vec<client_core::Command> {
		let Some(channel) = self.pending_route else {
			return Vec::new();
		};
		if status != crate::link::Status::Live || self.state.channels.is_empty() {
			return Vec::new();
		}
		self.pending_route = None;
		if self.state.channel(channel).is_none() {
			return Vec::new();
		}
		self.state.select(channel).into_iter().collect()
	}
}

#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
fn connecting_screen(ui: &mut egui::Ui, status: crate::link::Status, notice: Option<&str>) {
	use crate::link::Status;
	let text = match status {
		Status::Connecting | Status::Syncing => "Connecting to the bridge…",
		Status::Live => "Waiting for the Discord session…",
		Status::Waiting(_) => "Reconnecting…",
	};
	ui.centered_and_justified(|ui| {
		ui.vertical_centered(|ui| {
			ui.add_space(ui.available_height() / 2.0 - 30.0);
			ui.spinner();
			ui.label(text);
			if let Some(notice) = notice {
				ui.small(notice);
			}
		});
	});
}

/// The session stays usable while the bridge link recovers; this says that it is stale.
#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
fn reconnecting_badge(ctx: &egui::Context) {
	egui::Area::new(egui::Id::unique("swasm-reconnecting"))
		.anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 8.0))
		.order(egui::Order::Foreground)
		.interactable(false)
		.show(ctx, |ui| {
			egui::Frame::popup(ui.style()).show(ui, |ui| {
				ui.horizontal(|ui| {
					ui.spinner();
					ui.label("Reconnecting…");
				});
			});
		});
}
