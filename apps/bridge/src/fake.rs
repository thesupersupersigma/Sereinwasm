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
/// Sending exactly this makes the other synthetic user write in [`DIRECT`] (notification check).
pub const NOTIFY_TEST: &str = "swasm:notify-test";
/// The synthetic direct conversation with the other user.
const DIRECT: Id = Id(22);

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
		// What a real session learns at startup: not Do Not Disturb, default delivery
		// everywhere. Without it no message is allowed to alert.
		for event in [
			client_core::notifications::Event::Presence(Some(false)),
			client_core::notifications::Event::Settings {
				entries: Vec::new(),
				replace: true,
			},
		] {
			hub.publish(Envelope {
				generation: GENERATION,
				event: Event::NotificationPreferences(event),
			});
		}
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
		if !matches!(command, Command::Send { .. } | Command::CreatePost { .. }) {
			return Err("Only messages and forum posts can carry files from the browser".into());
		}
		let channel = match &command {
			Command::Send { channel, .. } => *channel,
			Command::CreatePost { parent, .. } => *parent,
			_ => Id(0),
		};
		let attachments = files
			.iter()
			.map(|file| {
				let id = self.next_id();
				(id, file)
			})
			.map(|(id, file)| model::Attachment {
				id,
				filename: file.name.clone(),
				description: None,
				content_type: None,
				size: file.size,
				// The shape of a real CDN object, so saving and copying work in fake mode; the
				// bridge never fetches it there (`/media` and `/download` answer placeholders).
				media: model::EmbedMedia {
					url: Some(format!(
						"https://cdn.discordapp.com/attachments/{}/{}/{}",
						channel.0,
						id.0,
						js_safe(&file.name)
					)),
					..Default::default()
				},
				spoiler: file.spoiler,
				duration_ms: None,
				waveform: Vec::new(),
			})
			.collect();
		if matches!(command, Command::CreatePost { .. }) {
			return self.post(command, attachments);
		}
		self.send(command, attachments)
	}

	/// A new forum post: the thread, then its starter message carrying the files.
	fn post(&self, command: Command, attachments: Vec<model::Attachment>) -> Result<(), String> {
		let Command::CreatePost {
			parent,
			guild,
			title,
			content,
			tags,
			request,
			..
		} = command
		else {
			return Err("not a forum post".into());
		};
		let thread = model::Channel {
			user_limit: None,
			bitrate: None,
			slowmode: 0,
			id: self.next_id(),
			guild: Some(guild),
			parent_id: Some(parent),
			position: 0,
			name: title,
			icon: None,
			kind: 11,
			recipients: vec![],
			last_message: None,
			member_list_id: None,
			tags: (!tags.is_empty()).then(|| {
				Box::new(model::forum::Tags {
					applied: tags,
					..Default::default()
				})
			}),
			message_count: Some(0),
		};
		let mut starter = self.message(thread.id, thread.id, 0);
		starter.author = self.user.clone();
		starter.author_nick = None;
		starter.author_roles.clear();
		starter.content = content;
		starter.mentions.clear();
		starter.attachments = attachments;
		starter.nonce = None;
		self.remember(&starter);
		self.emit(Event::PostCreated {
			parent,
			request,
			result: Ok(thread),
		});
		self.emit(Event::Message(starter));
		Ok(())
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
		let ping = message.content == NOTIFY_TEST;
		self.emit(Event::Message(message));
		if ping {
			self.direct_reply();
		}
		Ok(())
	}

	/// The other synthetic user writes in the synthetic direct conversation, so browser
	/// notifications can be checked in fake mode.
	fn direct_reply(&self) {
		let mut reply = self.message(self.next_id(), DIRECT, 1);
		reply.content = "A synthetic direct message for the notification check".into();
		reply.nonce = None;
		self.remember(&reply);
		self.emit(Event::Message(reply));
	}

	/// Accepts one command; its effects arrive as events, like the real session's.
	pub fn execute(&self, command: Command) -> Result<(), String> {
		match command {
			command @ Command::Send { .. } => return self.send(command, Vec::new()),
			command @ Command::CreatePost { .. } => return self.post(command, Vec::new()),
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

/// A file name as one URL path segment.
fn js_safe(name: &str) -> String {
	url::form_urlencoded::byte_serialize(name.as_bytes())
		.collect::<String>()
		.replace('+', "%20")
}

#[cfg(test)]
mod tests {
	use super::*;
	use bridge_protocol::{ServerMessage, decode};
	use client_core::State;

	#[test]
	fn notify_test_message_raises_one_notification() {
		let hub = Hub::new();
		let fake = Fake::start(hub.clone());
		fake.execute(Command::Send {
			sticker: None,
			channel: Id(21),
			content: NOTIFY_TEST.into(),
			nonce: "n".into(),
			reply: None,
		})
		.unwrap();
		let (snapshot, _) = hub.join();
		let Ok(ServerMessage::Snapshot(snapshot)) = decode::<ServerMessage>(&snapshot) else {
			panic!("snapshot");
		};
		let mut state = State {
			generation: snapshot.generation,
			..State::default()
		};
		for event in snapshot.events {
			state.apply(Envelope {
				generation: snapshot.generation,
				event,
			});
		}
		let notification = state.take_notification().expect("a notification");
		assert_eq!(notification.channel, DIRECT);
		assert!(state.take_notification().is_none());
	}

	#[test]
	fn forum_post_with_files_creates_the_thread_and_its_starter() {
		let hub = Hub::new();
		let fake = Fake::start(hub.clone());
		let file = |name: &str| bridge_protocol::UploadFile {
			name: name.into(),
			size: 3,
			spoiler: false,
		};
		fake.send_files(
			Command::CreatePost {
				parent: Id(26),
				guild: Id(1),
				title: "With files".into(),
				content: "starter".into(),
				tags: Vec::new(),
				attachments: vec!["a.txt".into()],
				request: 7,
			},
			&[file("a.txt")],
		)
		.unwrap();
		let (snapshot, _) = hub.join();
		let Ok(ServerMessage::Snapshot(snapshot)) = decode::<ServerMessage>(&snapshot) else {
			panic!("snapshot");
		};
		let thread = snapshot
			.events
			.iter()
			.find_map(|event| match event {
				Event::PostCreated {
					parent: Id(26),
					request: 7,
					result: Ok(thread),
				} => Some(thread.id),
				_ => None,
			})
			.expect("the post");
		assert!(snapshot.events.iter().any(|event| matches!(event,
			Event::Message(message) if message.channel == thread
				&& message.attachments.iter().any(|file| file.filename == "a.txt")
				&& model::valid_attachments(&message.attachments))));
	}
}
