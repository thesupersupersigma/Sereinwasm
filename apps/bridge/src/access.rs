//! Cloudflare Access JWT verification (defense in depth behind the Access application).
//!
//! Every request except `/healthz` must carry `Cf-Access-Jwt-Assertion`, signed by one of the
//! team's keys (`https://<team>/cdn-cgi/access/certs`), for our application's audience tag.
use jsonwebtoken::{Algorithm, DecodingKey, Validation, jwk::JwkSet};
use std::{
	collections::HashMap,
	future::Future,
	pin::Pin,
	sync::{Arc, Mutex},
	time::{Duration, Instant},
};

pub const HEADER: &str = "cf-access-jwt-assertion";
/// Unknown key ids refresh the key set at most this often, so forged `kid`s cannot hammer it.
const REFRESH_INTERVAL: Duration = Duration::from_secs(30);
const MAX_TOKEN_BYTES: usize = 16 * 1024;
const MAX_KEYS: usize = 32;

pub type Fetch =
	Arc<dyn Fn() -> Pin<Box<dyn Future<Output = Result<String, String>> + Send>> + Send + Sync>;

pub struct Verifier {
	issuer: String,
	aud: String,
	fetch: Fetch,
	keys: Mutex<Keys>,
}

#[derive(Default)]
struct Keys {
	by_id: HashMap<String, DecodingKey>,
	refreshed: Option<Instant>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Rejection {
	Missing,
	Malformed,
	UnknownKey,
	Invalid,
	KeysUnavailable,
}

impl Verifier {
	pub fn new(team_domain: &str, aud: &str, fetch: Fetch) -> Self {
		Self {
			issuer: format!("https://{team_domain}"),
			aud: aud.to_owned(),
			fetch,
			keys: Mutex::default(),
		}
	}

	/// Fetches the team's signing keys over HTTPS.
	pub fn http_fetch(team_domain: &str) -> Fetch {
		let url = format!("https://{team_domain}/cdn-cgi/access/certs");
		Arc::new(move || {
			let url = url.clone();
			Box::pin(async move {
				let client = wreq::Client::builder()
					.timeout(Duration::from_secs(10))
					.build()
					.map_err(|_| "client".to_owned())?;
				let response = client
					.get(&url)
					.send()
					.await
					.map_err(|_| "request failed".to_owned())?;
				if !response.status().is_success() {
					return Err(format!("status {}", response.status().as_u16()));
				}
				let bytes = response.bytes().await.map_err(|_| "body".to_owned())?;
				if bytes.len() > 256 * 1024 {
					return Err("key set too large".into());
				}
				String::from_utf8(bytes.to_vec()).map_err(|_| "not utf-8".into())
			})
		})
	}

	async fn refresh(&self) -> Result<(), Rejection> {
		let text = (self.fetch)()
			.await
			.map_err(|_| Rejection::KeysUnavailable)?;
		let set: JwkSet = serde_json::from_str(&text).map_err(|_| Rejection::KeysUnavailable)?;
		let mut by_id = HashMap::new();
		for jwk in set.keys.iter().take(MAX_KEYS) {
			if let (Some(kid), Ok(key)) = (&jwk.common.key_id, DecodingKey::from_jwk(jwk)) {
				by_id.insert(kid.clone(), key);
			}
		}
		let mut keys = self
			.keys
			.lock()
			.unwrap_or_else(|poison| poison.into_inner());
		keys.by_id = by_id;
		keys.refreshed = Some(Instant::now());
		Ok(())
	}

	fn key(&self, kid: &str) -> Option<DecodingKey> {
		self.keys
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.by_id
			.get(kid)
			.cloned()
	}

	fn may_refresh(&self) -> bool {
		self.keys
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.refreshed
			.is_none_or(|at| at.elapsed() >= REFRESH_INTERVAL)
	}

	/// Accepts a token signed by a current team key, for our audience and issuer, not expired.
	pub async fn verify(&self, token: Option<&str>) -> Result<(), Rejection> {
		let token = token.ok_or(Rejection::Missing)?;
		if token.len() > MAX_TOKEN_BYTES {
			return Err(Rejection::Malformed);
		}
		let header = jsonwebtoken::decode_header(token).map_err(|_| Rejection::Malformed)?;
		if header.alg != Algorithm::RS256 {
			return Err(Rejection::Invalid);
		}
		let kid = header.kid.ok_or(Rejection::Malformed)?;
		let key = match self.key(&kid) {
			Some(key) => key,
			None if self.may_refresh() => {
				self.refresh().await?;
				self.key(&kid).ok_or(Rejection::UnknownKey)?
			}
			None => return Err(Rejection::UnknownKey),
		};
		let mut validation = Validation::new(Algorithm::RS256);
		validation.set_audience(&[&self.aud]);
		validation.set_issuer(&[&self.issuer]);
		validation.set_required_spec_claims(&["exp", "aud", "iss"]);
		validation.leeway = 30;
		jsonwebtoken::decode::<serde_json::Value>(token, &key, &validation)
			.map(|_| ())
			.map_err(|_| Rejection::Invalid)
	}
}

#[cfg(test)]
mod tests {
	use super::{Fetch, Rejection, Verifier};
	use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
	use jsonwebtoken::{Algorithm, EncodingKey, Header};
	use rsa::{RsaPrivateKey, pkcs1::EncodeRsaPrivateKey, traits::PublicKeyParts};
	use std::sync::{
		Arc, Mutex,
		atomic::{AtomicUsize, Ordering},
	};

	const TEAM: &str = "team.cloudflareaccess.com";
	const AUD: &str = "synthetic-aud-tag";

	struct Key {
		kid: &'static str,
		private: RsaPrivateKey,
	}
	impl Key {
		fn new(kid: &'static str) -> Self {
			let private = RsaPrivateKey::new(&mut rsa::rand_core::OsRng, 2048).unwrap();
			Self { kid, private }
		}
		fn jwk(&self) -> serde_json::Value {
			let public = self.private.to_public_key();
			serde_json::json!({
				"kid": self.kid, "kty": "RSA", "alg": "RS256", "use": "sig",
				"n": URL_SAFE_NO_PAD.encode(public.n().to_bytes_be()),
				"e": URL_SAFE_NO_PAD.encode(public.e().to_bytes_be()),
			})
		}
		fn sign(&self, claims: serde_json::Value) -> String {
			let mut header = Header::new(Algorithm::RS256);
			header.kid = Some(self.kid.into());
			let der = self.private.to_pkcs1_der().unwrap();
			jsonwebtoken::encode(&header, &claims, &EncodingKey::from_rsa_der(der.as_bytes()))
				.unwrap()
		}
	}

	fn claims(aud: &str, iss: &str, exp_offset: i64) -> serde_json::Value {
		let now = std::time::SystemTime::now()
			.duration_since(std::time::UNIX_EPOCH)
			.unwrap()
			.as_secs() as i64;
		serde_json::json!({ "aud": [aud], "iss": iss, "exp": now + exp_offset, "iat": now, "email": "owner@example.invalid" })
	}

	/// A key set the test can rotate, counting fetches.
	fn source(
		keys: Vec<serde_json::Value>,
	) -> (Fetch, Arc<Mutex<Vec<serde_json::Value>>>, Arc<AtomicUsize>) {
		let keys = Arc::new(Mutex::new(keys));
		let fetches = Arc::new(AtomicUsize::new(0));
		let (current, count) = (keys.clone(), fetches.clone());
		let fetch: Fetch = Arc::new(move || {
			count.fetch_add(1, Ordering::SeqCst);
			let body = serde_json::json!({ "keys": *current.lock().unwrap() }).to_string();
			Box::pin(async move { Ok(body) })
		});
		(fetch, keys, fetches)
	}

	#[tokio::test]
	async fn verifies_cloudflare_access_tokens() {
		let (first, second) = (Key::new("first"), Key::new("second"));
		let (fetch, keys, fetches) = source(vec![first.jwk()]);
		let verifier = Verifier::new(TEAM, AUD, fetch);
		let issuer = format!("https://{TEAM}");

		let good = first.sign(claims(AUD, &issuer, 300));
		assert_eq!(verifier.verify(Some(&good)).await, Ok(()));
		assert_eq!(verifier.verify(Some(&good)).await, Ok(()));
		assert_eq!(fetches.load(Ordering::SeqCst), 1, "keys are cached");

		assert_eq!(verifier.verify(None).await, Err(Rejection::Missing));
		assert_eq!(
			verifier.verify(Some("not.a.jwt")).await,
			Err(Rejection::Malformed)
		);
		for bad in [
			claims("another-app", &issuer, 300),
			claims(AUD, "https://other.cloudflareaccess.com", 300),
			claims(AUD, &issuer, -600),
		] {
			assert_eq!(
				verifier.verify(Some(&first.sign(bad))).await,
				Err(Rejection::Invalid)
			);
		}
		let mut tampered = good.clone();
		tampered.replace_range(tampered.len() - 6.., "AAAAAA");
		assert_eq!(
			verifier.verify(Some(&tampered)).await,
			Err(Rejection::Invalid)
		);
		let hmac = jsonwebtoken::encode(
			&Header {
				kid: Some("first".into()),
				..Header::new(Algorithm::HS256)
			},
			&claims(AUD, &issuer, 300),
			&EncodingKey::from_secret(b"guess"),
		)
		.unwrap();
		assert_eq!(verifier.verify(Some(&hmac)).await, Err(Rejection::Invalid));

		// Cloudflare rotates its keys: an unknown kid refreshes the set once.
		*keys.lock().unwrap() = vec![first.jwk(), second.jwk()];
		let rotated = second.sign(claims(AUD, &issuer, 300));
		// The first fetch was moments ago, so a forged kid cannot force another one yet.
		assert_eq!(
			verifier.verify(Some(&rotated)).await,
			Err(Rejection::UnknownKey)
		);
		assert_eq!(fetches.load(Ordering::SeqCst), 1);
		verifier.keys.lock().unwrap().refreshed = None;
		assert_eq!(verifier.verify(Some(&rotated)).await, Ok(()));
		assert_eq!(fetches.load(Ordering::SeqCst), 2);
	}
}
