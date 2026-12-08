//! The browser app: owns the client state and draws `ui::MessagingUi` every frame.
use client_core::State;

/// Element id of the `<canvas>` in `index.html`; the build randomizer rewrites both.
pub const CANVAS_ID: &str = "swasm_canvas";

pub struct WebApp {
	messaging: ui::MessagingUi,
	state: State,
}

impl WebApp {
	pub fn new(ctx: &egui::Context) -> Self {
		ui::fonts::install(ctx);
		ui::design::apply(ctx);
		Self {
			messaging: ui::MessagingUi::default(),
			state: initial_state(),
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
		let _commands = self.frame(ui);
	}
}
