use axum::{Router, error_handling::HandleErrorLayer, middleware::from_fn};
use axum_client_ip::ClientIpSource;
use glob::glob;
use mimalloc::MiMalloc;
use std::collections::{BTreeSet, HashSet};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use std::{env, fs, str::FromStr};
use substring::Substring;
use tokio::signal;
use tower::ServiceBuilder;
use tower_http::compression::CompressionLayer;
use tower_http::compression::predicate::{NotForContentType, Predicate, SizeAbove};

use tracing::{Level, info, warn};
use tracing_subscriber::FmtSubscriber;

#[global_allocator]
static GLOBAL: MiMalloc = MiMalloc;

mod cache;
mod config;
mod controller;
mod dist;
mod error;
mod examples;
mod llms;
mod maps;
mod mcp;
mod middleware;
mod normalize;
mod openapi;
mod pro_key;
mod raster;
mod report;
mod short_link;
mod template;
mod util;
mod watermark;

fn init_logger() {
    let mut level = Level::INFO;
    if let Ok(log_level) = env::var("LOG_LEVEL")
        && let Ok(value) = Level::from_str(log_level.as_str())
    {
        level = value;
    }

    let timer = tracing_subscriber::fmt::time::OffsetTime::local_rfc_3339().unwrap_or_else(|_| {
        tracing_subscriber::fmt::time::OffsetTime::new(
            time::UtcOffset::from_hms(0, 0, 0).unwrap(),
            time::format_description::well_known::Rfc3339,
        )
    });

    let subscriber = FmtSubscriber::builder()
        .with_max_level(level)
        .with_timer(timer)
        .with_ansi(util::is_development())
        .finish();
    tracing::subscriber::set_global_default(subscriber).expect("setting default subscriber failed");
}

async fn shutdown_signal() {
    let ctrl_c = async {
        signal::ctrl_c()
            .await
            .expect("failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        signal::unix::signal(signal::unix::SignalKind::terminate())
            .expect("failed to install signal handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }

    info!("signal received, starting graceful shutdown");
}

async fn run(watermark: config::WatermarkConfig) {
    let short_links = match short_link::ShortLinkService::from_env_config().await {
        Ok(svc) => {
            info!(store = svc.backend_name(), "short-link store initialized");
            Arc::new(svc)
        }
        Err(err) => {
            tracing::error!(error = %err, "failed to initialize short-link store");
            std::process::exit(1);
        }
    };
    let _short_link_cleanup = short_links.spawn_cleanup_task(Duration::from_secs(600));

    let pro_keys = match pro_key::ProKeyService::from_env_config().await {
        Ok(svc) => {
            info!(store = svc.backend_name(), "pro-key store initialized");
            Arc::new(svc)
        }
        Err(err) => {
            tracing::error!(error = %err, "failed to initialize pro-key store");
            std::process::exit(1);
        }
    };

    let predicate = SizeAbove::new(1024)
        .and(NotForContentType::GRPC)
        .and(NotForContentType::IMAGES)
        .and(NotForContentType::SSE);

    // build our application with a route
    let app = Router::new()
        .merge(controller::new_router_with_services_and_watermark(
            short_links.clone(),
            pro_keys.clone(),
            watermark.clone(),
        ))
        .nest(
            "/mcp",
            mcp::new_mcp_router_with_services_and_watermark(short_links, pro_keys, watermark),
        )
        .layer(
            ServiceBuilder::new()
                .layer(HandleErrorLayer::new(error::handle_error))
                .timeout(Duration::from_secs(30)),
        )
        // 后面的layer先执行
        .layer(
            // service builder 顺序执行
            ServiceBuilder::new()
                .layer(CompressionLayer::new().compress_when(predicate))
                .layer(from_fn(middleware::access_log))
                .layer(from_fn(middleware::entry))
                .layer(ClientIpSource::RightmostXForwardedFor.into_extension()),
        );

    let basic_config = config::must_new_basic_config();

    info!("listening on http://{}", basic_config.listen);
    let listener = tokio::net::TcpListener::bind(basic_config.listen)
        .await
        .unwrap();

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    .unwrap();
}

fn collect_font_files(font_path: &str) -> Vec<PathBuf> {
    let mut font_files = BTreeSet::new();
    let mut seen_canonical = HashSet::new();

    for raw_dir in font_path.split(',') {
        let trimmed = raw_dir.trim();
        if trimmed.is_empty() {
            continue;
        }
        let dir = trimmed.trim_end_matches(['/', '\\']);
        let patterns = [
            format!(r#"{dir}/*.ttf"#),
            format!(r#"{dir}/*.otf"#),
            format!(r#"{dir}/**/*.ttf"#),
            format!(r#"{dir}/**/*.otf"#),
        ];
        for pattern in patterns {
            let entries = match glob(&pattern) {
                Ok(entries) => entries,
                Err(err) => {
                    warn!(pattern, error = %err, "invalid font glob pattern");
                    continue;
                }
            };
            for entry in entries.flatten() {
                if !entry.is_file() {
                    continue;
                }
                let canonical = fs::canonicalize(&entry).unwrap_or_else(|_| entry.clone());
                if seen_canonical.insert(canonical) {
                    font_files.insert(entry);
                }
            }
        }
    }

    font_files.into_iter().collect()
}

fn load_fonts(font_path: &str) {
    let font_files = collect_font_files(font_path);
    if font_files.is_empty() {
        return;
    }

    charts_rs::add_font_files(&font_files).unwrap();
    report::register_font_files(&font_files);
    cache::bump_runtime_epoch();
}
#[derive(Debug, PartialEq, Eq)]
enum KeyCliCommand {
    Issue {
        days: i64,
        label: String,
        key_id: Option<String>,
    },
    Extend {
        key_id: String,
        days: i64,
    },
    Inspect {
        key: String,
    },
}

fn take_cli_flag(args: &[String], idx: &mut usize, name: &str) -> Result<Option<String>, String> {
    let cur = &args[*idx];
    if cur == name {
        *idx += 1;
        let val = args
            .get(*idx)
            .ok_or_else(|| format!("missing value for `{name}`"))?;
        *idx += 1;
        return Ok(Some(val.clone()));
    }
    if let Some(rest) = cur.strip_prefix(&format!("{name}=")) {
        *idx += 1;
        return Ok(Some(rest.to_string()));
    }
    Ok(None)
}

fn parse_key_cli_command(args: &[String]) -> Result<KeyCliCommand, String> {
    if args.is_empty() || args[0] != "key" {
        return Err("expected `key` subcommand".to_string());
    }
    let sub = args
        .get(1)
        .map(String::as_str)
        .ok_or_else(|| "usage: charts-rs-web key <issue|extend|inspect> ...".to_string())?;
    let mut idx = 2usize;

    match sub {
        "issue" => {
            let mut days: Option<i64> = None;
            let mut label = String::new();
            let mut key_id: Option<String> = None;
            while idx < args.len() {
                if let Some(v) = take_cli_flag(args, &mut idx, "--days")? {
                    let parsed = v
                        .parse::<i64>()
                        .map_err(|_| format!("invalid --days `{v}`: expected integer > 0"))?;
                    if parsed <= 0 {
                        return Err("--days must be > 0".to_string());
                    }
                    days = Some(parsed);
                } else if let Some(v) = take_cli_flag(args, &mut idx, "--label")? {
                    label = v;
                } else if let Some(v) = take_cli_flag(args, &mut idx, "--key-id")? {
                    key_id = Some(v);
                } else {
                    return Err(format!("unknown option `{}` for `key issue`", args[idx]));
                }
            }
            let days = days.ok_or_else(|| "missing required `--days <N>`".to_string())?;
            Ok(KeyCliCommand::Issue {
                days,
                label,
                key_id,
            })
        }
        "extend" => {
            let mut key_id: Option<String> = None;
            let mut days: Option<i64> = None;
            while idx < args.len() {
                if let Some(v) = take_cli_flag(args, &mut idx, "--key-id")? {
                    key_id = Some(v);
                } else if let Some(v) = take_cli_flag(args, &mut idx, "--days")? {
                    let parsed = v
                        .parse::<i64>()
                        .map_err(|_| format!("invalid --days `{v}`: expected integer > 0"))?;
                    if parsed <= 0 {
                        return Err("--days must be > 0".to_string());
                    }
                    days = Some(parsed);
                } else {
                    return Err(format!("unknown option `{}` for `key extend`", args[idx]));
                }
            }
            let key_id = key_id.ok_or_else(|| "missing required `--key-id <id>`".to_string())?;
            let days = days.ok_or_else(|| "missing required `--days <N>`".to_string())?;
            Ok(KeyCliCommand::Extend { key_id, days })
        }
        "inspect" => {
            let mut key: Option<String> = None;
            while idx < args.len() {
                if let Some(v) = take_cli_flag(args, &mut idx, "--key")? {
                    key = Some(v);
                } else {
                    return Err(format!("unknown option `{}` for `key inspect`", args[idx]));
                }
            }
            let key = key.ok_or_else(|| "missing required `--key <pro_key>`".to_string())?;
            Ok(KeyCliCommand::Inspect { key })
        }
        other => Err(format!(
            "unknown `key` subcommand `{other}`; expected issue, extend, or inspect"
        )),
    }
}

async fn execute_key_cli_with_service(
    service: &pro_key::ProKeyService,
    cmd: KeyCliCommand,
) -> Result<String, String> {
    match cmd {
        KeyCliCommand::Issue {
            days,
            label,
            key_id,
        } => {
            let issued = service
                .issue(key_id.as_deref(), &label, days)
                .await
                .map_err(|e| e.message)?;
            serde_json::to_string_pretty(&issued).map_err(|e| e.to_string())
        }
        KeyCliCommand::Extend { key_id, days } => {
            let updated = service.extend(&key_id, days).await.map_err(|e| e.message)?;
            serde_json::to_string_pretty(&updated).map_err(|e| e.to_string())
        }
        KeyCliCommand::Inspect { key } => {
            let info = service.inspect_key(&key).await.map_err(|e| e.message)?;
            serde_json::to_string_pretty(&info).map_err(|e| e.to_string())
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum CliAction {
    RunServer { watermark: config::WatermarkConfig },
    Key(KeyCliCommand),
}

fn parse_startup_cli_args(
    args: &[String],
    mut watermark: config::WatermarkConfig,
) -> Result<CliAction, String> {
    if args.first().map(String::as_str) == Some("key") {
        return parse_key_cli_command(args).map(CliAction::Key);
    }

    let mut idx = 0usize;
    while idx < args.len() {
        if args[idx] == "--no-watermark" {
            watermark.enabled = false;
            idx += 1;
        } else if let Some(text) = take_cli_flag(args, &mut idx, "--watermark-text")? {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return Err("--watermark-text must not be empty".to_string());
            }
            watermark.text = trimmed.to_string();
        } else {
            return Err(format!(
                "unknown option `{}`; expected `--no-watermark`, `--watermark-text <text>`, or `key <issue|extend|inspect>`",
                args[idx]
            ));
        }
    }

    Ok(CliAction::RunServer { watermark })
}

fn run_key_cli_blocking(cmd: KeyCliCommand) -> i32 {
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("error: failed to initialize runtime: {err}");
            return 1;
        }
    };
    let output = rt.block_on(async {
        let service = pro_key::ProKeyService::from_env_config().await?;
        execute_key_cli_with_service(&service, cmd).await
    });
    match output {
        Ok(json) => {
            println!("{json}");
            0
        }
        Err(err) => {
            eprintln!("error: {err}");
            1
        }
    }
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let base_watermark = if args.first().map(String::as_str) == Some("key") {
        config::WatermarkConfig::default()
    } else {
        config::must_new_watermark_config()
    };
    let watermark = match parse_startup_cli_args(&args, base_watermark) {
        Ok(CliAction::Key(cmd)) => {
            let exit_code = run_key_cli_blocking(cmd);
            if exit_code != 0 {
                std::process::exit(exit_code);
            }
            return;
        }
        Ok(CliAction::RunServer { watermark }) => watermark,
        Err(err) => {
            eprintln!("error: {err}");
            std::process::exit(2);
        }
    };
    init_logger();
    if let Ok(font_path) = env::var("CHARTS_FONT_PATH") {
        info!(font_path, "loading fonts");
        load_fonts(&font_path);
    }
    maps::init_builtin_maps();
    if let Ok(map_path) = env::var("CHARTS_MAP_PATH") {
        info!(map_path, "loading maps");
        for item in map_path.split(',') {
            maps::load_maps_from_dir(item);
        }
    }
    if let Ok(preset_path) = env::var("CHARTS_PRESET_PATH") {
        info!(preset_path, "loading report presets");
        template::presets::load_presets_from_dirs(&preset_path);
    }
    let prefix = "CHARTS_THEME_";
    for (name, value) in env::vars() {
        if !name.starts_with(prefix) {
            continue;
        }
        let name = name.substring(prefix.len(), name.len());
        if name.is_empty() {
            continue;
        }
        match serde_json::from_str::<charts_rs::Theme>(&value) {
            Ok(theme) => {
                charts_rs::add_theme(name, theme);
                cache::bump_runtime_epoch();
            }
            Err(err) => {
                tracing::error!(error = err.to_string(), "add theme fail");
            }
        }
    }
    let families = charts_rs::get_font_families().unwrap();
    let themes = charts_rs::list_theme_name();
    let map_names: Vec<String> = maps::list_maps().into_iter().map(|m| m.name).collect();
    info!(
        families = families.join(","),
        themes = themes.join(","),
        maps = map_names.join(","),
        watermark_enabled = watermark.enabled,
        watermark_text = %watermark.text,
        "get charts theme, family and maps"
    );
    let num_cpus = num_cpus::get();
    let cpus = std::env::var("CHARTS_THREADS")
        .map(|v| v.parse::<usize>().unwrap_or(num_cpus))
        .unwrap_or(num_cpus)
        .max(1);
    info!(threads = cpus, "start charts server");
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(cpus)
        .build()
        .unwrap()
        .block_on(run(watermark));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDir(PathBuf);

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn collect_font_files_deduplicates_top_level_and_overlapping_paths() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "charts-rs-web-fonts-{}-{nanos}",
            std::process::id()
        ));
        let _guard = TempDir(root.clone());

        let sub = root.join("sub");
        let dir_named_otf = root.join("not_a_file.otf");
        fs::create_dir_all(&sub).unwrap();
        fs::create_dir_all(&dir_named_otf).unwrap();

        let alpha = root.join("alpha.otf");
        let beta = root.join("beta.ttf");
        let nested = sub.join("nested.otf");
        let ignored = root.join("ignored.txt");
        fs::write(&alpha, b"otf").unwrap();
        fs::write(&beta, b"ttf").unwrap();
        fs::write(&nested, b"nested").unwrap();
        fs::write(&ignored, b"txt").unwrap();

        let font_path = format!(
            "{}/, {}, {}, ",
            root.display(),
            sub.display(),
            root.display()
        );
        let collected = collect_font_files(&font_path);

        let mut expected = vec![alpha, beta, nested];
        expected.sort();
        assert_eq!(collected, expected);
    }

    #[tokio::test]
    async fn cli_key_parser_and_execution_roundtrip() {
        use crate::config::ProKeyConfig;
        use crate::pro_key::ProKeyService;

        let to_args =
            |items: &[&str]| -> Vec<String> { items.iter().map(|s| (*s).to_string()).collect() };

        assert_eq!(
            parse_key_cli_command(&to_args(&[
                "key", "issue", "--days", "30", "--label", "Demo", "--key-id", "cli_1"
            ]))
            .unwrap(),
            KeyCliCommand::Issue {
                days: 30,
                label: "Demo".to_string(),
                key_id: Some("cli_1".to_string()),
            }
        );
        assert_eq!(
            parse_key_cli_command(&to_args(&["key", "extend", "--key-id=cli_1", "--days=60"]))
                .unwrap(),
            KeyCliCommand::Extend {
                key_id: "cli_1".to_string(),
                days: 60,
            }
        );
        assert_eq!(
            parse_key_cli_command(&to_args(&["key", "inspect", "--key", "ck_pro_cli_1_abcd"]))
                .unwrap(),
            KeyCliCommand::Inspect {
                key: "ck_pro_cli_1_abcd".to_string(),
            }
        );
        assert!(parse_key_cli_command(&to_args(&["key", "issue", "--days", "0"])).is_err());
        assert!(parse_key_cli_command(&to_args(&["unknown"])).is_err());

        let svc = ProKeyService::new_memory(ProKeyConfig {
            master_secret: "cli-master-secret".to_string(),
            ..Default::default()
        });
        let issued_json: serde_json::Value = serde_json::from_str(
            &execute_key_cli_with_service(
                &svc,
                KeyCliCommand::Issue {
                    days: 30,
                    label: "CLI User".to_string(),
                    key_id: Some("cli_user".to_string()),
                },
            )
            .await
            .unwrap(),
        )
        .unwrap();
        let pro_key = issued_json["pro_key"].as_str().unwrap().to_string();
        let exp1 = issued_json["expires_at"].as_i64().unwrap();
        assert!(pro_key.starts_with("ck_pro_cli_user_"));
        assert!(
            issued_json["signing_secret"]
                .as_str()
                .unwrap()
                .starts_with("cks_")
        );

        let extended_json: serde_json::Value = serde_json::from_str(
            &execute_key_cli_with_service(
                &svc,
                KeyCliCommand::Extend {
                    key_id: "cli_user".to_string(),
                    days: 15,
                },
            )
            .await
            .unwrap(),
        )
        .unwrap();
        assert!(extended_json["expires_at"].as_i64().unwrap() > exp1);

        let inspected_json: serde_json::Value = serde_json::from_str(
            &execute_key_cli_with_service(&svc, KeyCliCommand::Inspect { key: pro_key })
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(inspected_json["valid"], true);
        assert_eq!(inspected_json["key_id"], "cli_user");
    }

    #[test]
    fn startup_cli_flags_override_watermark_and_keep_key_subcommands() {
        let to_args =
            |items: &[&str]| -> Vec<String> { items.iter().map(|s| (*s).to_string()).collect() };
        let base = config::WatermarkConfig {
            enabled: true,
            text: "vicanso".to_string(),
        };

        // Zero-arg startup keeps base config untouched.
        assert_eq!(
            parse_startup_cli_args(&[], base.clone()).unwrap(),
            CliAction::RunServer {
                watermark: base.clone()
            }
        );

        // --no-watermark disables watermark.
        assert_eq!(
            parse_startup_cli_args(&to_args(&["--no-watermark"]), base.clone()).unwrap(),
            CliAction::RunServer {
                watermark: config::WatermarkConfig {
                    enabled: false,
                    text: "vicanso".to_string(),
                }
            }
        );

        // --watermark-text supports both space and equals forms.
        assert_eq!(
            parse_startup_cli_args(&to_args(&["--watermark-text", "Acme Corp"]), base.clone())
                .unwrap(),
            CliAction::RunServer {
                watermark: config::WatermarkConfig {
                    enabled: true,
                    text: "Acme Corp".to_string(),
                }
            }
        );
        assert_eq!(
            parse_startup_cli_args(
                &to_args(&["--watermark-text=Beta", "--no-watermark"]),
                base.clone(),
            )
            .unwrap(),
            CliAction::RunServer {
                watermark: config::WatermarkConfig {
                    enabled: false,
                    text: "Beta".to_string(),
                }
            }
        );

        // Empty text or unknown flags are rejected.
        assert!(
            parse_startup_cli_args(&to_args(&["--watermark-text", "   "]), base.clone()).is_err()
        );
        assert!(parse_startup_cli_args(&to_args(&["--bogus-flag"]), base.clone()).is_err());

        // Key CLI subcommands still route cleanly.
        assert!(matches!(
            parse_startup_cli_args(&to_args(&["key", "issue", "--days", "7"]), base).unwrap(),
            CliAction::Key(KeyCliCommand::Issue { days: 7, .. })
        ));
    }
}
