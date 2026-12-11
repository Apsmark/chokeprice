// SPDX-License-Identifier: MPL-2.0
//! Headless dedicated Lightyear 0.31 server binary for Chokeprice.

use std::env;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use bevy::app::ScheduleRunnerPlugin;
use bevy::log::LogPlugin;
use bevy::prelude::*;
use lightyear::prelude::server::ServerPlugins;
use net_protocol::{
    DEFAULT_PORT, DesyncLogRole, JsonlDesyncLogger, ProtocolPlugin, lightyear_tick_duration,
};
use server_headless::{
    AuthoritativeServerPlugin, AuthoritativeSimWorld, ServerModPolicy, check_udp_port_bindable,
    load_authoritative_save_from_path, spawn_netcode_udp_server,
};
use sim_core::{PlanetProfile, SimWorld};

const DEFAULT_PLANET_PATH: &str = "assets/planets/mars_prototype.ron";
const HEADLESS_LOOP_INTERVAL: Duration = Duration::from_millis(10);

#[derive(Debug, PartialEq, Eq)]
struct ServerCli {
    bind_ip: IpAddr,
    port: u16,
    planet_path: PathBuf,
    planet_explicit: bool,
    load_path: Option<PathBuf>,
    debug_jsonl: Option<PathBuf>,
}

impl Default for ServerCli {
    fn default() -> Self {
        Self {
            bind_ip: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            port: DEFAULT_PORT,
            planet_path: PathBuf::from(DEFAULT_PLANET_PATH),
            planet_explicit: false,
            load_path: None,
            debug_jsonl: None,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum ParseOutcome {
    Run(ServerCli),
    Help,
}

fn parse_cli() -> Result<ParseOutcome, String> {
    parse_cli_from(env::args().skip(1))
}

fn parse_cli_from<I, S>(iter: I) -> Result<ParseOutcome, String>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut cli = ServerCli::default();
    let mut args = iter.into_iter().map(Into::into);

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => return Ok(ParseOutcome::Help),
            "--port" => {
                let raw = args
                    .next()
                    .ok_or_else(|| "--port requires a port number".to_owned())?;
                cli.port = raw
                    .parse::<u16>()
                    .map_err(|err| format!("invalid --port '{raw}': {err}"))?;
            }
            "--bind" => {
                let raw = args
                    .next()
                    .ok_or_else(|| "--bind requires an IP address".to_owned())?;
                cli.bind_ip = raw
                    .parse::<IpAddr>()
                    .map_err(|err| format!("invalid --bind '{raw}': {err}"))?;
            }
            "--planet" => {
                let raw = args
                    .next()
                    .ok_or_else(|| "--planet requires a path to a .ron profile".to_owned())?;
                cli.planet_path = PathBuf::from(raw);
                cli.planet_explicit = true;
            }
            "--load" => {
                let raw = args
                    .next()
                    .ok_or_else(|| "--load requires a path to a .cpsave file".to_owned())?;
                cli.load_path = Some(PathBuf::from(raw));
            }
            "--debug-jsonl" => {
                let raw = args
                    .next()
                    .ok_or_else(|| "--debug-jsonl requires a file path".to_owned())?;
                cli.debug_jsonl = Some(PathBuf::from(raw));
            }
            other => {
                return Err(format!("unknown argument '{other}' (try --help)"));
            }
        }
    }

    if cli.load_path.is_some() && cli.planet_explicit {
        return Err("cannot combine --load with --planet".to_owned());
    }

    Ok(ParseOutcome::Run(cli))
}

fn resolve_planet_path(requested: &Path) -> PathBuf {
    if requested.is_file() {
        return requested.to_path_buf();
    }
    if let Ok(manifest_dir) = env::var("CARGO_MANIFEST_DIR") {
        let candidate = PathBuf::from(manifest_dir).join("../..").join(requested);
        if candidate.is_file() {
            return candidate;
        }
    }
    if let Ok(exe) = env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        for ancestor in [
            exe_dir.join(requested),
            exe_dir.join("../..").join(requested),
            exe_dir.join("../../..").join(requested),
        ] {
            if ancestor.is_file() {
                return ancestor;
            }
        }
    }
    requested.to_path_buf()
}

fn main() -> ExitCode {
    let cli = match parse_cli() {
        Ok(ParseOutcome::Help) => {
            println!(
                "Usage: server_headless [--port 5000] [--bind 0.0.0.0] [--planet assets/planets/mars_prototype.ron | --load <save.cpsave>] [--debug-jsonl logs/server.jsonl]"
            );
            return ExitCode::SUCCESS;
        }
        Ok(ParseOutcome::Run(cli)) => cli,
        Err(err) => {
            eprintln!("Error: {err}");
            return ExitCode::FAILURE;
        }
    };

    let (auth_world, mod_policy, startup_label) = if let Some(load_path) = &cli.load_path {
        match load_authoritative_save_from_path(load_path, &[]) {
            Ok((header, auth_world, policy)) => {
                let label = format!(
                    "save='{}' planet='{}' ({}x{}) tick={}",
                    header.save_name,
                    header.planet_name,
                    auth_world.world().profile().width,
                    auth_world.world().profile().height,
                    header.tick.0,
                );
                (auth_world, policy, label)
            }
            Err(err) => {
                eprintln!("Failed to load save file at {}: {err}", load_path.display());
                return ExitCode::FAILURE;
            }
        }
    } else {
        let planet_path = resolve_planet_path(&cli.planet_path);
        let profile = match PlanetProfile::load_from_path(&planet_path) {
            Ok(profile) => profile,
            Err(err) => {
                eprintln!(
                    "Failed to load planet profile at {}: {err}",
                    planet_path.display()
                );
                return ExitCode::FAILURE;
            }
        };
        let label = format!(
            "planet='{}' ({}x{})",
            profile.name, profile.width, profile.height
        );
        (
            AuthoritativeSimWorld::new(SimWorld::new(profile)),
            ServerModPolicy::default(),
            label,
        )
    };

    let logger = match JsonlDesyncLogger::from_path_or_env(
        DesyncLogRole::HeadlessServer,
        "server",
        cli.debug_jsonl.as_deref(),
    ) {
        Ok(logger) => logger,
        Err(err) => {
            eprintln!("Failed to initialize JSONL desync logger: {err}");
            return ExitCode::FAILURE;
        }
    };

    let bind_addr = SocketAddr::new(cli.bind_ip, cli.port);
    if let Err(err) = check_udp_port_bindable(bind_addr) {
        eprintln!("Failed to bind UDP server socket at {bind_addr}: {err}");
        return ExitCode::FAILURE;
    }

    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins.set(ScheduleRunnerPlugin::run_loop(HEADLESS_LOOP_INTERVAL)),
        LogPlugin::default(),
        ServerPlugins {
            tick_duration: lightyear_tick_duration(),
        },
        ProtocolPlugin,
        AuthoritativeServerPlugin,
    ))
    .insert_resource(auth_world)
    .insert_resource(mod_policy)
    .insert_resource(logger)
    .add_systems(Startup, move |mut commands: Commands| {
        info!(
            "Chokeprice headless server listening on {} | {}",
            bind_addr, startup_label
        );
        spawn_netcode_udp_server(&mut commands, bind_addr);
    });

    app.run();
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_load_flag_and_rejects_planet_conflict() {
        let parsed = match parse_cli_from(["--port", "5100", "--load", "saves/colony.cpsave"])
            .expect("valid --load args")
        {
            ParseOutcome::Run(cli) => cli,
            ParseOutcome::Help => panic!("unexpected help"),
        };
        assert_eq!(parsed.port, 5100);
        assert_eq!(parsed.load_path, Some(PathBuf::from("saves/colony.cpsave")));

        assert!(parse_cli_from(["--load"]).is_err());
        assert!(parse_cli_from(["--load", "a.cpsave", "--planet", "mars.ron"]).is_err());
    }
}
