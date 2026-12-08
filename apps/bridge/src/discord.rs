//! The real session: desktop Serein's own `Connection` (compiled from `apps/desktop`), started
//! the way the desktop app starts it, with its events fanned out through the hub.
use crate::{connection::Connection, hub::Hub};
use bridge_protocol::UploadState;
use client_core::{Command, Event, auth::SessionSecret};
use std::{path::Path, sync::Arc, time::Duration};
use tokio::sync::{Notify, mpsc, watch};
use zeroize::Zeroizing;

pub const GENERATION: u64 = 1;

/// Session milestones for the server log, so a failed first deploy can be diagnosed from it.
/// Fixed labels and counts only: never names, message contents, ids or the token.
#[derive(Default)]
pub struct Lifecycle {
	disconnects: u64,
	failures: u64,
}

impl Lifecycle {
	pub fn line(&mut self, event: &Event) -> Option<String> {
		let failure = |what: &str, failure: &client_core::auth::Failure| {
			format!("discord: {what} failed: {}", failure.label())
		};
		let line = match event {
			Event::Startup(_) => "discord: account data received".to_owned(),
			Event::Ready {
				guilds, channels, ..
			} => format!(
				"discord: ready ({} servers, {} channels)",
				guilds.len(),
				channels.len()
			),
			Event::Resumed => "discord: gateway resumed".to_owned(),
			Event::Disconnected => {
				self.disconnects += 1;
				// The connection reconnects by itself; the first few and then every 50th say so.
				if self.disconnects > 5 && self.disconnects % 50 != 0 {
					return None;
				}
				format!("discord: gateway disconnected (#{})", self.disconnects)
			}
			Event::Failure(failure) => return self.bounded(format!(
				"discord: session failure: {}",
				failure.label()
			)),
			Event::SendResult { result: Err(error), .. } => return self.bounded(failure("send", error)),
			Event::Edited { result: Err(error), .. } => return self.bounded(failure("edit", error)),
			Event::HistoryFailed { failure: error, .. } => {
				return self.bounded(failure("history", error));
			}
			Event::SendThrottled { .. } => return self.bounded("discord: send throttled".into()),
			Event::SendChallenge { .. } => {
				return self.bounded("discord: send needs a captcha".into());
			}
			_ => return None,
		};
		Some(line)
	}

	/// Failures are logged up to 200 times per session, so a loop cannot fill the disk.
	fn bounded(&mut self, line: String) -> Option<String> {
		self.failures += 1;
		(self.failures <= 200).then_some(line)
	}
}

pub struct Discord {
	commands: mpsc::Sender<Command>,
	uploads: mpsc::Sender<crate::uploads::UploadRequest>,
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
		let uploads = connection.uploads.clone();
		tokio::spawn(async move {
			// Keeps the proxy route channel open for the session's lifetime.
			let _proxy_send = _proxy_send;
			let mut reported = false;
			let mut lifecycle = Lifecycle::default();
			crate::log("discord: connecting");
			loop {
				tokio::select! {
					() = wake.notified() => {}
					() = tokio::time::sleep(Duration::from_millis(250)) => {}
				}
				while let Ok(envelope) = connection.typing.try_recv() {
					hub.publish(envelope);
				}
				while let Ok(envelope) = connection.events.try_recv() {
					if let Some(line) = lifecycle.line(&envelope.event) {
						crate::log(&line);
					}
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
		Ok(Arc::new(Self { commands, uploads }))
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

	/// Sends a message with the browser's files through desktop's own upload path. Progress goes
	/// to `report`; the staged files are deleted once the upload ends either way.
	pub fn upload(
		&self,
		command: Command,
		ready: crate::staging::Ready,
		report: impl Fn(UploadState) + Send + 'static,
	) -> Result<(), String> {
		use discord_api::upload::{Source, Status};
		if !matches!(command, Command::Send { .. } | Command::CreatePost { .. }) {
			return Err("Only messages and forum posts can carry files from the browser".into());
		}
		let uploads = self.uploads.clone();
		tokio::spawn(async move {
			let mut source = Vec::with_capacity(ready.files.len());
			for (file, path) in ready.files.iter().zip(&ready.paths.0) {
				match Source::inspect(path.clone()).await {
					Ok(mut inspected) => {
						inspected.set_spoiler(file.spoiler);
						source.push(inspected);
					}
					Err(reason) => return report(UploadState::Failed(reason.into())),
				}
			}
			let (progress, mut status) = watch::channel(Status::Preparing);
			let (cancel, _cancelled) = watch::channel(false);
			let request = crate::uploads::UploadRequest {
				command,
				source,
				progress,
				cancel,
			};
			if uploads.try_send(request).is_err() {
				return report(UploadState::Failed(
					"Upload queue full; send the files again".into(),
				));
			}
			while status.changed().await.is_ok() {
				let state = match *status.borrow_and_update() {
					Status::Preparing => continue,
					Status::Uploading { sent, total } => UploadState::Uploading { sent, total },
					Status::Verifying => UploadState::Verifying,
					Status::Sending => UploadState::Sending,
					Status::Finished => UploadState::Finished,
					Status::Cancelled => UploadState::Cancelled,
					Status::Failed(reason) => UploadState::Failed(reason.into()),
				};
				let terminal = matches!(
					state,
					UploadState::Finished | UploadState::Cancelled | UploadState::Failed(_)
				);
				report(state);
				if terminal {
					break;
				}
			}
			// The files go once the upload has ended, or the connection dropped it.
			drop(ready);
		});
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn lifecycle_lines_are_labels_and_bounded() {
		let mut lifecycle = Lifecycle::default();
		let lines: Vec<_> = (0..120)
			.filter_map(|_| lifecycle.line(&Event::Disconnected))
			.collect();
		assert_eq!(lines.len(), 5 + 2, "{lines:?}");
		let failure = client_core::auth::Failure::ProtocolAt("a fixed label");
		for _ in 0..300 {
			lifecycle.line(&Event::Failure(failure));
		}
		assert!(lifecycle.line(&Event::Failure(failure)).is_none());
		assert!(lifecycle.line(&Event::Resumed).is_some());
	}
}
