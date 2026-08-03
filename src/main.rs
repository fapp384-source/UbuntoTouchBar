mod backlight;
mod config;
mod display;
mod input;
mod render;
mod terminal;

use anyhow::{Context, Result};
use backlight::Backlight;
use config::Config;
use display::DrmDisplay;
use parking_lot::Mutex;
use render::Renderer;
use signal_hook::consts::{SIGINT, SIGTERM};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use terminal::{now_seconds, spawn_login_supervisor, TerminalRuntime, TerminalState};

struct Cli {
    config_path: PathBuf,
    check_only: bool,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("touchbar-terminal: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = parse_cli()?;
    let config = Config::load(&cli.config_path)?;
    ensure_root()?;
    ensure_user_exists(&config.username)?;

    if cli.check_only {
        run_hardware_check()?;
        return Ok(());
    }

    let running = Arc::new(AtomicBool::new(true));
    signal_hook::flag::register(SIGTERM, running.clone()).context("register SIGTERM")?;
    signal_hook::flag::register(SIGINT, running.clone()).context("register SIGINT")?;

    let dirty = Arc::new(AtomicBool::new(true));
    let activity = Arc::new(AtomicU64::new(now_seconds()));
    let backlight = Backlight::discover(config.brightness);
    backlight.wake();

    let mut display = open_display_with_retry(&running, &dirty)?;
    eprintln!("Touch Bar DRM display: {} ({}x{})", display.card_path().display(), display.width, display.height);

    let font_bytes = load_font(&config.font_path)?;
    let renderer = Renderer::new(&font_bytes, config.font_size, config.controls_width)?;
    let cols = renderer.terminal_cols(display.width);
    let state = Arc::new(Mutex::new(TerminalState::new(config.terminal_rows, cols, config.scrollback_rows)));
    let writer: terminal::SharedWriter = Arc::new(Mutex::new(None));
    let runtime = TerminalRuntime { writer: writer.clone() };

    let _login_thread = spawn_login_supervisor(config.clone(), cols, state.clone(), writer.clone(),
        running.clone(), dirty.clone());
    let _input_thread = input::spawn_input_manager(writer.clone(), state.clone(), running.clone(), dirty.clone(),
        activity.clone(), backlight.clone(), display.width, renderer.controls_width(display.width), config.rescan_seconds);

    let mut last_frame = Instant::now() - Duration::from_secs(1);
    let mut last_power_state = 0_u8;
    while running.load(Ordering::Acquire) {
        let idle = now_seconds().saturating_sub(activity.load(Ordering::Relaxed));
        let desired_power = if config.idle_off_seconds > 0 && idle >= config.idle_off_seconds { 2 }
            else if config.idle_dim_seconds > 0 && idle >= config.idle_dim_seconds { 1 } else { 0 };
        if desired_power != last_power_state {
            match desired_power { 2 => backlight.off(), 1 => backlight.dim(), _ => backlight.wake() }
            last_power_state = desired_power;
        }

        if dirty.swap(false, Ordering::AcqRel) || last_frame.elapsed() >= Duration::from_secs(1) {
            {
                let st = state.lock();
                renderer.render(&mut display.canvas, display.width, display.height, &st);
            }
            if let Err(error) = display.flush() {
                eprintln!("display flush error: {error:#}");
                dirty.store(true, Ordering::Release);
            }
            last_frame = Instant::now();
        }
        thread::sleep(Duration::from_millis(16));
    }

    runtime.send(&[4], &activity, &dirty);
    backlight.off();
    drop(writer);
    Ok(())
}

fn parse_cli() -> Result<Cli> {
    let mut config_path = PathBuf::from("/etc/touchbar-terminal/config.toml");
    let mut check_only = false;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if arg == std::ffi::OsStr::new("--config") {
            let path = args.next().context("--config requires a path")?;
            config_path = PathBuf::from(path);
        } else if arg == std::ffi::OsStr::new("--check") {
            check_only = true;
        } else if arg == std::ffi::OsStr::new("--help") || arg == std::ffi::OsStr::new("-h") {
            println!("Usage: touchbar-terminal [--config PATH] [--check]");
            std::process::exit(0);
        } else {
            anyhow::bail!("unknown argument {:?}", arg);
        }
    }
    Ok(Cli { config_path, check_only })
}

fn run_hardware_check() -> Result<()> {
    let display = DrmDisplay::open().context("Touch Bar DRM check failed")?;
    let probe = input::probe_devices().context("input-device check failed")?;
    println!("Touch Bar display: {} ({}x{})", display.card_path().display(), display.width, display.height);
    for device in probe.touchbars { println!("Touch input: {device}"); }
    for device in probe.keyboards { println!("Keyboard: {device}"); }
    println!("Hardware check passed.");
    Ok(())
}

fn ensure_root() -> Result<()> {
    anyhow::ensure!(unsafe { libc::geteuid() } == 0,
        "must run as root: DRM, evdev and /bin/login require privileged access");
    Ok(())
}

fn ensure_user_exists(username: &str) -> Result<()> {
    let status = std::process::Command::new("/usr/bin/id").arg("-u").arg(username).status()
        .context("failed to run id")?;
    anyhow::ensure!(status.success(), "configured user {username:?} does not exist");
    Ok(())
}

fn load_font(configured: &str) -> Result<Vec<u8>> {
    let candidates = [
        Path::new(configured),
        Path::new("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"),
        Path::new("/usr/share/fonts/truetype/freefont/FreeMono.ttf"),
    ];
    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) { return Ok(bytes); }
    }
    anyhow::bail!("no usable monospace TTF font found")
}

fn open_display_with_retry(running: &Arc<AtomicBool>, dirty: &Arc<AtomicBool>) -> Result<DrmDisplay> {
    let mut last_error = None;
    for _ in 0..30 {
        match DrmDisplay::open() {
            Ok(display) => return Ok(display),
            Err(error) => last_error = Some(error),
        }
        if !running.load(Ordering::Acquire) { break; }
        dirty.store(true, Ordering::Release);
        thread::sleep(Duration::from_secs(1));
    }
    Err(last_error.unwrap_or_else(|| anyhow::anyhow!("Touch Bar display unavailable")))
}
