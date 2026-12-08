//! Fans one session's events out to every connected tab, and keeps what a new tab needs.
//!
//! The snapshot is the latest account startup (`Startup`/`Ready`) followed by every reliable
//! event since, each stored already encoded. A new tab applies them to a fresh
//! `client_core::State`, then follows the live deltas. The log is bounded by bytes and items;
//! when it overflows, the oldest deltas after the startup are dropped (history the tab later
//! needs is requested again by its UI).
use bridge_protocol::{PROTOCOL_VERSION, ServerMessage};
use client_core::{Envelope, Event};
use std::{
	collections::VecDeque,
	sync::{Arc, Mutex},
};
use tokio::sync::broadcast;

const MAX_LOG_BYTES: usize = 64 * 1024 * 1024;
const MAX_LOG_ITEMS: usize = 200_000;
/// Frames a tab may fall behind before it is dropped and reconnects for a fresh snapshot.
const LIVE_FRAMES: usize = 4096;

pub struct Hub {
	inner: Mutex<Inner>,
	live: broadcast::Sender<Arc<str>>,
}

#[derive(Default)]
struct Inner {
	generation: u64,
	startup: Option<String>,
	log: VecDeque<String>,
	log_bytes: usize,
	dropped: u64,
}

impl Hub {
	pub fn new() -> Arc<Self> {
		Arc::new(Self {
			inner: Mutex::default(),
			live: broadcast::channel(LIVE_FRAMES).0,
		})
	}

	fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
		self.inner
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
	}

	/// Records one event and sends it to every tab.
	pub fn publish(&self, envelope: Envelope) {
		let event_json = match serde_json::to_string(&envelope.event) {
			Ok(json) => json,
			// Events that must not cross (the session secret) refuse to serialize.
			Err(_) => return,
		};
		let frame = event_frame(envelope.generation, &event_json);
		let mut inner = self.lock();
		match &envelope.event {
			Event::Startup(_) | Event::Ready { .. } => {
				inner.generation = envelope.generation;
				inner.startup = Some(event_json);
				inner.log.clear();
				inner.log_bytes = 0;
			}
			// Ephemeral: live only.
			Event::Typing(_) => {}
			_ => {
				inner.log_bytes += event_json.len();
				inner.log.push_back(event_json);
				while inner.log_bytes > MAX_LOG_BYTES || inner.log.len() > MAX_LOG_ITEMS {
					let Some(old) = inner.log.pop_front() else {
						break;
					};
					inner.log_bytes -= old.len();
					inner.dropped += 1;
				}
			}
		}
		// No tab connected is not an error.
		let _ = self.live.send(frame.into());
	}

	/// The snapshot frame plus a subscription that continues exactly after it.
	pub fn join(&self) -> (String, broadcast::Receiver<Arc<str>>) {
		let inner = self.lock();
		let receiver = self.live.subscribe();
		let mut events = String::with_capacity(
			inner.log_bytes + 64 + inner.startup.as_ref().map_or(0, String::len),
		);
		for (index, event) in inner.startup.iter().chain(inner.log.iter()).enumerate() {
			if index > 0 {
				events.push(',');
			}
			events.push_str(event);
		}
		let snapshot = format!(
			"{{\"v\":{PROTOCOL_VERSION},\"type\":\"snapshot\",\"data\":{{\"generation\":{},\"events\":[{events}]}}}}",
			inner.generation
		);
		(snapshot, receiver)
	}

	#[cfg(test)]
	pub fn dropped(&self) -> u64 {
		self.lock().dropped
	}
}

fn event_frame(generation: u64, event_json: &str) -> String {
	format!(
		"{{\"v\":{PROTOCOL_VERSION},\"type\":\"event\",\"data\":{{\"generation\":{generation},\"event\":{event_json}}}}}"
	)
}

/// Encodes a message that is not an event.
pub fn frame(message: &ServerMessage) -> Option<String> {
	bridge_protocol::encode(message).ok()
}

#[cfg(test)]
mod tests {
	use super::Hub;
	use bridge_protocol::ServerMessage;
	use client_core::{Envelope, Event};
	use model::Id;

	fn envelope(event: Event) -> Envelope {
		Envelope {
			generation: 4,
			event,
		}
	}

	#[test]
	fn snapshot_restarts_at_startup_and_continues_without_gaps() {
		let hub = Hub::new();
		let state = test_support::demo_state();
		hub.publish(envelope(Event::Delete {
			channel: Id(1),
			id: Id(2),
		}));
		hub.publish(envelope(Event::Ready {
			permissions: Default::default(),
			user: state.user.clone().unwrap(),
			guilds: state.guilds.clone(),
			channels: state.channels.clone(),
		}));
		hub.publish(envelope(Event::Message(test_support::message(500, Id(21)))));
		hub.publish(envelope(Event::Typing(client_core::typing::Signal {
			channel: Id(21),
			user: Id(2),
			timestamp: 0,
		})));
		let (snapshot, mut live) = hub.join();
		let Ok(ServerMessage::Snapshot(snapshot)) =
			bridge_protocol::decode::<ServerMessage>(&snapshot)
		else {
			panic!("snapshot frame");
		};
		assert_eq!(snapshot.generation, 4);
		// The pre-startup delete and the ephemeral typing signal are not replayed.
		assert!(matches!(
			snapshot.events.as_slice(),
			[Event::Ready { .. }, Event::Message(_)]
		));
		hub.publish(envelope(Event::Delete {
			channel: Id(21),
			id: Id(500),
		}));
		let frame = live.try_recv().expect("delta after the snapshot");
		assert!(matches!(
			bridge_protocol::decode::<ServerMessage>(&frame),
			Ok(ServerMessage::Event(event)) if matches!(event.event, Event::Delete { .. })
		));
	}

	#[test]
	fn log_is_bounded_by_items() {
		let hub = Hub::new();
		for id in 0..(super::MAX_LOG_ITEMS as u64 + 10) {
			hub.publish(envelope(Event::Delete {
				channel: Id(1),
				id: Id(id + 1),
			}));
		}
		assert_eq!(hub.dropped(), 10);
	}
}
