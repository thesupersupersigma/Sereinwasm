//! Frames of animated GIF, WebP and APNG pictures for `ui`'s animation player, the browser's
//! counterpart of desktop's `avatars::decode_animation_with_cancel` (which needs threads and
//! native clocks). Same `image` crate and formats; frames are scaled to the key's edge and
//! bounded in count and memory. `None` for stills, so the caller keeps its single picture.
use std::{io::Cursor, sync::Arc, time::Duration};

/// Desktop's frame cap.
const MAX_FRAMES: usize = 600;
/// Pixel memory for one animation.
const MAX_BYTES: usize = 48 * 1024 * 1024;
/// Largest source picture decoded at all, per side.
const MAX_SOURCE_EDGE: u32 = 4096;

/// Frames one at a time, so the browser caller can yield between them.
pub struct Frames<'a> {
	frames: image::Frames<'a>,
	fit: u32,
	bytes: usize,
	count: usize,
}

pub fn frames(bytes: &[u8], fit: u32) -> Option<Frames<'_>> {
	use image::{AnimationDecoder as _, ImageDecoder as _};
	let cursor = Cursor::new(bytes);
	let frames = match image::guess_format(bytes).ok()? {
		image::ImageFormat::Gif => {
			let decoder = image::codecs::gif::GifDecoder::new(cursor).ok()?;
			bounded(decoder.dimensions())?;
			decoder.into_frames()
		}
		image::ImageFormat::WebP => {
			let decoder = image::codecs::webp::WebPDecoder::new(cursor).ok()?;
			if !decoder.has_animation() {
				return None;
			}
			bounded(decoder.dimensions())?;
			decoder.into_frames()
		}
		image::ImageFormat::Png => {
			let decoder = image::codecs::png::PngDecoder::new(cursor).ok()?;
			if !decoder.is_apng().ok()? {
				return None;
			}
			bounded(decoder.dimensions())?;
			decoder.apng().ok()?.into_frames()
		}
		_ => return None,
	};
	Some(Frames {
		frames,
		fit: fit.max(1),
		bytes: 0,
		count: 0,
	})
}

fn bounded((width, height): (u32, u32)) -> Option<()> {
	(width > 0 && height > 0 && width <= MAX_SOURCE_EDGE && height <= MAX_SOURCE_EDGE).then_some(())
}

impl Frames<'_> {
	/// The next frame scaled to fit, or `None` at the end, on a damaged frame or over budget.
	pub fn next_frame(&mut self) -> Option<(Duration, Arc<egui::ColorImage>)> {
		if self.count == MAX_FRAMES {
			return None;
		}
		let frame = self.frames.next()?.ok()?;
		let (numerator, denominator) = frame.delay().numer_denom_ms();
		let delay = delay(f64::from(numerator) / f64::from(denominator.max(1)) / 1000.0);
		let mut buffer = frame.into_buffer();
		if buffer.width() > self.fit || buffer.height() > self.fit {
			let scale = f64::from(self.fit) / f64::from(buffer.width().max(buffer.height()));
			let width = ((f64::from(buffer.width()) * scale).round() as u32).max(1);
			let height = ((f64::from(buffer.height()) * scale).round() as u32).max(1);
			buffer = image::imageops::thumbnail(&buffer, width, height);
		}
		self.bytes += buffer.as_raw().len();
		if self.bytes > MAX_BYTES {
			return None;
		}
		self.count += 1;
		let size = [buffer.width() as usize, buffer.height() as usize];
		Some((
			delay,
			Arc::new(egui::ColorImage::from_rgba_unmultiplied(size, buffer.as_raw())),
		))
	}
}

/// Desktop's `frame_delay`: 20 ms to 10 s, 50 ms for nonsense.
fn delay(seconds: f64) -> Duration {
	let millis = if seconds.is_finite() {
		(seconds * 1000.0).round() as u64
	} else {
		50
	};
	Duration::from_millis(millis.clamp(20, 10_000))
}

#[cfg(test)]
mod tests {
	use super::*;

	fn gif(frames: u32, edge: u32) -> Vec<u8> {
		let mut bytes = Vec::new();
		{
			let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
			for index in 0..frames {
				let pixels = image::RgbaImage::from_pixel(edge, edge, image::Rgba([index as u8 * 40, 0, 0, 255]));
				let frame = image::Frame::from_parts(pixels, 0, 0, image::Delay::from_numer_denom_ms(70, 1));
				encoder.encode_frame(frame).unwrap();
			}
		}
		bytes
	}

	#[test]
	fn animated_gif_frames_are_scaled_and_timed() {
		let bytes = gif(3, 64);
		let mut frames = frames(&bytes, 32).expect("an animation");
		let all: Vec<_> = std::iter::from_fn(|| frames.next_frame()).collect();
		assert_eq!(all.len(), 3);
		assert_eq!(all[0].1.size(), [32, 32]);
		assert_eq!(all[1].0, Duration::from_millis(70));
	}

	#[test]
	fn stills_and_garbage_are_not_animations() {
		let mut png = Vec::new();
		image::RgbaImage::new(4, 4)
			.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
			.unwrap();
		assert!(frames(&png, 32).is_none());
		assert!(frames(b"not a picture", 32).is_none());
	}

	#[test]
	fn delays_are_clamped_like_desktop() {
		assert_eq!(delay(0.0), Duration::from_millis(20));
		assert_eq!(delay(f64::NAN), Duration::from_millis(50));
		assert_eq!(delay(99.0), Duration::from_secs(10));
	}
}
