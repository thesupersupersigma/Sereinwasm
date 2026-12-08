//! Fake mode: synthetic data from `test-support`, no network. Every cloud test uses this.
use crate::hub::Hub;
use client_core::{Command, Envelope, Event};
use model::{Id, Message, User};
use std::{
	collections::HashMap,
	sync::{Arc, Mutex},
};

pub const GENERATION: u64 = 1;
/// Discord's snowflake epoch (2015-01-01), for synthetic ids that sort by time.
const DISCORD_EPOCH_MS: u64 = 1_420_070_400_000;
const PAGE: u64 = 30;
/// Synthetic history per channel; older pages end here.
const HISTORY: u64 = 90;
/// Messages kept for edits and reactions; the store restarts past this.
const MAX_STORED: usize = 20_000;

pub struct Fake {
	hub: Arc<Hub>,
	user: User,
	last_id: Mutex<u64>,
	messages: Mutex<HashMap<Id, Message>>,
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
			messages: Mutex::default(),
		})
	}

	fn emit(&self, event: Event) {
		self.hub.publish(Envelope {
			generation: GENERATION,
			event,
		});
	}

	fn remember(&self, message: &Message) {
		let mut messages = self
			.messages
			.lock()
			.unwrap_or_else(|poison| poison.into_inner());
		if messages.len() >= MAX_STORED {
			messages.clear();
		}
		messages.insert(message.id, message.clone());
	}

	fn stored(&self, id: Id) -> Option<Message> {
		self.messages
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.get(&id)
			.cloned()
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

	/// A message with files the browser uploaded: its attachments carry their names and sizes
	/// (fake mode keeps no bytes).
	pub fn send_files(
		&self,
		command: Command,
		files: &[bridge_protocol::UploadFile],
	) -> Result<(), String> {
		if !matches!(command, Command::Send { .. }) {
			return Err("Only messages can carry files from the browser".into());
		}
		let attachments = files
			.iter()
			.map(|file| model::Attachment {
				id: self.next_id(),
				filename: file.name.clone(),
				description: None,
				content_type: None,
				size: file.size,
				media: Default::default(),
				spoiler: file.spoiler,
				duration_ms: None,
				waveform: Vec::new(),
			})
			.collect();
		self.send(command, attachments)
	}

	fn send(&self, command: Command, attachments: Vec<model::Attachment>) -> Result<(), String> {
		let Command::Send {
			channel,
			content,
			nonce,
			reply,
			..
		} = command
		else {
			return Err("not a message".into());
		};
		let mut message = self.message(self.next_id(), channel, 0);
		message.author = self.user.clone();
		message.author_nick = None;
		message.author_roles.clear();
		message.content = content;
		message.mentions.clear();
		message.attachments = attachments;
		message.nonce = Some(nonce.clone());
		message.reply_to = reply.map(|reply| reply.target());
		self.remember(&message);
		self.emit(Event::SendResult {
			nonce,
			result: Ok(message.clone()),
		});
		self.emit(Event::Message(message));
		Ok(())
	}

	/// Accepts one command; its effects arrive as events, like the real session's.
	pub fn execute(&self, command: Command) -> Result<(), String> {
		match command {
			command @ Command::Send { .. } => return self.send(command, Vec::new()),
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
				let messages: Vec<Message> = (from..to)
					.map(|index| self.message(history_id(start, index), channel, index))
					.collect();
				messages.iter().for_each(|message| self.remember(message));
				self.emit(Event::History {
					channel,
					request,
					older: before.is_some(),
					messages,
				});
			}
			Command::Edit {
				request,
				channel,
				message,
				content,
			} => {
				let result = self
					.stored(message)
					.ok_or(client_core::auth::Failure::Protocol)
					.map(|mut updated| {
						updated.content = content;
						updated.edited = true;
						updated.edited_at = Some(i128::from(now_ms()));
						self.remember(&updated);
						updated
					});
				self.emit(Event::Edited {
					request,
					channel,
					message,
					result,
				});
			}
			Command::Delete { channel, message } => {
				self.emit(Event::Delete {
					channel,
					id: message,
				});
			}
			Command::Pin {
				request,
				channel,
				message,
				pinned,
			} => self.emit(Event::Pinned {
				request,
				channel,
				message,
				pinned,
				result: Ok(()),
			}),
			Command::Reactions(command) => {
				use client_core::reactions::{Command as R, Event as E};
				self.emit(Event::Reactions(match command {
					R::Read {
						channel,
						message,
						request,
					} => E::Read {
						channel,
						message,
						request,
						result: Ok(self
							.stored(message)
							.and_then(|message| message.reactions)
							.unwrap_or_default()),
					},
					R::Set {
						channel,
						message,
						emoji,
						add,
						request,
					} => {
						self.emit(Event::Reactions(E::Written {
							channel,
							message,
							request,
							result: Ok(()),
						}));
						// What the gateway would echo back for this account's own reaction.
						E::Delta {
							channel,
							message,
							user: self.user.id,
							emoji,
							add,
							burst: false,
						}
					}
					R::Users {
						channel,
						message,
						emoji,
						request,
						..
					} => E::Users {
						channel,
						message,
						emoji,
						request,
						result: Ok(vec![self.user.clone()]),
					},
				}));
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
