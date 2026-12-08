//! Fake mode: synthetic data from `test-support`, no network. Every cloud test uses this.
use crate::hub::Hub;
use client_core::{Command, Envelope, Event};
use model::{Id, Message, User};
use std::sync::{Arc, Mutex};

pub const GENERATION: u64 = 1;
/// Discord's snowflake epoch (2015-01-01), for synthetic ids that sort by time.
const DISCORD_EPOCH_MS: u64 = 1_420_070_400_000;
const PAGE: u64 = 30;
/// Synthetic history per channel; older pages end here.
const HISTORY: u64 = 90;

pub struct Fake {
	hub: Arc<Hub>,
	user: User,
	last_id: Mutex<u64>,
}

fn snowflake(ms: u64) -> u64 {
	ms.saturating_sub(DISCORD_EPOCH_MS) << 22
}

/// History starts 30 days before the bridge did, one message per hour.
fn history_id(start: u64, index: u64) -> Id {
	Id(start + (index * 3_600_000 << 22) + 1)
}

impl Fake {
	pub fn start(hub: Arc<Hub>) -> Arc<Self> {
		let demo = test_support::demo_state();
		let user = demo.user.clone().expect("demo account");
		hub.publish(Envelope {
			generation: GENERATION,
			event: Event::Ready {
				permissions: test_support::permission_snapshot(&demo),
				user: user.clone(),
				guilds: demo.guilds.clone(),
				channels: demo.channels.clone(),
			},
		});
		Arc::new(Self {
			hub,
			user,
			last_id: Mutex::new(snowflake(now_ms())),
		})
	}

	fn emit(&self, event: Event) {
		self.hub.publish(Envelope {
			generation: GENERATION,
			event,
		});
	}

	fn next_id(&self) -> Id {
		let mut last = self
			.last_id
			.lock()
			.unwrap_or_else(|poison| poison.into_inner());
		*last = snowflake(now_ms()).max(*last + 1);
		Id(*last)
	}

	fn history_start() -> u64 {
		snowflake(now_ms().saturating_sub(30 * 86_400_000))
	}

	fn message(&self, id: Id, channel: Id, index: u64) -> Message {
		let mut message = test_support::message(index, channel);
		message.id = id;
		message.channel = channel;
		message.attachments.clear();
		message.embeds.clear();
		message.reactions = Some(Vec::new());
		message
	}

	/// Accepts one command; its effects arrive as events, like the real session's.
	pub fn execute(&self, command: Command) -> Result<(), String> {
		match command {
			Command::Send {
				channel,
				content,
				nonce,
				reply,
				..
			} => {
				let mut message = self.message(self.next_id(), channel, 0);
				message.author = self.user.clone();
				message.author_nick = None;
				message.author_roles.clear();
				message.content = content;
				message.mentions.clear();
				message.nonce = Some(nonce.clone());
				message.reply_to = reply.map(|reply| reply.target());
				self.emit(Event::SendResult {
					nonce,
					result: Ok(message.clone()),
				});
				self.emit(Event::Message(message));
			}
			Command::History {
				channel,
				before,
				after,
				request,
			} => {
				let start = Self::history_start();
				let index_of = |id: Id| ((id.0.saturating_sub(start + 1)) >> 22) / 3_600_000;
				let (from, to) = match (before, after) {
					(Some(before), _) => {
						let end = index_of(before).min(HISTORY);
						(end.saturating_sub(PAGE), end)
					}
					(None, Some(_)) => (HISTORY, HISTORY),
					(None, None) => (HISTORY - PAGE, HISTORY),
				};
				let messages = (from..to)
					.map(|index| self.message(history_id(start, index), channel, index))
					.collect();
				self.emit(Event::History {
					channel,
					request,
					older: before.is_some(),
					messages,
				});
			}
			// Accepted without a visible effect in fake mode.
			_ => {}
		}
		Ok(())
	}
}

fn now_ms() -> u64 {
	web_time::SystemTime::now()
		.duration_since(web_time::UNIX_EPOCH)
		.map_or(0, |elapsed| elapsed.as_millis() as u64)
}
