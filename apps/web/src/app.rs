//! The browser app: owns the client state and draws `ui::MessagingUi` every frame.
use client_core::State;

/// Element id of the `<canvas>` in `index.html`; the build randomizer rewrites both.
pub const CANVAS_ID: &str = "swasm_canvas";

pub struct WebApp {
	messaging: ui::MessagingUi,
	state: State,
	#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
	link: crate::link::Link,
}

impl WebApp {
	pub fn new(ctx: &egui::Context) -> Self {
		ui::fonts::install(ctx);
		ui::design::apply(ctx);
		Self {
			messaging: ui::MessagingUi::default(),
			state: initial_state(),
			#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
			link: crate::link::Link::new(ctx),
		}
	}

	/// One frame of the interface; returns what the user asked the client to do.
	pub fn frame(&mut self, ui: &mut egui::Ui) -> Vec<client_core::Command> {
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
			let commands = self.frame(ui);
			self.link.dispatch(&mut self.state, commands);
			if status != Status::Live {
				reconnecting_badge(ui.ctx());
			}
		}
		#[cfg(feature = "demo")]
		{
			let _commands = self.frame(ui);
		}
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
