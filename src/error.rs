use std::env;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

/// Lightweight application-wide error type across daemon and GUI modes.
#[derive(Debug)]
pub enum AppError {
    Windows(windows::core::Error),
    Io(std::io::Error),
    TomlDe(toml::de::Error),
    TomlSer(toml::ser::Error),
    Desktop(String),
    Player(String),
    Bar(String),
    Launcher(String),
    Tray(String),
    Gui(String),
    Config(String),
}

pub type Result<T> = std::result::Result<T, AppError>;

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Windows(err) => write!(f, "Win32 API error: {err}"),
            Self::Io(err) => write!(f, "I/O error: {err}"),
            Self::TomlDe(err) => write!(f, "TOML parse error: {err}"),
            Self::TomlSer(err) => write!(f, "TOML serialize error: {err}"),
            Self::Desktop(msg) => write!(f, "Desktop integration error: {msg}"),
            Self::Player(msg) => write!(f, "Video engine error: {msg}"),
            Self::Bar(msg) => write!(f, "Top Bar error: {msg}"),
            Self::Launcher(msg) => write!(f, "Quick Launcher error: {msg}"),
            Self::Tray(msg) => write!(f, "System Tray error: {msg}"),
            Self::Gui(msg) => write!(f, "Settings GUI error: {msg}"),
            Self::Config(msg) => write!(f, "Config error: {msg}"),
        }
    }
}

impl std::error::Error for AppError {}

impl From<windows::core::Error> for AppError {
    fn from(value: windows::core::Error) -> Self {
        Self::Windows(value)
    }
}

impl From<std::io::Error> for AppError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<toml::de::Error> for AppError {
    fn from(value: toml::de::Error) -> Self {
        Self::TomlDe(value)
    }
}

impl From<toml::ser::Error> for AppError {
    fn from(value: toml::ser::Error) -> Self {
        Self::TomlSer(value)
    }
}

static LOG_LOCK: Mutex<()> = Mutex::new(());

fn log_file_path() -> Option<PathBuf> {
    let profile = env::var_os("USERPROFILE")?;
    let mut path = PathBuf::from(profile);
    path.push(".config");
    path.push("lumedesk");
    path.push("lumedesk.log");
    Some(path)
}

/// Resets the diagnostic log file on daemon startup so it stays tiny (< 8 KB).
pub fn init_log(mode: &str) {
    let _guard = LOG_LOCK.lock();
    if let Some(path) = log_file_path() {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(&path, format!("[LumeDesk:{mode}] Session started\r\n"));
    }
}

/// Emits a diagnostic line to `OutputDebugStringW` and `%USERPROFILE%\.config\lumedesk\lumedesk.log`.
pub fn debug_log(message: &str) {
    use windows::Win32::System::Diagnostics::Debug::OutputDebugStringW;
    use windows::core::PCWSTR;

    let line = format!("[LumeDesk] {message}\r\n");
    let mut wide: Vec<u16> = line.encode_utf16().collect();
    wide.push(0);
    // SAFETY: `wide` is null-terminated and lives for the duration of the Win32 call.
    unsafe {
        OutputDebugStringW(PCWSTR(wide.as_ptr()));
    }

    let _guard = LOG_LOCK.lock();
    if let Some(path) = log_file_path() {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
            let _ = file.write_all(line.as_bytes());
        }
    }
}

/// Shows a native Win32 error box so fatal startup issues never fail silently.
pub fn show_error_dialog(message: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    use windows::core::{PCWSTR, w};

    let mut body: Vec<u16> = message.encode_utf16().collect();
    body.push(0);
    // SAFETY: `body` is a valid null-terminated UTF-16 string.
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(body.as_ptr()),
            w!("LumeDesk"),
            MB_OK | MB_ICONERROR,
        );
    }
}
