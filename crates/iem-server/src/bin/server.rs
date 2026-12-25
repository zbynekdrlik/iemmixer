//! `iem-server`: the standalone mixer server (the box and CI E2E), PIN
//! provisioning and alarms without a running server.
//!
//!   iem-server                      run the server
//!   iem-server pin set-engineer     read a PIN from stdin, store its hash as the engineer PIN
//!   iem-server pin set-member <id>  read a PIN from stdin, store its hash for member <id>
//!   iem-server notify --to alarm <title> <body>
//!                                   push a technical alarm to the engineer's devices
//!                                   (the mixer app's notification subscriptions)
//!   iem-server notify --count alarm print the number of those subscriptions
//!   iem-server roster check <file>  check a roster against the site file: one
//!                                   JSON line {"ok","problems","sha256","removes"}
//!                                   (removes: the ids it takes out of the roster
//!                                   applied last, null before one), exit 0 when
//!                                   it can be installed, 1 when not
//!   iem-server check-site           load the site file as the server's start does:
//!                                   exit 0 when it loads, 1 with the reason on
//!                                   stderr when not (a deploy runs it before it
//!                                   stops anything)
//!   iem-server cloudflare set-token refuses and names the systemd credential
//!                                   that holds the token of the certificate's keeper
//!
//! The site config is `$IEMMIXER_CONFIG` (default `iemmixer.toml`); runtime
//! data and secrets live next to it. `IEMMIXER_ENGINE_PIPE` overrides the
//! site's `engine_pipe`.
//! SIGTERM or SIGINT stop the server
//! gracefully: open requests get up to 5 s, then it exits 0.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::Context as _;
use iem_core::Config;
use iem_server::ServerConfig;
use iem_server::notify::Audience;
use iem_server::provision::{self, PinTarget, ProvisionError};

const USAGE: &str = "usage: iem-server [pin set-engineer | pin set-member <member-id> | notify --to alarm <title> <body> | notify --count alarm | roster check <file> | check-site | cloudflare set-token]   (a PIN or a token is read from stdin)";

fn config_path() -> PathBuf {
    PathBuf::from(std::env::var("IEMMIXER_CONFIG").unwrap_or_else(|_| "iemmixer.toml".to_string()))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        [] => match run_server() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("iem-server: {e:#}");
                ExitCode::FAILURE
            }
        },
        ["pin", "set-engineer"] => pin_command(PinTarget::Engineer),
        ["pin", "set-member", member] => pin_command(PinTarget::Member((*member).to_string())),
        ["notify", "--to", to, title, body] => match Audience::parse(to) {
            Some(audience) => notify_command(audience, title, body),
            None => usage(),
        },
        ["notify", "--count", "alarm"] => count_command(),
        ["roster", "check", file] => roster_check(file),
        ["check-site"] => check_site(),
        ["cloudflare", "set-token"] => set_token_command(),
        _ => usage(),
    }
}

/// One JSON line on stdout; exit 0 when the roster can be installed, 1 when
/// not (its problems are in the line, ids only).
fn roster_check(file: &str) -> ExitCode {
    let report = iem_server::roster_watch::check_cli(std::path::Path::new(file), &config_path());
    match serde_json::to_string(&report) {
        Ok(line) => println!("{line}"),
        Err(e) => {
            eprintln!("iem-server: {e}");
            return ExitCode::FAILURE;
        }
    }
    if report.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Exit 0 when the site file loads as the server's start loads it, 1 with
/// the reason on stderr when not.
fn check_site() -> ExitCode {
    let path = config_path();
    match Config::load(&path) {
        Ok(_) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("iem-server: site file {}: {e}", path.display());
            ExitCode::FAILURE
        }
    }
}

/// Bad arguments: the usage line, exit 2.
fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

fn pin_command(target: PinTarget) -> ExitCode {
    let stdin = std::io::stdin();
    match provision::run(&config_path(), &target, stdin.lock()) {
        Ok(()) => {
            eprintln!("iem-server: stored the {} PIN hash", target.label());
            ExitCode::SUCCESS
        }
        Err(e @ ProvisionError::Invalid(_)) => {
            eprintln!("iem-server: {e}");
            ExitCode::from(2)
        }
        Err(e) => {
            eprintln!("iem-server: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Refuses: the box's token is a systemd credential, nothing is stored here
/// ([`iem_server::cf_token::SET_TOKEN_REFUSED`]). Exit 1.
fn set_token_command() -> ExitCode {
    eprintln!("iem-server: {}", iem_server::cf_token::SET_TOKEN_REFUSED);
    ExitCode::FAILURE
}

/// Exit 0 when a device took the notice, 3 when none did (no subscription,
/// or every push failed), 1 on an error.
fn notify_command(to: Audience, title: &str, body: &str) -> ExitCode {
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("iem-server: {e}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(iem_server::notify::run_cli(&config_path(), to, title, body)) {
        Ok(0) => {
            eprintln!("iem-server: no device took the notice ({to:?})");
            ExitCode::from(3)
        }
        Ok(n) => {
            eprintln!("iem-server: notice sent to {n} device(s) ({to:?})");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("iem-server: {e:#}");
            ExitCode::FAILURE
        }
    }
}

/// Prints the number of the engineer's push subscriptions on stdout (exit
/// 0); 1 on an error.
fn count_command() -> ExitCode {
    match iem_server::notify::count_cli(&config_path()) {
        Ok(n) => {
            println!("{n}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("iem-server: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run_server() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::from_default_env()
                .add_directive("iem_server=info".parse()?)
                .add_directive("wstack_https=info".parse()?),
        )
        .init();
    tracing::info!("Starting the iemmixer server v{}", iem_core::VERSION);
    let path = config_path();
    let mut config =
        Config::load(&path).with_context(|| format!("loading site config {}", path.display()))?;
    if let Ok(pipe) = std::env::var("IEMMIXER_ENGINE_PIPE") {
        config.engine_pipe = pipe;
    }
    tracing::info!(
        path = %path.display(),
        members = config.members.len(),
        inputs = config.inputs.len(),
        engine_pipe = %config.engine_pipe,
        "site config loaded"
    );
    let port = match std::env::var("PORT") {
        Ok(p) => p
            .parse()
            .with_context(|| format!("PORT={p} is not a port number"))?,
        Err(_) => config.port,
    };
    let config_dir = provision::config_dir_of(&path);
    let runtime = tokio::runtime::Runtime::new().context("creating the tokio runtime")?;
    let served = runtime.block_on(async {
        let stop = shutdown_signal().context("registering the stop signals")?;
        iem_server::start_server_until(
            ServerConfig {
                port,
                config,
                config_dir,
            },
            None,
            stop,
        )
        .await
    });
    // The engine client, the backup daemon and the tunnel watchdog are tasks
    // of this runtime: shutting it down ends them and closes the engine pipes.
    runtime.shutdown_timeout(Duration::from_secs(1));
    served?;
    tracing::info!("iem-server stopped");
    Ok(())
}

/// The graceful stop request: SIGTERM or SIGINT. The handlers are
/// installed at the call, so a stop that arrives before the server listens
/// is not lost; the future resolves on the first one.
fn shutdown_signal() -> std::io::Result<impl std::future::Future<Output = ()> + Send + 'static> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    Ok(async move {
        tokio::select! {
            _ = term.recv() => tracing::info!("SIGTERM: stopping"),
            _ = int.recv() => tracing::info!("SIGINT: stopping"),
        }
    })
}
