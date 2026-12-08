//! Sereinwasm browser shell: Serein's egui interface on an eframe web canvas.
#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]

mod account;
mod animation;
mod app;
mod downloads;
#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
mod images;
#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
mod link;
#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
mod notify;
#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
mod paste;
mod prefs;
mod route;
#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
mod uploads;

#[cfg(target_arch = "wasm32")]
fn main() {
	use wasm_bindgen::JsCast as _;
	eframe::WebLogger::init(log::LevelFilter::Warn).ok();
	wasm_bindgen_futures::spawn_local(async {
		let document = web_sys::window()
			.and_then(|window| window.document())
			.expect("a browser document");
		// The page's only canvas: its id is renamed per build (tools/swasm-randomize).
		let canvas = document
			.query_selector("canvas")
			.ok()
			.flatten()
			.expect("the app canvas")
			.dyn_into::<web_sys::HtmlCanvasElement>()
			.expect("the app canvas is a <canvas>");
		let result = eframe::WebRunner::new()
			.start(
				canvas,
				eframe::WebOptions::default(),
				Box::new(|cc| Ok(Box::new(app::WebApp::new(&cc.egui_ctx)))),
			)
			.await;
		if let Err(error) = result {
			log::error!("failed to start: {error:?}");
		}
	});
}

#[cfg(not(target_arch = "wasm32"))]
fn main() {
	eprintln!("apps/web only runs in a browser: build it with `trunk build` in apps/web.");
	std::process::exit(2);
}
