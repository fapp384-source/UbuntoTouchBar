use crate::config::Config;
use anyhow::{Context, Result};
use parking_lot::Mutex;
use portable_pty::{native_pty_system, CommandBuilder, PtySize, PtySystem};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

pub type SharedWriter = Arc<Mutex<Option<Box<dyn Write + Send>>>>;

pub struct TerminalState {
    pub parser: vt100::Parser,
    pub row_offset: u16,
    pub following: bool,
    pub session_alive: bool,
    pub status: String,
    rows: u16,
    visible_rows: u16,
}

impl TerminalState {
    pub fn new(rows: u16, cols: u16, scrollback: usize) -> Self {
        Self {
            parser: vt100::Parser::new(rows, cols, scrollback),
            row_offset: 0,
            following: true,
            session_alive: false,
            status: "Starting secure Ubuntu login…".to_string(),
            rows,
            visible_rows: 2,
        }
    }

    pub fn reset(&mut self, rows: u16, cols: u16, scrollback: usize) {
        self.parser = vt100::Parser::new(rows, cols, scrollback);
        self.rows = rows;
        self.row_offset = 0;
        self.following = true;
        self.session_alive = false;
    }

    pub fn process(&mut self, bytes: &[u8]) {
        self.parser.process(bytes);
        if self.following {
            self.follow_cursor();
        }
    }

    pub fn follow_cursor(&mut self) {
        self.parser.screen_mut().set_scrollback(0);
        let (cursor_row, _) = self.parser.screen().cursor_position();
        self.row_offset = cursor_row.saturating_sub(self.visible_rows.saturating_sub(1));
        self.row_offset = self.row_offset.min(self.rows.saturating_sub(self.visible_rows));
        self.following = true;
    }

    pub fn scroll_up(&mut self) {
        self.following = false;
        if self.row_offset > 0 {
            self.row_offset = self.row_offset.saturating_sub(self.visible_rows);
        } else {
            let current = self.parser.screen().scrollback();
            self.parser.screen_mut().set_scrollback(current.saturating_add(self.visible_rows as usize));
        }
    }

    pub fn scroll_down(&mut self) {
        let current = self.parser.screen().scrollback();
        if current > 0 {
            self.parser.screen_mut().set_scrollback(current.saturating_sub(self.visible_rows as usize));
            return;
        }
        let max = self.rows.saturating_sub(self.visible_rows);
        self.row_offset = (self.row_offset + self.visible_rows).min(max);
        if self.row_offset >= max {
            self.follow_cursor();
        }
    }
}

pub struct TerminalRuntime {
    pub writer: SharedWriter,
}

impl TerminalRuntime {
    pub fn send(&self, bytes: &[u8], activity: &AtomicU64, dirty: &AtomicBool) {
        if let Some(writer) = self.writer.lock().as_mut() {
            if writer.write_all(bytes).and_then(|_| writer.flush()).is_ok() {
                activity.store(now_seconds(), Ordering::Relaxed);
                dirty.store(true, Ordering::Release);
            }
        }
    }
}

pub fn spawn_login_supervisor(
    config: Config,
    cols: u16,
    state: Arc<Mutex<TerminalState>>,
    writer: SharedWriter,
    running: Arc<AtomicBool>,
    dirty: Arc<AtomicBool>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        while running.load(Ordering::Acquire) {
            if let Err(error) = run_login_once(&config, cols, &state, &writer, &running, &dirty) {
                let mut st = state.lock();
                st.session_alive = false;
                st.status = format!("Login session error: {error:#}");
                dirty.store(true, Ordering::Release);
            }
            *writer.lock() = None;
            if running.load(Ordering::Acquire) {
                thread::sleep(Duration::from_secs(1));
            }
        }
    })
}

fn run_login_once(
    config: &Config,
    cols: u16,
    state: &Arc<Mutex<TerminalState>>,
    writer_slot: &SharedWriter,
    running: &Arc<AtomicBool>,
    dirty: &Arc<AtomicBool>,
) -> Result<()> {
    {
        let mut st = state.lock();
        st.reset(config.terminal_rows, cols, config.scrollback_rows);
        st.status = format!("Unlock {} with Ubuntu password", config.username);
    }
    dirty.store(true, Ordering::Release);

    let pty_system = native_pty_system();
    let pair = pty_system.openpty(PtySize {
        rows: config.terminal_rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    }).context("failed to create PTY")?;

    let mut command = CommandBuilder::new(&config.login_program);
    command.arg(&config.username);
    command.env_clear();
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    command.env("LANG", "C.UTF-8");
    command.env("PATH", "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin");

    let mut child = pair.slave.spawn_command(command).context("failed to spawn /bin/login")?;
    drop(pair.slave);

    let mut reader = pair.master.try_clone_reader().context("failed to clone PTY reader")?;
    let writer = pair.master.take_writer().context("failed to take PTY writer")?;
    *writer_slot.lock() = Some(writer);
    {
        let mut st = state.lock();
        st.session_alive = true;
        st.status.clear();
    }
    dirty.store(true, Ordering::Release);

    let mut buffer = [0_u8; 8192];
    let mut read_error = None;
    while running.load(Ordering::Acquire) {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                state.lock().process(&buffer[..count]);
                dirty.store(true, Ordering::Release);
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => {
                read_error = Some(error);
                break;
            }
        }
    }

    // Drop the PTY writer before waiting so a broken reader cannot leave an
    // authenticated shell or login process orphaned behind the supervisor.
    *writer_slot.lock() = None;
    if !running.load(Ordering::Acquire)
        || read_error.as_ref().is_some_and(|error| error.raw_os_error() != Some(libc::EIO))
    {
        let _ = child.kill();
    }
    let _ = child.wait();
    if let Some(error) = read_error {
        // Linux PTY masters commonly report EIO when the final slave closes.
        if error.raw_os_error() != Some(libc::EIO) {
            return Err(error).context("PTY read failed");
        }
    }
    {
        let mut st = state.lock();
        st.session_alive = false;
        st.status = "Session ended — restarting secure login…".to_string();
    }
    dirty.store(true, Ordering::Release);
    Ok(())
}

pub fn now_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
