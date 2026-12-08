//! Sereinwasm bridge: the native half. Owns the Discord session (or a synthetic one in fake
//! mode), serves the web build at `/`, and talks to browser tabs over one WebSocket.
mod access;
mod config;
mod discord;
mod fake;
mod hub;
mod media;
mod server;
mod staging;

// Desktop Serein's connection layer, compiled unchanged. The modules below stand in for the
// desktop-only pieces it names at the crate root.
#[path = "../../desktop/src/connection.rs"]
#[allow(dead_code, clippy::all)]
mod connection;
#[path = "../../desktop/src/spotify.rs"]
#[allow(dead_code, unexpected_cfgs, clippy::all)]
mod spotify;

/// A server has no local games to detect; the session simply never reports one.
#[allow(dead_code)]
mod game_activity {
	use discord_protocol::rpc::Activity;
	use model::{
		User,
		registered_games::{RegisteredGame, RunningGame},
	};
	use std::sync::Arc;
	use tokio::sync::watch;

	pub type Detection = Result<Option<model::RichActivity>, &'static str>;

	pub struct Registered {
		pub games: watch::Receiver<Vec<RegisteredGame>>,
		pub current: watch::Sender<Option<RunningGame>>,
	}

	#[allow(clippy::too_many_arguments)]
	pub async fn run(
		_sharing: (
			watch::Receiver<bool>,
			watch::Receiver<Option<extensions::CustomRichPresence>>,
			Registered,
		),
		_activity: watch::Sender<Option<Activity>>,
		_report: watch::Sender<Detection>,
		_invites: watch::Sender<Option<(u64, String)>>,
		_ctx: egui::Context,
		_user: User,
		_api: Arc<discord_api::DiscordApi>,
	) {
		std::future::pending::<()>().await;
	}
}

/// Attachment uploads arrive from the browser in a later phase; the type is what the
/// connection's upload queue carries.
mod uploads {
	use client_core::Command;
	use discord_api::upload::{Source, Status};
	use tokio::sync::watch;

	pub struct UploadRequest {
		pub command: Command,
		pub source: Vec<Source>,
		pub progress: watch::Sender<Status>,
		pub cancel: watch::Sender<bool>,
	}
}

/// The server has no interactive user, so it is never idle.
fn system_idle() -> Option<std::time::Duration> {
	None
}

/// One bounded line to stderr. Never pass tokens or message contents.
pub fn log(line: &str) {
	let line: String = line.chars().take(300).collect();
	eprintln!("[bridge] {line}");
}

#[tokio::main]
async fn main() {
	let config = match config::Config::load(std::env::args().skip(1), |key| std::env::var(key).ok())
	{
		Ok(config) => config,
		Err(message) => {
			log(&message);
			std::process::exit(2);
		}
	};
	if let Err(message) = server::run(config).await {
		log(&message);
		std::process::exit(1);
	}
}
