//! Device preferences kept in the browser's `localStorage`, like desktop's `app_settings.rs`
//! keeps them in its SQLite store (`local_store::AppPreferences`, native only). Only what the
//! browser uses is kept: window geometry, updates, graphics, title bar, transparency, voice,
//! disk caches, diagnostics and plugins are desktop only. Same bounds as desktop's `is_valid`.
//! Theme and colour preset, which desktop keeps in their own rows, are kept here too.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WebPreferences {
	/// `None` follows the browser's locale; otherwise a bounded BCP 47 tag.
	language: Option<String>,
	notifications_enabled: bool,
	notification_options: model::notification_preferences::Device,
	show_hidden_channels: bool,
	text_sizes: model::TextSizes,
	hide_nitro_emojis: bool,
	convert_emoticons: bool,
	hide_blocked_messages: bool,
	hide_ignored_messages: bool,
	hide_chat_server_tags: bool,
	preload_on_hover: bool,
	message_requests_collapsed: bool,
	primary_color: Option<[u8; 3]>,
	keybinds: model::Keybinds,
	expanded_folders: Vec<u64>,
	cosmetics: model::CosmeticPreferences,
	time_format: model::TimeFormat,
	/// Zoom, sidebar width, member lists, compact mode, GIF playback (desktop's
	/// `reading_settings.rs`).
	reading: model::ReadingPreferences,
	/// "system", "light" or "dark".
	theme: String,
	/// Colour preset key (`ui::design::Variant::key`); unknown keys fall back to the default.
	variant: String,
}

impl WebPreferences {
	pub fn observe(ui: &ui::MessagingUi, ctx: &egui::Context) -> Self {
		Self {
			theme: match ctx.options(|options| options.theme_preference) {
				egui::ThemePreference::System => "system",
				egui::ThemePreference::Light => "light",
				egui::ThemePreference::Dark => "dark",
			}
			.to_owned(),
			variant: ui::design::variant().key().to_owned(),
			language: ui.language.preference().map(str::to_owned),
			notifications_enabled: ui.notifications_enabled,
			notification_options: ui.notification_options,
			show_hidden_channels: ui.show_hidden_channels,
			text_sizes: ui.text_sizes,
			hide_nitro_emojis: ui.hide_nitro_emojis,
			convert_emoticons: ui.convert_emoticons,
			hide_blocked_messages: ui.hide_blocked_messages,
			hide_ignored_messages: ui.hide_ignored_messages,
			hide_chat_server_tags: ui.hide_chat_server_tags,
			preload_on_hover: ui.preload_on_hover,
			message_requests_collapsed: ui.message_requests_collapsed,
			primary_color: ui.primary_color,
			keybinds: ui.keybinds.clone(),
			expanded_folders: ui.expanded_folders.clone(),
			cosmetics: ui.cosmetics,
			time_format: ui.time_format,
			reading: ui.reading_preferences,
		}
	}

	pub fn apply(&self, ui: &mut ui::MessagingUi, ctx: &egui::Context) {
		ctx.set_theme(match self.theme.as_str() {
			"light" => egui::ThemePreference::Light,
			"dark" => egui::ThemePreference::Dark,
			_ => egui::ThemePreference::System,
		});
		ui::design::set_variant(ui::design::Variant::from_key(&self.variant).unwrap_or_default());
		ui::design::apply(ctx);
		ui.language = ui::i18n::Language::from_preference(self.language.as_deref());
		ui::i18n::set_current(ui.language);
		ui.notifications_enabled = self.notifications_enabled;
		ui.notification_options = self.notification_options;
		ui.show_hidden_channels = self.show_hidden_channels;
		ui.text_sizes = self.text_sizes;
		ui.hide_nitro_emojis = self.hide_nitro_emojis;
		ui.convert_emoticons = self.convert_emoticons;
		ui.hide_blocked_messages = self.hide_blocked_messages;
		ui.hide_ignored_messages = self.hide_ignored_messages;
		ui.hide_chat_server_tags = self.hide_chat_server_tags;
		ui.preload_on_hover = self.preload_on_hover;
		ui.message_requests_collapsed = self.message_requests_collapsed;
		ui.primary_color = self.primary_color;
		ui.keybinds = self.keybinds.clone();
		ui.expanded_folders.clone_from(&self.expanded_folders);
		ui.cosmetics = self.cosmetics;
		ui.time_format = self.time_format;
		ui::local_time::set_format(ui.time_format, ui.language);
		ui.apply_reading_preferences(ctx, self.reading);
	}

	pub fn is_valid(&self) -> bool {
		self.language.as_ref().is_none_or(|language| {
			!language.is_empty()
				&& language.len() <= 35
				&& language
					.bytes()
					.all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
		}) && self.expanded_folders.len() <= 256
			&& self.keybinds.is_valid()
			&& self.text_sizes.is_valid()
			&& self.theme.len() <= 16
			&& self.variant.len() <= 64
			&& self.reading.is_valid()
	}

	/// Saved JSON laid over `defaults` field by field, so a value from an older or newer
	/// build keeps the fields it has. Unreadable or invalid input changes nothing.
	pub fn merged(defaults: &Self, saved: &str) -> Option<Self> {
		let serde_json::Value::Object(saved) = serde_json::from_str(saved).ok()? else {
			return None;
		};
		let serde_json::Value::Object(mut value) = serde_json::to_value(defaults).ok()? else {
			return None;
		};
		for (key, field) in saved {
			if let Some(slot) = value.get_mut(&key) {
				*slot = field;
			}
		}
		let merged: Self = serde_json::from_value(serde_json::Value::Object(value)).ok()?;
		merged.is_valid().then_some(merged)
	}
}

/// Loads at start and writes back whenever a valid preference changes.
pub struct Prefs {
	current: WebPreferences,
}

#[cfg(target_arch = "wasm32")]
impl Prefs {
	/// Storage key; versioned so an incompatible layout can start fresh.
	const KEY: &str = "swasm.prefs.v1";

	pub fn load(ui: &mut ui::MessagingUi, ctx: &egui::Context) -> Self {
		let defaults = WebPreferences::observe(ui, ctx);
		let current = storage()
			.and_then(|storage| storage.get_item(Self::KEY).ok().flatten())
			.and_then(|saved| WebPreferences::merged(&defaults, &saved))
			.unwrap_or(defaults);
		current.apply(ui, ctx);
		Self { current }
	}

	pub fn update(&mut self, ui: &ui::MessagingUi, ctx: &egui::Context) {
		let value = WebPreferences::observe(ui, ctx);
		if value == self.current || !value.is_valid() {
			return;
		}
		// Storage can be full or blocked (private windows); the change still holds for this page.
		if let (Some(storage), Ok(json)) = (storage(), serde_json::to_string(&value)) {
			let _ = storage.set_item(Self::KEY, &json);
		}
		self.current = value;
	}
}

#[cfg(target_arch = "wasm32")]
fn storage() -> Option<web_sys::Storage> {
	web_sys::window()?.local_storage().ok().flatten()
}

#[cfg(test)]
mod tests {
	use super::WebPreferences;

	fn defaults() -> WebPreferences {
		WebPreferences::observe(&ui::MessagingUi::default(), &egui::Context::default())
	}

	#[test]
	fn saved_fields_override_defaults_and_unknown_fields_are_ignored() {
		let defaults = defaults();
		let merged = WebPreferences::merged(
			&defaults,
			r#"{"show_hidden_channels":true,"language":"cs","from_a_newer_build":1}"#,
		)
		.unwrap();
		assert!(merged.show_hidden_channels);
		assert_eq!(merged.language.as_deref(), Some("cs"));
		assert_eq!(merged.keybinds, defaults.keybinds);
	}

	#[test]
	fn unreadable_or_invalid_values_change_nothing() {
		let defaults = defaults();
		for saved in [
			"not json",
			"[]",
			r#"{"show_hidden_channels":"yes"}"#,
			r#"{"language":"no spaces allowed"}"#,
			&format!(r#"{{"expanded_folders":{:?}}}"#, vec![1u64; 257]),
		] {
			assert_eq!(WebPreferences::merged(&defaults, saved), None, "{saved}");
		}
	}

	#[test]
	fn round_trip() {
		let mut value = defaults();
		value.hide_chat_server_tags = !value.hide_chat_server_tags;
		value.expanded_folders = vec![7, 9];
		value.theme = "dark".into();
		let json = serde_json::to_string(&value).unwrap();
		assert_eq!(WebPreferences::merged(&defaults(), &json), Some(value));
	}
}
