use std::cell::RefCell;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use anyhow::Context;
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};

/// Events emitted by the background PTY reader thread.
pub enum PtyEvent {
    Output(Vec<u8>),
    Exited,
}

/// Locate a usable `bash` executable without consulting `NEWTERM_SHELL`.
///
/// On Windows, prefers Git Bash / MSYS2 bash before falling back to `"bash"` so
/// the broken WSL shim on `PATH` does not intercept launches.
pub fn find_bash_executable() -> PathBuf {
    #[cfg(windows)]
    {
        let candidates = [
            r"C:\Program Files\Git\bin\bash.exe",
            r"C:\Program Files\Git\usr\bin\bash.exe",
            r"C:\Program Files (x86)\Git\bin\bash.exe",
            r"C:\msys64\usr\bin\bash.exe",
        ];
        for path in candidates {
            let candidate = PathBuf::from(path);
            if candidate.is_file() {
                return candidate;
            }
        }

        if let Ok(output) = Command::new("git").arg("--exec-path").output()
            && output.status.success()
        {
            let exec_path = String::from_utf8_lossy(&output.stdout);
            let exec_dir = PathBuf::from(exec_path.trim());
            if let Some(git_root) = exec_dir.parent().and_then(|p| p.parent()) {
                let git_bash = git_root.join("bin").join("bash.exe");
                if git_bash.is_file() {
                    return git_bash;
                }
            }
        }

        PathBuf::from("bash")
    }

    #[cfg(not(windows))]
    {
        for path in ["/bin/bash", "/usr/bin/bash"] {
            let candidate = PathBuf::from(path);
            if candidate.is_file() {
                return candidate;
            }
        }
        PathBuf::from("bash")
    }
}

/// Locate an installed PowerShell executable (`pwsh` or Windows PowerShell).
pub fn find_powershell() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let candidates = [
            r"C:\Program Files\PowerShell\7\pwsh.exe",
            r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
        ];
        for path in candidates {
            let candidate = PathBuf::from(path);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        if let Some(found) = find_in_path(&["pwsh.exe", "powershell.exe"]) {
            return Some(found);
        }
        Some(PathBuf::from("powershell.exe"))
    }

    #[cfg(not(windows))]
    {
        for path in ["/usr/bin/pwsh", "/usr/local/bin/pwsh", "/opt/homebrew/bin/pwsh"] {
            let candidate = PathBuf::from(path);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        find_in_path(&["pwsh"])
    }
}

fn find_in_path(names: &[&str]) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        for name in names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Active pseudo-terminal session hosting an interactive `bash` child process.
pub struct PtySession {
    master: Box<dyn MasterPty + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    writer: Rc<RefCell<Box<dyn Write + Send>>>,
    rx: mpsc::Receiver<PtyEvent>,
    pending: Arc<AtomicUsize>,
    wake_pending: Arc<AtomicBool>,
}

impl PtySession {
    /// Spawn an interactive `bash` session inside a new PTY of the given dimensions.
    #[cfg(test)]
    pub fn spawn(
        cols: u16,
        rows: u16,
        cell_w_px: u16,
        cell_h_px: u16,
        on_event: impl FnMut() + Send + 'static,
    ) -> anyhow::Result<Self> {
        Self::spawn_in_dir(cols, rows, cell_w_px, cell_h_px, None, on_event)
    }

    /// Spawn an interactive shell session in the specified working directory (falling back
    /// to the process's current directory when `cwd` is `None`).
    #[cfg(test)]
    pub fn spawn_in_dir(
        cols: u16,
        rows: u16,
        cell_w_px: u16,
        cell_h_px: u16,
        cwd: Option<&std::path::Path>,
        on_event: impl FnMut() + Send + 'static,
    ) -> anyhow::Result<Self> {
        Self::spawn_with_shell(cols, rows, cell_w_px, cell_h_px, cwd, None, on_event)
    }

    /// Spawn an interactive shell session using `shell` (overridden by `NEWTERM_SHELL` when set,
    /// or falling back to `find_bash_executable()`).
    pub fn spawn_with_shell(
        cols: u16,
        rows: u16,
        cell_w_px: u16,
        cell_h_px: u16,
        cwd: Option<&std::path::Path>,
        shell: Option<&std::path::Path>,
        on_event: impl FnMut() + Send + 'static,
    ) -> anyhow::Result<Self> {
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: cell_w_px,
                pixel_height: cell_h_px,
            })
            .context("failed to open PTY")?;

        let shell_path = if let Ok(env_shell) = std::env::var("NEWTERM_SHELL")
            && !env_shell.trim().is_empty()
        {
            PathBuf::from(env_shell)
        } else if let Some(explicit) = shell
            && !explicit.as_os_str().is_empty()
        {
            explicit.to_path_buf()
        } else {
            find_bash_executable()
        };

        let mut cmd = CommandBuilder::new(&shell_path);
        if is_bash_executable(&shell_path) {
            if let Some(rcfile) = write_bash_rcfile() {
                cmd.arg("--rcfile");
                cmd.arg(rcfile.to_string_lossy().replace('\\', "/"));
            }
            cmd.arg("-i");
        } else if is_powershell_executable(&shell_path) {
            cmd.arg("-NoLogo");
            cmd.arg("-NoExit");
            cmd.arg("-Command");
            cmd.arg(POWERSHELL_PROMPT_INIT);
        } else if is_posix_interactive_shell(&shell_path) {
            cmd.arg("-i");
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        if let Some(dir) = cwd {
            cmd.cwd(dir);
        } else if let Ok(dir) = std::env::current_dir() {
            cmd.cwd(dir);
        }

        let mut child = pair
            .slave
            .spawn_command(cmd)
            .with_context(|| format!("failed to spawn {}", shell_path.display()))?;
        let killer = child.clone_killer();
        drop(pair.slave);

        let mut reader = pair
            .master
            .try_clone_reader()
            .context("failed to clone PTY reader")?;
        let writer = pair
            .master
            .take_writer()
            .context("failed to take PTY writer")?;

        let (tx, rx) = mpsc::channel();
        let pending = Arc::new(AtomicUsize::new(0));
        let wake_pending = Arc::new(AtomicBool::new(false));
        let exited_sent = Arc::new(AtomicBool::new(false));
        let on_event: Arc<Mutex<Box<dyn FnMut() + Send>>> =
            Arc::new(Mutex::new(Box::new(on_event)));

        let reader_tx = tx.clone();
        let reader_pending = Arc::clone(&pending);
        let reader_wake = Arc::clone(&wake_pending);
        let reader_exited = Arc::clone(&exited_sent);
        let reader_cb = Arc::clone(&on_event);

        std::thread::Builder::new()
            .name("pty-reader".to_owned())
            .spawn(move || {
                let mut buf = [0u8; 4096];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) | Err(_) => {
                            if !reader_exited.swap(true, Ordering::SeqCst) {
                                queue_event(
                                    &reader_tx,
                                    PtyEvent::Exited,
                                    &reader_pending,
                                    &reader_wake,
                                    &reader_cb,
                                );
                            }
                            break;
                        }
                        Ok(n) => {
                            if !queue_event(
                                &reader_tx,
                                PtyEvent::Output(buf[..n].to_vec()),
                                &reader_pending,
                                &reader_wake,
                                &reader_cb,
                            ) {
                                break;
                            }
                        }
                    }
                }
            })
            .context("failed to spawn PTY reader thread")?;

        let waiter_pending = Arc::clone(&pending);
        let waiter_wake = Arc::clone(&wake_pending);
        let waiter_exited = Arc::clone(&exited_sent);
        let waiter_cb = Arc::clone(&on_event);

        std::thread::Builder::new()
            .name("pty-waiter".to_owned())
            .spawn(move || {
                let _ = child.wait();
                // Allow ConPTY a brief window to flush final output bytes before emitting Exited.
                std::thread::sleep(Duration::from_millis(50));
                if !waiter_exited.swap(true, Ordering::SeqCst) {
                    queue_event(
                        &tx,
                        PtyEvent::Exited,
                        &waiter_pending,
                        &waiter_wake,
                        &waiter_cb,
                    );
                }
            })
            .context("failed to spawn PTY waiter thread")?;

        Ok(Self {
            master: pair.master,
            killer,
            writer: Rc::new(RefCell::new(writer)),
            rx,
            pending,
            wake_pending,
        })
    }

    /// Return a shared handle to the PTY writer for synchronous VT response callbacks.
    pub fn writer_handle(&self) -> Rc<RefCell<Box<dyn Write + Send>>> {
        Rc::clone(&self.writer)
    }

    /// Write raw bytes to the PTY input stream.
    pub fn write_all(&self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        if let Ok(mut writer) = self.writer.try_borrow_mut() {
            let _ = writer.write_all(data);
            let _ = writer.flush();
        }
    }

    /// Non-blocking poll for PTY output or exit events.
    pub fn try_recv(&self) -> Result<PtyEvent, mpsc::TryRecvError> {
        let res = self.rx.try_recv();
        if res.is_ok() {
            self.pending.fetch_sub(1, Ordering::SeqCst);
        }
        res
    }

    /// Release the in-flight wakeup token after a frame has painted, and return
    /// `true` if unread PTY events are already waiting so the caller should
    /// schedule another wakeup.
    pub fn release_wake_and_should_rewake(&self) -> bool {
        self.wake_pending.store(false, Ordering::SeqCst);
        self.pending.load(Ordering::SeqCst) > 0 && !self.wake_pending.swap(true, Ordering::SeqCst)
    }

    /// Resize the underlying PTY to match the terminal grid and cell pixel size.
    pub fn resize(&self, cols: u16, rows: u16, cell_w_px: u16, cell_h_px: u16) {
        let _ = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: cell_w_px,
            pixel_height: cell_h_px,
        });
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        let _ = self.killer.kill();
    }
}

fn queue_event(
    tx: &mpsc::Sender<PtyEvent>,
    ev: PtyEvent,
    pending: &AtomicUsize,
    wake_pending: &AtomicBool,
    on_event: &Mutex<Box<dyn FnMut() + Send>>,
) -> bool {
    pending.fetch_add(1, Ordering::SeqCst);
    if tx.send(ev).is_err() {
        pending.fetch_sub(1, Ordering::SeqCst);
        return false;
    }
    if !wake_pending.swap(true, Ordering::SeqCst)
        && let Ok(mut cb) = on_event.lock()
    {
        cb();
    }
    true
}

const POWERSHELL_PROMPT_INIT: &str = r#"function global:prompt { $ec = if ($?) { 0 } else { 1 }; $p = (Get-Location).Path -replace '\\', '/'; "$([char]27)]133;D;$ec$([char]7)$([char]27)]7;file://$env:COMPUTERNAME/$p$([char]7)$([char]27)]133;A$([char]7)" }"#;

fn is_bash_executable(path: &std::path::Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name.eq_ignore_ascii_case("bash") || name.eq_ignore_ascii_case("bash.exe")
        })
}

fn is_powershell_executable(path: &std::path::Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name.eq_ignore_ascii_case("powershell")
                || name.eq_ignore_ascii_case("powershell.exe")
                || name.eq_ignore_ascii_case("pwsh")
                || name.eq_ignore_ascii_case("pwsh.exe")
        })
}

fn is_posix_interactive_shell(path: &std::path::Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            let stem = name.strip_suffix(".exe").unwrap_or(name);
            matches!(
                stem.to_ascii_lowercase().as_str(),
                "bash" | "zsh" | "sh" | "fish" | "dash" | "ksh"
            )
        })
}

fn write_bash_rcfile() -> Option<PathBuf> {
    let rcfile = std::env::temp_dir().join("newterm-bashrc.sh");
    let contents = concat!(
        "[ -f /etc/bash.bashrc ] && . /etc/bash.bashrc\n",
        "[ -f \"$HOME/.bashrc\" ] && . \"$HOME/.bashrc\"\n",
        // `--rcfile` skips login-shell startup files, so source the first of
        // ~/.bash_profile, ~/.bash_login, ~/.profile (bash's login order) ourselves.
        "for __newterm_rc in \"$HOME/.bash_profile\" \"$HOME/.bash_login\" \"$HOME/.profile\"; do\n",
        "  if [ -f \"$__newterm_rc\" ]; then . \"$__newterm_rc\"; break; fi\n",
        "done\n",
        "unset __newterm_rc\n",
        "PS1=''\n",
        "PS0=$'\\033]133;C\\007'\n",
        "PROMPT_COMMAND='__newterm_ec=$?; printf \"\\033]133;D;%d\\007\\033]7;file://%s%s\\007\\033]133;A\\007\" \"$__newterm_ec\" \"${HOSTNAME:-localhost}\" \"$PWD\"'\n",
        "bind 'set show-all-if-unmodified on' 2>/dev/null\n",
    );
    write_rcfile_atomically(&rcfile, contents.as_bytes()).ok()?;
    Some(rcfile)
}

pub(crate) fn write_rcfile_atomically(path: &std::path::Path, contents: &[u8]) -> std::io::Result<()> {
    static NEXT_FILE: AtomicUsize = AtomicUsize::new(0);

    let (temp_path, mut file) = loop {
        let name = format!(
            "newterm-bashrc-{}-{}.tmp",
            std::process::id(),
            NEXT_FILE.fetch_add(1, Ordering::Relaxed)
        );
        let temp_path = path.with_file_name(name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)
        {
            Ok(file) => break (temp_path, file),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    };

    let result = file.write_all(contents);
    drop(file);
    let result = result.and_then(|()| std::fs::rename(&temp_path, path));
    if result.is_err() {
        let _ = std::fs::remove_file(temp_path);
    }
    result
}
