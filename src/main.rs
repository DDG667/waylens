mod app;
mod pipeline;
mod tray;
mod ui;
mod watcher;

use anyhow::Result;
use clap::{Parser, Subcommand};
use std::io::Write;
use std::path::PathBuf;
use waylens_core::{TranslateRequest, config_path, db_path, models_dir, socket_path};
use waylens_ipc::{IpcCommand, IpcResponse, send_command};
use waylens_ocr::{ModelManager, OcrEngine};
use waylens_storage::{StorageDb, load_or_init_config};
use waylens_translate::TranslatorRegistry;

const NIRI_SNIPPET: &str = include_str!("../assets/niri-snippet.kdl");

#[derive(Parser)]
#[command(name = "waylens", version, about = "Wayland/niri native screen translator")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Start the WayLens background daemon
    Daemon,
    /// Freeze screen, select a region, OCR and show translation card
    Capture,
    /// Translate current Wayland primary selection or clipboard text
    Selection,
    /// Select a region and display click-through in-place translated overlay
    Overlay,
    /// Pin a region for live change-triggered translation
    Watch,
    /// Toggle pause/resume on active live watch session
    WatchPause,
    /// Stop active live watch session
    WatchStop,
    /// Close active in-place overlay
    OverlayClose,
    /// Open graphical Preferences window
    Settings,
    /// Open searchable translation history & cache manager
    History,
    /// Open Glossary manager tab in Preferences
    Glossary,
    /// Clear local SQLite translation cache
    CacheClear,
    /// Translate text directly from CLI
    Translate {
        text: String,
        #[arg(long)]
        backend: Option<String>,
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        to: Option<String>,
    },
    /// Run local PP-OCR ONNX recognition on an image file
    OcrTest {
        image: PathBuf,
    },
    /// Manage local PP-OCR ONNX models
    Models {
        #[command(subcommand)]
        action: ModelAction,
    },
    /// Reload daemon configuration from config.toml
    Reload,
    /// Shut down the running daemon
    Quit,
    /// Print recommended ~/.config/niri/config.kdl snippet
    NiriConfig,
}

#[derive(Subcommand)]
enum ModelAction {
    /// Download missing PP-OCRv4 ONNX models
    Download {
        #[arg(long)]
        mirror: Option<String>,
    },
    /// Check local OCR model installation status
    Status,
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("waylens=info")),
        )
        .init();

    let cli = Cli::parse();
    match cli.command {
        Commands::Daemon => app::run_daemon(),
        Commands::Capture => run_ipc_cmd(IpcCommand::Capture),
        Commands::Selection => run_ipc_cmd(IpcCommand::Selection),
        Commands::Overlay => run_ipc_cmd(IpcCommand::Overlay),
        Commands::Watch => run_ipc_cmd(IpcCommand::Watch),
        Commands::WatchPause => run_ipc_cmd(IpcCommand::ToggleWatchPause),
        Commands::WatchStop => run_ipc_cmd(IpcCommand::StopWatch),
        Commands::OverlayClose => run_ipc_cmd(IpcCommand::CloseOverlay),
        Commands::Settings => run_ipc_cmd(IpcCommand::OpenSettings),
        Commands::History => run_ipc_cmd(IpcCommand::OpenHistory),
        Commands::Glossary => run_ipc_cmd(IpcCommand::OpenGlossary),
        Commands::CacheClear => {
            let db = StorageDb::open(&db_path())?;
            db.cache_clear()?;
            println!("Translation cache cleared.");
            Ok(())
        }
        Commands::Reload => run_ipc_cmd(IpcCommand::ReloadConfig),
        Commands::Quit => run_ipc_cmd(IpcCommand::Shutdown),
        Commands::NiriConfig => {
            println!("{NIRI_SNIPPET}");
            Ok(())
        }
        Commands::Translate {
            text,
            backend,
            from,
            to,
        } => run_direct_translate(text, backend, from, to),
        Commands::OcrTest { image } => run_ocr_test(image),
        Commands::Models { action } => run_models_cmd(action),
    }
}

fn run_ipc_cmd(cmd: IpcCommand) -> Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let sock = socket_path();

    let can_autostart = matches!(
        cmd,
        IpcCommand::Capture
            | IpcCommand::Selection
            | IpcCommand::Overlay
            | IpcCommand::Watch
            | IpcCommand::OpenSettings
            | IpcCommand::OpenHistory
            | IpcCommand::OpenGlossary
    );

    let resp = match rt.block_on(send_command(&sock, &cmd)) {
        Ok(r) => r,
        Err(_err) if can_autostart => {
            let exe = std::env::current_exe()?;
            let _ = std::process::Command::new(exe)
                .arg("daemon")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()?;

            let mut ready = false;
            for _ in 0..25 {
                rt.block_on(tokio::time::sleep(std::time::Duration::from_millis(100)));
                if rt.block_on(send_command(&sock, &IpcCommand::Ping)).is_ok() {
                    ready = true;
                    break;
                }
            }
            if !ready {
                anyhow::bail!("auto-started daemon did not become ready in time");
            }
            rt.block_on(send_command(&sock, &cmd))?
        }
        Err(err) => return Err(err),
    };

    match resp {
        IpcResponse::Ok { message } => {
            if let Some(m) = message {
                println!("{m}");
            }
            Ok(())
        }
        IpcResponse::Error { message } => anyhow::bail!("{message}"),
    }
}

fn run_direct_translate(
    text: String,
    backend: Option<String>,
    from: Option<String>,
    to: Option<String>,
) -> Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let cfg = load_or_init_config(&config_path())?;
    let registry = TranslatorRegistry::from_config(&cfg)?;
    let tr = registry.get_text(backend.as_deref())?;
    let req = TranslateRequest {
        text,
        source_lang: from.unwrap_or(cfg.general.default_source_lang),
        target_lang: to.unwrap_or(cfg.general.default_target_lang),
        glossary: Vec::new(),
        context: Vec::new(),
    };
    let resp = rt.block_on(tr.translate(&req))?;
    println!("{}", resp.translated_text);
    Ok(())
}

fn run_ocr_test(image_path: PathBuf) -> Result<()> {
    let cfg = load_or_init_config(&config_path())?;
    let mgr = ModelManager::new(models_dir(), &cfg.ocr.model_pack);
    let status = mgr.status();
    let engine = OcrEngine::load(&status, &cfg.ocr)?;
    let img = image::open(&image_path)?.to_rgba8();
    let res = engine.recognize(&img)?;
    println!(
        "Direction: {:?} | Elapsed: {}ms | Boxes: {} | Paragraphs: {}",
        res.direction,
        res.elapsed_ms,
        res.raw_boxes.len(),
        res.paragraphs.len()
    );
    for (i, p) in res.paragraphs.iter().enumerate() {
        println!(
            "[{}] ({},{}) {}x{}: {}",
            i + 1,
            p.bbox.x,
            p.bbox.y,
            p.bbox.width,
            p.bbox.height,
            p.text
        );
    }
    Ok(())
}

fn run_models_cmd(action: ModelAction) -> Result<()> {
    let cfg = load_or_init_config(&config_path())?;
    let mgr = ModelManager::new(models_dir(), &cfg.ocr.model_pack);
    match action {
        ModelAction::Status => {
            let st = mgr.status();
            println!("Model pack: {}", st.pack);
            println!("Ready: {}", st.ready);
            println!("det: {}", st.det_path.display());
            println!("rec: {}", st.rec_path.display());
            println!("cls: {}", st.cls_path.display());
            if !st.missing.is_empty() {
                println!("Missing: {:?}", st.missing);
            }
            Ok(())
        }
        ModelAction::Download { mirror } => {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            let st = rt.block_on(mgr.download_missing(&cfg.network, mirror.as_deref(), |p| {
                if let Some(total) = p.total_bytes {
                    let pct = (p.downloaded_bytes as f64 / total as f64 * 100.0).min(100.0);
                    print!("\rDownloading {}: {:.1}%", p.filename, pct);
                } else {
                    print!("\rDownloading {}: {} bytes", p.filename, p.downloaded_bytes);
                }
                let _ = std::io::stdout().flush();
            }))?;
            println!("\nModels ready: {}", st.ready);
            Ok(())
        }
    }
}
