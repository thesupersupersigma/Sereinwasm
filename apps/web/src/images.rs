//! Pictures for the interface: avatars, icons, emoji, attachments and embeds.
//!
//! `ui` asks for images by key, exactly as on desktop. Keys become Discord URLs through desktop's
//! own `media_urls.rs` (compiled in here), the bridge fetches them (`/media?url=`), and the
//! browser decodes them (PNG, JPEG, WebP, GIF's first frame, AVIF, SVG), scaled to the same edge
//! the desktop decoder uses. Bundled emoji SVGs never leave the page. Animation is not decoded
//! yet: animated keys settle on their first frame, like desktop when animation is unavailable.
use std::{
	cell::{Cell, RefCell},
	collections::{HashMap, VecDeque},
	rc::Rc,
};
use wasm_bindgen::{JsCast as _, JsValue};
use wasm_bindgen_futures::JsFuture;

#[path = "../../desktop/src/media_urls.rs"]
#[allow(
	dead_code,
	reason = "shared with desktop; the web app uses the resolver only"
)]
pub(crate) mod media_urls;

/// Fetches in flight at once; the bridge allows 16 across all tabs.
const PARALLEL: usize = 8;
/// Results handed to `ui` per frame, so a burst of decodes does not stall input.
const PER_FRAME: usize = 32;
/// Largest picture body accepted from the bridge (its own cap is the same).
const MAX_BYTES: f64 = 32.0 * 1024.0 * 1024.0;

type Done = (String, u64, Option<egui::ColorImage>, Option<ui::GifFrames>);

pub struct Images {
	queue: VecDeque<String>,
	/// Key → id of the fetch whose result is still wanted.
	inflight: HashMap<String, u64>,
	next_id: u64,
	running: Rc<Cell<usize>>,
	done: Rc<RefCell<VecDeque<Done>>>,
	media_path: String,
	ctx: egui::Context,
}

impl Images {
	pub fn new(ctx: &egui::Context) -> Self {
		Self {
			queue: VecDeque::new(),
			inflight: HashMap::new(),
			next_id: 1,
			running: Rc::default(),
			done: Rc::default(),
			media_path: "/media".into(),
			ctx: ctx.clone(),
		}
	}

	/// Takes the interface's requests and cancellations, starts fetches, hands back results.
	pub fn update(&mut self, messaging: &mut ui::MessagingUi) {
		for key in messaging.take_avatar_requests() {
			if self.inflight.contains_key(&key) || self.queue.contains(&key) {
				continue;
			}
			if ui::emoji::bundled_svg(&key).is_none() && media_urls::job_urls(&key).is_none() {
				// Not something the web app can fetch (e.g. application icons): fallback art.
				messaging.accept_avatar(&self.ctx, key, None);
				continue;
			}
			self.queue.push_back(key);
		}
		for key in messaging.take_cancelled_avatar_requests() {
			if let Some(index) = self.queue.iter().position(|queued| *queued == key) {
				self.queue.remove(index);
				messaging.cancel_avatar_request(&key);
			} else if self.inflight.remove(&key).is_some() {
				// The fetch runs to completion; its result is dropped below.
				messaging.cancel_avatar_request(&key);
			}
		}
		while self.running.get() < PARALLEL
			&& let Some(key) = self.queue.pop_front()
		{
			let animate = messaging.wants_avatar_animation(&key);
			self.start(key, animate);
		}
		for _ in 0..PER_FRAME {
			let Some((key, id, image, frames)) = self.done.borrow_mut().pop_front() else {
				break;
			};
			if self.inflight.get(&key) != Some(&id) {
				continue;
			}
			self.inflight.remove(&key);
			messaging.accept_avatar(&self.ctx, key.clone(), image);
			match frames {
				Some(frames) => messaging.accept_gif_animation(key, frames),
				// Settled without frames, as desktop reports a still-only result.
				None => messaging.defer_avatar_animation(key),
			}
		}
		if !self.done.borrow().is_empty() {
			self.ctx.request_repaint();
		}
	}

	fn start(&mut self, key: String, animate: bool) {
		let id = self.next_id;
		self.next_id += 1;
		self.inflight.insert(key.clone(), id);
		self.running.set(self.running.get() + 1);
		let (running, done, ctx) = (self.running.clone(), self.done.clone(), self.ctx.clone());
		let media_path = self.media_path.clone();
		wasm_bindgen_futures::spawn_local(async move {
			let (image, frames) = load(&key, &media_path, animate)
				.await
				.unwrap_or((None, None));
			running.set(running.get() - 1);
			done.borrow_mut().push_back((key, id, image, frames));
			ctx.request_repaint();
		});
	}
}

type Loaded = (Option<egui::ColorImage>, Option<ui::GifFrames>);

async fn load(key: &str, media_path: &str, animate: bool) -> Result<Loaded, JsValue> {
	if let Some((source, edge)) = ui::emoji::bundled_svg(key) {
		let Some(svg) = ui::emoji::decode_bundled_svg(source) else {
			return Ok((None, None));
		};
		return Ok((decode(blob(&svg, "image/svg+xml")?, edge, true).await?, None));
	}
	let Some(urls) = media_urls::job_urls(key) else {
		return Ok((None, None));
	};
	let fit = fit_edge(key);
	for url in std::iter::once(urls.primary).chain(urls.fallback) {
		if let Some(body) = fetch(media_path, &url).await? {
			let frames = if animate {
				animation_frames(&body, fit).await
			} else {
				None
			};
			return Ok((decode(body, fit, false).await?, frames));
		}
	}
	Ok((None, None))
}

/// The picture's animation frames, decoded a few at a time between browser tasks so a long
/// animation never freezes the page.
async fn animation_frames(body: &web_sys::Blob, fit: u32) -> Option<ui::GifFrames> {
	let buffer = JsFuture::from(body.array_buffer()).await.ok()?;
	let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
	let mut frames = crate::animation::frames(&bytes, fit)?;
	let mut out = Vec::new();
	while let Some(frame) = frames.next_frame() {
		out.push(frame);
		if out.len() % 4 == 0 {
			yield_now().await;
		}
	}
	(out.len() > 1).then_some(out)
}

async fn yield_now() {
	let promise = js_sys::Promise::new(&mut |resolve, _| {
		if let Some(window) = web_sys::window() {
			let _ = window.set_timeout_with_callback(&resolve);
		}
	});
	let _ = JsFuture::from(promise).await;
}

/// The bridge's answer for one URL, or `None` when it has nothing (refused, missing, too big).
async fn fetch(media_path: &str, url: &str) -> Result<Option<web_sys::Blob>, JsValue> {
	let window = web_sys::window().ok_or("no window")?;
	let query = js_sys::encode_uri_component(url);
	let response: web_sys::Response =
		JsFuture::from(window.fetch_with_str(&format!("{media_path}?url={query}")))
			.await?
			.dyn_into()?;
	if !response.ok() {
		return Ok(None);
	}
	let blob: web_sys::Blob = JsFuture::from(response.blob()?).await?.dyn_into()?;
	Ok((blob.size() <= MAX_BYTES).then_some(blob))
}

fn blob(bytes: &[u8], kind: &str) -> Result<web_sys::Blob, JsValue> {
	let parts = js_sys::Array::of1(&js_sys::Uint8Array::from(bytes));
	let options = web_sys::BlobPropertyBag::new();
	options.set_type(kind);
	web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &options)
}

/// Decodes with the browser's own image decoder (an `<img>`, so SVG works too) and reads the
/// pixels back at most `fit` pixels on the longest side. `square` stretches to `fit`×`fit`.
pub(crate) async fn decode(
	blob: web_sys::Blob,
	fit: u32,
	square: bool,
) -> Result<Option<egui::ColorImage>, JsValue> {
	let url = web_sys::Url::create_object_url_with_blob(&blob)?;
	let image = web_sys::HtmlImageElement::new()?;
	image.set_src(&url);
	let decoded = JsFuture::from(image.decode()).await;
	let _ = web_sys::Url::revoke_object_url(&url);
	if decoded.is_err() {
		// Clips, Lottie JSON and anything else the browser cannot show as a picture.
		return Ok(None);
	}
	let (width, height) = (image.natural_width(), image.natural_height());
	let (width, height) = if square || width == 0 || height == 0 {
		(fit, fit)
	} else {
		let scale = (fit as f64 / width.max(height) as f64).min(1.0);
		(
			((width as f64 * scale).round() as u32).max(1),
			((height as f64 * scale).round() as u32).max(1),
		)
	};
	let canvas = web_sys::OffscreenCanvas::new(width, height)?;
	let context: web_sys::OffscreenCanvasRenderingContext2d = canvas
		.get_context("2d")?
		.ok_or("no 2d context")?
		.dyn_into()?;
	context.set_image_smoothing_enabled(true);
	context.draw_image_with_html_image_element_and_dw_and_dh(
		&image,
		0.0,
		0.0,
		width as f64,
		height as f64,
	)?;
	let pixels = context.get_image_data(0.0, 0.0, width as f64, height as f64)?;
	Ok(Some(egui::ColorImage::from_rgba_unmultiplied(
		[width as usize, height as usize],
		&pixels.data(),
	)))
}

/// The longest edge desktop's decoder keeps for a key (`avatars.rs`: `budget`/`decode_edge`).
fn fit_edge(key: &str) -> u32 {
	use media_urls::Cosmetic;
	if let Some(cosmetic) = Cosmetic::parse(key) {
		return match cosmetic {
			Cosmetic::Decoration { .. } => 256,
			Cosmetic::Nameplate | Cosmetic::AnimatedNameplate => ui::EMBED_EDGE,
			Cosmetic::Effect | Cosmetic::EffectStill => ui::EFFECT_EDGE,
			Cosmetic::FrameLayer => ui::FRAME_EDGE,
		};
	}
	if key.starts_with("badge-art:") {
		return 256;
	}
	if let Some(rendition) = ui::Rendition::parse(key) {
		return rendition.size.longest();
	}
	if (key.starts_with("anim:") && !key.starts_with("anim:emoji-"))
		|| key.starts_with("embed:")
		|| key.starts_with("gif:")
		|| key.starts_with("spotify-")
		|| key.starts_with("banner-")
		|| key.starts_with("member-banner-")
	{
		ui::EMBED_EDGE
	} else {
		128
	}
}
