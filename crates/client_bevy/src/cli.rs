// SPDX-License-Identifier: MPL-2.0
//! Command-line configuration for `--solo`, `--host`, and `--join` client modes.

use std::env;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use net_protocol::{DEFAULT_PORT, DesyncLogRole};

/// Parsed client startup configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LaunchMode {
    MainMenu,
    Solo,
    Host {
        bind_addr: SocketAddr,
        name: String,
    },
    Join {
        server_addr: SocketAddr,
        name: String,
        client_id: u64,
    },
}

/// Complete parsed `client_bevy` CLI arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientCli {
    pub mode: LaunchMode,
    pub planet_path: Option<PathBuf>,
    pub load_path: Option<PathBuf>,
    pub debug_jsonl: Option<PathBuf>,
}

impl ClientCli {
    pub fn log_role(&self) -> DesyncLogRole {
        match self.mode {
            LaunchMode::MainMenu | LaunchMode::Solo | LaunchMode::Host { .. } => {
                DesyncLogRole::Host
            }
            LaunchMode::Join { .. } => DesyncLogRole::Client,
        }
    }

    pub fn window_title(&self) -> String {
        let save_suffix = self
            .load_path
            .as_ref()
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str())
            .map(|stem| format!(" ({stem})"))
            .unwrap_or_default();
        match &self.mode {
            LaunchMode::MainMenu => "Chokeprice".to_owned(),
            LaunchMode::Solo => format!("Chokeprice — Mars Prototype [SOLO{save_suffix}]"),
            LaunchMode::Host { bind_addr, name } => format!(
                "Chokeprice — {name} [HOST :{}{} ]",
                bind_addr.port(),
                save_suffix
            )
            .replace(" ]", "]"),
            LaunchMode::Join {
                server_addr, name, ..
            } => format!("Chokeprice — {name} [JOIN {server_addr}]"),
        }
    }
}

pub enum ParseCliOutcome {
    Run(ClientCli),
    Help,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RawMode {
    Unset,
    Solo,
    Host,
    Join,
}

/// Parse `std::env::args()` for `client_bevy`.
pub fn parse_env_args() -> Result<ParseCliOutcome, String> {
    parse_args_from(env::args().skip(1))
}

/// Parse an arbitrary iterator of CLI arguments (used by unit tests and `main`).
pub fn parse_args_from<I, S>(iter: I) -> Result<ParseCliOutcome, String>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut raw_mode = RawMode::Unset;
    let mut bind_ip: IpAddr = IpAddr::V4(Ipv4Addr::UNSPECIFIED);
    let mut port: u16 = DEFAULT_PORT;
    let mut join_addr_raw: Option<String> = None;
    let mut name: Option<String> = None;
    let mut client_id: Option<u64> = None;
    let mut planet_path: Option<PathBuf> = None;
    let mut load_path: Option<PathBuf> = None;
    let mut debug_jsonl: Option<PathBuf> = None;

    let mut args = iter.into_iter().map(Into::into);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => return Ok(ParseCliOutcome::Help),
            "--solo" => {
                if raw_mode != RawMode::Unset && raw_mode != RawMode::Solo {
                    return Err("cannot combine --solo with --host or --join".to_owned());
                }
                raw_mode = RawMode::Solo;
            }
            "--host" => {
                if raw_mode != RawMode::Unset && raw_mode != RawMode::Host {
                    return Err("cannot combine --host with --solo or --join".to_owned());
                }
                raw_mode = RawMode::Host;
            }
            "--join" => {
                if raw_mode != RawMode::Unset && raw_mode != RawMode::Join {
                    return Err("cannot combine --join with --solo or --host".to_owned());
                }
                let raw = args
                    .next()
                    .ok_or_else(|| "--join requires <ip:port> (e.g. 127.0.0.1:5000)".to_owned())?;
                raw_mode = RawMode::Join;
                join_addr_raw = Some(raw);
            }
            "--port" => {
                let raw = args
                    .next()
                    .ok_or_else(|| "--port requires a port number".to_owned())?;
                port = raw
                    .parse::<u16>()
                    .map_err(|err| format!("invalid --port '{raw}': {err}"))?;
            }
            "--bind" => {
                let raw = args
                    .next()
                    .ok_or_else(|| "--bind requires an IP address".to_owned())?;
                bind_ip = raw
                    .parse::<IpAddr>()
                    .map_err(|err| format!("invalid --bind '{raw}': {err}"))?;
            }
            "--name" => {
                let raw = args
                    .next()
                    .ok_or_else(|| "--name requires a player display name".to_owned())?;
                name = Some(raw);
            }
            "--client-id" => {
                let raw = args
                    .next()
                    .ok_or_else(|| "--client-id requires a u64 identifier".to_owned())?;
                client_id = Some(
                    raw.parse::<u64>()
                        .map_err(|err| format!("invalid --client-id '{raw}': {err}"))?,
                );
            }
            "--planet" => {
                let raw = args
                    .next()
                    .ok_or_else(|| "--planet requires a path to a .ron profile".to_owned())?;
                planet_path = Some(PathBuf::from(raw));
            }
            "--load" => {
                let raw = args
                    .next()
                    .ok_or_else(|| "--load requires a path to a .cpsave file".to_owned())?;
                load_path = Some(PathBuf::from(raw));
            }
            "--debug-jsonl" => {
                let raw = args
                    .next()
                    .ok_or_else(|| "--debug-jsonl requires a file path".to_owned())?;
                debug_jsonl = Some(PathBuf::from(raw));
            }
            other => {
                return Err(format!("unknown argument '{other}' (try --help)"));
            }
        }
    }

    if load_path.is_some() && planet_path.is_some() {
        return Err("cannot combine --load with --planet".to_owned());
    }
    if load_path.is_some() && raw_mode == RawMode::Join {
        return Err("cannot combine --load with --join".to_owned());
    }

    let mode = match raw_mode {
        RawMode::Unset if load_path.is_some() => LaunchMode::Solo,
        RawMode::Unset => LaunchMode::MainMenu,
        RawMode::Solo => LaunchMode::Solo,
        RawMode::Host => LaunchMode::Host {
            bind_addr: SocketAddr::new(bind_ip, port),
            name: name.unwrap_or_else(|| "P1".to_owned()),
        },
        RawMode::Join => {
            let raw_addr = join_addr_raw.ok_or_else(|| "--join requires <ip:port>".to_owned())?;
            let server_addr = resolve_join_server_addr(&raw_addr)?;
            LaunchMode::Join {
                server_addr,
                name: name.unwrap_or_else(|| "Peer".to_owned()),
                client_id: client_id.unwrap_or_else(generate_client_id),
            }
        }
    };

    Ok(ParseCliOutcome::Run(ClientCli {
        mode,
        planet_path,
        load_path,
        debug_jsonl,
    }))
}

/// Parse and resolve a `<ip:port>` or `<host:port>` remote server address for Join mode.
///
/// # Errors
///
/// Returns an error string if the input is empty, unresolvable, or specifies port `0`.
pub fn resolve_join_server_addr(raw: &str) -> Result<SocketAddr, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("server address must not be empty (e.g. 127.0.0.1:5000)".to_owned());
    }
    let addr = if let Ok(addr) = trimmed.parse::<SocketAddr>() {
        addr
    } else {
        let mut resolved = trimmed
            .to_socket_addrs()
            .map_err(|err| format!("failed to resolve '{trimmed}': {err}"))?;
        resolved
            .next()
            .ok_or_else(|| format!("'{trimmed}' resolved to zero socket addresses"))?
    };
    if addr.port() == 0 {
        return Err("server port must be between 1 and 65535".to_owned());
    }
    Ok(addr)
}

/// Generate a non-zero Netcode client ID from process ID and monotonic timestamp entropy.
pub fn generate_client_id() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(1);
    let pid = u64::from(std::process::id());
    let mixed = (pid << 32) ^ nanos ^ 0x517C_C1B7_2722_0A95;
    if mixed == 0 { 1 } else { mixed }
}

pub fn usage_string() -> &'static str {
    "Usage: client_bevy [--solo | --host [--port 5000] [--bind 0.0.0.0] [--name P1] | --join 127.0.0.1:5000 [--name P2]] [--planet <path> | --load <save.cpsave>] [--debug-jsonl <path>]"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_solo_host_and_join_modes() {
        let default_launch = match parse_args_from(Vec::<String>::new()).expect("default parses") {
            ParseCliOutcome::Run(cli) => cli,
            ParseCliOutcome::Help => panic!("unexpected help"),
        };
        assert_eq!(default_launch.mode, LaunchMode::MainMenu);

        let solo = match parse_args_from(["--solo"]).expect("solo parses") {
            ParseCliOutcome::Run(cli) => cli,
            ParseCliOutcome::Help => panic!("unexpected help"),
        };
        assert_eq!(solo.mode, LaunchMode::Solo);

        let host = match parse_args_from(["--host", "--port", "5001", "--name", "P1"])
            .expect("host parses")
        {
            ParseCliOutcome::Run(cli) => cli,
            ParseCliOutcome::Help => panic!("unexpected help"),
        };
        assert_eq!(
            host.mode,
            LaunchMode::Host {
                bind_addr: "0.0.0.0:5001".parse().expect("valid socket addr"),
                name: "P1".to_owned(),
            }
        );

        let join = match parse_args_from([
            "--join",
            "127.0.0.1:5000",
            "--name",
            "P2",
            "--client-id",
            "42",
        ])
        .expect("join parses")
        {
            ParseCliOutcome::Run(cli) => cli,
            ParseCliOutcome::Help => panic!("unexpected help"),
        };
        assert_eq!(
            join.mode,
            LaunchMode::Join {
                server_addr: "127.0.0.1:5000".parse().expect("valid socket addr"),
                name: "P2".to_owned(),
                client_id: 42,
            }
        );
    }

    #[test]
    fn rejects_conflicting_mode_flags() {
        assert!(parse_args_from(["--host", "--join", "127.0.0.1:5000"]).is_err());
        assert!(parse_args_from(["--solo", "--host"]).is_err());
    }

    #[test]
    fn parses_load_with_solo_and_host_and_rejects_conflicts() {
        let solo_load = match parse_args_from(["--solo", "--load", "saves/colony.cpsave"])
            .expect("--solo --load parses")
        {
            ParseCliOutcome::Run(cli) => cli,
            ParseCliOutcome::Help => panic!("unexpected help"),
        };
        assert_eq!(solo_load.mode, LaunchMode::Solo);
        assert_eq!(
            solo_load.load_path,
            Some(PathBuf::from("saves/colony.cpsave"))
        );

        let bare_load =
            match parse_args_from(["--load", "saves/colony.cpsave"]).expect("bare --load parses") {
                ParseCliOutcome::Run(cli) => cli,
                ParseCliOutcome::Help => panic!("unexpected help"),
            };
        assert_eq!(bare_load.mode, LaunchMode::Solo);
        assert_eq!(
            bare_load.load_path,
            Some(PathBuf::from("saves/colony.cpsave"))
        );

        let host_load = match parse_args_from([
            "--host",
            "--port",
            "5200",
            "--name",
            "Host",
            "--load",
            "saves/colony.cpsave",
        ])
        .expect("--host --load parses")
        {
            ParseCliOutcome::Run(cli) => cli,
            ParseCliOutcome::Help => panic!("unexpected help"),
        };
        assert!(matches!(host_load.mode, LaunchMode::Host { .. }));
        assert_eq!(
            host_load.load_path,
            Some(PathBuf::from("saves/colony.cpsave"))
        );

        assert!(parse_args_from(["--join", "127.0.0.1:5000", "--load", "a.cpsave"]).is_err());
        assert!(parse_args_from(["--load", "a.cpsave", "--planet", "mars.ron"]).is_err());
        assert!(parse_args_from(["--load"]).is_err());
        assert!(resolve_join_server_addr("127.0.0.1:0").is_err());
        assert!(resolve_join_server_addr("not_an_addr").is_err());
    }
}
