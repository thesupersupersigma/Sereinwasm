//! Bridge configuration: environment variables, mirrored by command-line flags.
use std::{net::SocketAddr, path::PathBuf};
use zeroize::Zeroizing;

pub struct Config {
	pub bind: SocketAddr,
	pub data_dir: PathBuf,
	/// The trunk build output served at `/`.
	pub dist: PathBuf,
	pub fake: bool,
	pub insecure_dev: bool,
	pub access: Option<Access>,
	/// Absent in fake mode. Never logged.
	pub token: Option<Zeroizing<String>>,
}

#[derive(Clone)]
pub struct Access {
	/// `<team>.cloudflareaccess.com`.
	pub team_domain: String,
	pub aud: String,
}

pub const USAGE: &str =
	"usage: bridge [--fake] [--insecure-dev] [--bind ADDR] [--data-dir DIR] [--dist DIR]
environment: DISCORD_TOKEN, CF_ACCESS_TEAM_DOMAIN, CF_ACCESS_AUD, SWASM_DATA_DIR (/data),
             SWASM_BIND (0.0.0.0:8080), SWASM_DIST (dist), SWASM_INSECURE_DEV, SWASM_FAKE";

fn flag(value: Option<String>) -> bool {
	value.is_some_and(|value| matches!(value.trim(), "1" | "true" | "yes" | "on"))
}

impl Config {
	/// Reads the configuration, refusing combinations that would expose the bridge.
	pub fn load(
		args: impl IntoIterator<Item = String>,
		env: impl Fn(&str) -> Option<String>,
	) -> Result<Self, String> {
		let mut fake = flag(env("SWASM_FAKE"));
		let mut insecure_dev = flag(env("SWASM_INSECURE_DEV"));
		let mut bind = env("SWASM_BIND").unwrap_or_else(|| "0.0.0.0:8080".into());
		let mut data_dir = env("SWASM_DATA_DIR").unwrap_or_else(|| "/data".into());
		let mut dist = env("SWASM_DIST").unwrap_or_else(|| "dist".into());
		let mut args = args.into_iter();
		while let Some(arg) = args.next() {
			let mut value =
				|name: &str| args.next().ok_or(format!("{name} needs a value\n{USAGE}"));
			match arg.as_str() {
				"--fake" => fake = true,
				"--insecure-dev" => insecure_dev = true,
				"--bind" => bind = value("--bind")?,
				"--data-dir" => data_dir = value("--data-dir")?,
				"--dist" => dist = value("--dist")?,
				"-h" | "--help" => return Err(USAGE.into()),
				other => return Err(format!("unknown argument {other}\n{USAGE}")),
			}
		}
		let mut bind: SocketAddr = bind
			.parse()
			.map_err(|_| format!("SWASM_BIND is not an address: {bind}"))?;
		let access = match (env("CF_ACCESS_TEAM_DOMAIN"), env("CF_ACCESS_AUD")) {
			(Some(team), Some(aud)) if !team.trim().is_empty() && !aud.trim().is_empty() => {
				let team = team
					.trim()
					.trim_start_matches("https://")
					.trim_end_matches('/');
				Some(Access {
					team_domain: team.to_owned(),
					aud: aud.trim().to_owned(),
				})
			}
			_ => None,
		};
		if insecure_dev {
			// Without authentication the bridge must never be reachable from another machine.
			bind.set_ip(std::net::Ipv4Addr::LOCALHOST.into());
		} else if access.is_none() {
			return Err(
				"CF_ACCESS_TEAM_DOMAIN and CF_ACCESS_AUD are required (or SWASM_INSECURE_DEV=1 for a \
				 local-only development run)"
					.into(),
			);
		}
		let token = if fake {
			None
		} else {
			let token = env("DISCORD_TOKEN")
				.map(Zeroizing::new)
				.filter(|token| !token.trim().is_empty())
				.ok_or("DISCORD_TOKEN is required (or --fake / SWASM_FAKE=1 for synthetic data)")?;
			Some(token)
		};
		Ok(Self {
			bind,
			data_dir: data_dir.into(),
			dist: dist.into(),
			fake,
			insecure_dev,
			access: if insecure_dev { None } else { access },
			token,
		})
	}
}

#[cfg(test)]
mod tests {
	use super::Config;
	use std::collections::HashMap;

	fn load(args: &[&str], env: &[(&str, &str)]) -> Result<Config, String> {
		let env: HashMap<String, String> = env
			.iter()
			.map(|(k, v)| ((*k).into(), (*v).into()))
			.collect();
		Config::load(args.iter().map(|arg| (*arg).to_owned()), |key| {
			env.get(key).cloned()
		})
	}

	#[test]
	fn refuses_to_start_without_access_unless_insecure_dev_on_loopback() {
		assert!(load(&["--fake"], &[]).is_err());
		let dev = load(
			&["--fake"],
			&[("SWASM_INSECURE_DEV", "1"), ("SWASM_BIND", "0.0.0.0:9000")],
		)
		.unwrap();
		assert!(dev.bind.ip().is_loopback() && dev.bind.port() == 9000);
		assert!(dev.access.is_none());
		let real = load(
			&[],
			&[
				("CF_ACCESS_TEAM_DOMAIN", "team.cloudflareaccess.com"),
				("CF_ACCESS_AUD", "aud"),
			],
		);
		assert!(real.is_err(), "a real session needs DISCORD_TOKEN");
		let real = load(
			&[],
			&[
				(
					"CF_ACCESS_TEAM_DOMAIN",
					"https://team.cloudflareaccess.com/",
				),
				("CF_ACCESS_AUD", "aud"),
				("DISCORD_TOKEN", "synthetic"),
			],
		)
		.unwrap();
		assert_eq!(
			real.access.unwrap().team_domain,
			"team.cloudflareaccess.com"
		);
		assert!(!real.bind.ip().is_loopback());
	}
}
