//! The real session: desktop Serein's own `Connection` (compiled from `apps/desktop`), started
//! the way the desktop app starts it, with its events fanned out through the hub.
use crate::{connection::Connection, hub::Hub};
use client_core::{Command, Event, auth::SessionSecret};
use std::{path::Path, sync::Arc, time::Duration};
use tokio::sync::{Notify, mpsc, watch};
use zeroize::Zeroizing;

pub const GENERATION: u64 = 1;

pub struct Discord {
	commands: mpsc::Sender<Command>,
}

impl Discord {
	/// Starts the account session. Only fixed labels are ever logged, never the token.
	pub fn start(
		token: Zeroizing<String>,
		data_dir: &Path,
		hub: Arc<Hub>,
	) -> Result<Arc<Self>, String> {
		let secret = SessionSecret::from_owner_input(String::clone(&token))
			.map_err(|failure| format!("DISCORD_TOKEN rejected: {}", failure.label()))?;
		drop(token);
		// Discord's cookies and installation id keep this bridge the same device across restarts.
		discord_api::device::keep_in(data_dir.join("discord-device.json"));
		let wake = Arc::new(Notify::new());
		let ctx = egui::Context::default();
		{
			let wake = wake.clone();
			ctx.set_request_repaint_callback(move |_| wake.notify_one());
		}
		let (_proxy_send, api_proxy) = watch::channel(None);
		let mut connection = Connection::start(
			&tokio::runtime::Handle::current(),
			Arc::new(secret),
			GENERATION,
			None,
			Default::default(),
			api_proxy,
			ctx,
		);
		let commands = connection.commands.clone();
		tokio::spawn(async move {
			// Keeps the proxy route channel open for the session's lifetime.
			let _proxy_send = _proxy_send;
			let mut reported = false;
			loop {
				tokio::select! {
					() = wake.notified() => {}
					() = tokio::time::sleep(Duration::from_millis(250)) => {}
				}
				while let Ok(envelope) = connection.typing.try_recv() {
					hub.publish(envelope);
				}
				while let Ok(envelope) = connection.events.try_recv() {
					hub.publish(envelope);
				}
				let terminal = *connection.terminal.borrow();
				if let Some(failure) = terminal
					&& !reported
				{
					reported = true;
					crate::log(&format!("discord session stopped: {}", failure.label()));
					hub.publish(client_core::Envelope {
						generation: GENERATION,
						event: Event::Failure(failure),
					});
				}
			}
		});
		Ok(Arc::new(Self { commands }))
	}

	pub fn execute(&self, command: Command) -> Result<(), String> {
		self.commands
			.try_send(command)
			.map_err(|error| match error {
				mpsc::error::TrySendError::Full(_) => {
					"Work queue full; action was not sent".to_owned()
				}
				mpsc::error::TrySendError::Closed(_) => {
					"The Discord session has stopped".to_owned()
				}
			})
	}
}
