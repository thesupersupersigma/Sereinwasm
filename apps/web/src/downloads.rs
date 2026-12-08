//! Attachment and embedded-image downloads, desktop's `downloads.rs` for the browser.
//!
//! "Save" hands the browser a same-origin link to the bridge's `/download` route, which streams
//! the file with `Content-Disposition: attachment`, so the browser's own download manager saves
//! it (and shows progress). "Copy" puts the image on the clipboard as PNG (the only image type
//! every browser's clipboard accepts). The URL rules are desktop's: original CDN objects only.
#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
use client_core::State;
use model::Attachment;
#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
use std::{cell::RefCell, rc::Rc};
#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
use wasm_bindgen::{JsCast as _, JsValue};
#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
use wasm_bindgen_futures::JsFuture;

/// Desktop's edge for a saved embedded image (`downloads::DOWNLOAD_EDGE`).
#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
const DOWNLOAD_EDGE: u32 = 2048;
/// Largest attachment desktop saves (`downloads::MAX_BYTES`).
const MAX_BYTES: u64 = 500 * 1024 * 1024;

#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
type Notice = Rc<RefCell<Option<(ui::design::Level, &'static str)>>>;

#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
#[derive(Default)]
pub struct Downloads {
	notice: Notice,
}

#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
impl Downloads {
	pub fn update(&mut self, messaging: &mut ui::MessagingUi, state: &State, ctx: &egui::Context) {
		let live = state.user.is_some();
		let downloads = messaging.downloads();
		// The browser's download manager owns saves; nothing here stays active or cancellable.
		downloads.active = false;
		downloads.cancel_requested = false;
		downloads.dismiss_requested = false;
		let save = downloads.request.take();
		let copy = downloads.copy_request.take();
		let embed = downloads.embed_request.take();
		let mut failed = None;
		if let Some(attachment) = save.filter(|_| live) {
			match original_url(&attachment) {
				Some(url) if open_download(&url, &attachment.filename).is_ok() => {}
				_ => failed = Some("Download unavailable for this attachment"),
			}
		}
		if let Some(attachment) = copy.filter(|_| live) {
			match original_url(&attachment).filter(|_| attachment.is_image()) {
				Some(url) => self.copy_image(url, ctx),
				None => failed = Some("Only images can be copied in the browser"),
			}
		}
		if let Some((media, copy)) = embed.filter(|_| live) {
			let url = [media.proxy_url.as_deref(), media.url.as_deref()]
				.into_iter()
				.flatten()
				.find_map(|source| crate::images::media_urls::embed_url(source, DOWNLOAD_EDGE));
			match url {
				Some(url) if copy => self.copy_image(url, ctx),
				Some(url) if open_download(&url, "image.png").is_ok() => {}
				_ => failed = Some("Embedded image download unavailable"),
			}
		}
		if let Some(text) = failed {
			messaging.toasts.push(ui::design::Level::Error, text);
		}
		if let Some((level, text)) = self.notice.borrow_mut().take() {
			messaging.toasts.push(level, text);
		}
	}

	fn copy_image(&self, url: String, ctx: &egui::Context) {
		let notice = self.notice.clone();
		let ctx = ctx.clone();
		let result = (|| -> Result<js_sys::Promise, JsValue> {
			let window = web_sys::window().ok_or("no window")?;
			// The clipboard item is created now, inside the click's user activation; its PNG
			// arrives when the bridge has fetched and the browser converted it.
			let png = wasm_bindgen_futures::future_to_promise(async move {
				png_of(&url).await.map(JsValue::from)
			});
			let record = js_sys::Object::new();
			js_sys::Reflect::set(&record, &"image/png".into(), &png)?;
			let item = web_sys::ClipboardItem::new_with_record_from_str_to_blob_promise(&record)?;
			Ok(window
				.navigator()
				.clipboard()
				.write(&js_sys::Array::of1(&item)))
		})();
		wasm_bindgen_futures::spawn_local(async move {
			let copied = match result {
				Ok(promise) => JsFuture::from(promise).await.is_ok(),
				Err(_) => false,
			};
			*notice.borrow_mut() = Some(if copied {
				(ui::design::Level::Success, "Image copied")
			} else {
				(ui::design::Level::Error, "Could not copy the image")
			});
			ctx.request_repaint();
		});
	}
}

/// Desktop's `downloads::original_url`: the signed original CDN object of a valid attachment,
/// never a resized proxy rendition.
pub fn original_url(attachment: &Attachment) -> Option<String> {
	if !model::valid_attachments(std::slice::from_ref(attachment))
		|| attachment.size == 0
		|| attachment.size > MAX_BYTES
	{
		return None;
	}
	let mut url = url::Url::parse(attachment.media.url.as_deref()?).ok()?;
	if url.host_str() == Some("media.discordapp.net") {
		url.set_host(Some("cdn.discordapp.com")).ok()?;
	}
	let path: Vec<_> = url.path_segments()?.collect();
	let (channel, id, filename) = match path.as_slice() {
		["attachments", channel, id, filename] => (channel, id, filename),
		["attachments", channel, message, id, filename] if message.parse::<model::Id>().is_ok() => {
			(channel, id, filename)
		}
		_ => return None,
	};
	(url.scheme() == "https"
		&& url.host_str() == Some("cdn.discordapp.com")
		&& url.port_or_known_default() == Some(443)
		&& url.username().is_empty()
		&& url.password().is_none()
		&& url.fragment().is_none()
		&& channel.parse::<model::Id>().is_ok()
		&& *id == attachment.id.to_string()
		&& !filename.is_empty()
		&& !filename.contains('\\')
		&& !["%2f", "%5c"]
			.iter()
			.any(|escape| filename.to_ascii_lowercase().contains(escape))
		&& url.query_pairs().all(|(name, value)| match name.as_ref() {
			"ex" | "is" | "hm" => true,
			"backend" => matches!(value.as_ref(), "b2" | "b3"),
			_ => false,
		}))
	.then(|| url.to_string())
}

#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
/// Clicks a detached `<a download>` pointing at the bridge's `/download` route.
fn open_download(url: &str, name: &str) -> Result<(), JsValue> {
	let document = web_sys::window()
		.and_then(|window| window.document())
		.ok_or("no document")?;
	let link: web_sys::HtmlAnchorElement = document.create_element("a")?.dyn_into()?;
	link.set_href(&format!(
		"/download?url={}&name={}",
		js_sys::encode_uri_component(url),
		js_sys::encode_uri_component(name)
	));
	link.set_download(name);
	link.click();
	Ok(())
}

#[cfg(all(target_arch = "wasm32", not(feature = "demo")))]
/// The image at `url` (through the bridge's `/media` route) as a PNG blob.
async fn png_of(url: &str) -> Result<web_sys::Blob, JsValue> {
	let window = web_sys::window().ok_or("no window")?;
	let response: web_sys::Response = JsFuture::from(window.fetch_with_str(&format!(
		"/media?url={}",
		js_sys::encode_uri_component(url)
	)))
	.await?
	.dyn_into()?;
	if !response.ok() {
		return Err("not available".into());
	}
	let blob: web_sys::Blob = JsFuture::from(response.blob()?).await?.dyn_into()?;
	if blob.type_() == "image/png" {
		return Ok(blob);
	}
	let bitmap: web_sys::ImageBitmap =
		JsFuture::from(window.create_image_bitmap_with_blob(&blob)?)
			.await?
			.dyn_into()?;
	let canvas = web_sys::OffscreenCanvas::new(bitmap.width(), bitmap.height())?;
	let context: web_sys::OffscreenCanvasRenderingContext2d = canvas
		.get_context("2d")?
		.ok_or("no 2d context")?
		.dyn_into()?;
	context.draw_image_with_image_bitmap(&bitmap, 0.0, 0.0)?;
	JsFuture::from(canvas.convert_to_blob()?).await?.dyn_into()
}

#[cfg(test)]
mod tests {
	use super::original_url;

	fn attachment(url: &str) -> model::Attachment {
		model::Attachment {
			id: model::Id(42),
			filename: "notes.txt".into(),
			description: None,
			content_type: None,
			size: 3,
			media: model::EmbedMedia {
				url: Some(url.into()),
				..Default::default()
			},
			spoiler: false,
			duration_ms: None,
			waveform: Vec::new(),
		}
	}

	#[test]
	fn only_original_cdn_objects_download() {
		assert_eq!(
			original_url(&attachment(
				"https://media.discordapp.net/attachments/21/42/notes.txt?ex=1&is=2&hm=3"
			))
			.as_deref(),
			Some("https://cdn.discordapp.com/attachments/21/42/notes.txt?ex=1&is=2&hm=3")
		);
		for refused in [
			"https://cdn.discordapp.com/attachments/21/43/notes.txt",
			"https://example.com/attachments/21/42/notes.txt",
			"https://cdn.discordapp.com/attachments/21/42/notes.txt?width=64",
			"http://cdn.discordapp.com/attachments/21/42/notes.txt",
		] {
			assert_eq!(original_url(&attachment(refused)), None, "{refused}");
		}
	}
}
