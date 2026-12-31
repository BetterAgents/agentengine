//! Only explicit cleanup creates guards. Never adopt an existing lock, even
//! an empty one. Keep the new handle until its own name has been removed.
use super::{Problem, Result, checked, common, git, inventory, open_entry, real, same_entry};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Instant;

/// Only the single-command --clean process listens, just before taking
/// index.lock. The handlers store a number. All I/O stays on the main thread.
#[derive(Default)]
pub(super) struct Interrupt {
    #[cfg(unix)]
    signal: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    #[cfg(unix)]
    actions: Vec<signal_hook::SigId>,
}

impl Interrupt {
    fn listen(&mut self) -> Result<()> {
        #[cfg(unix)]
        for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
            let id = signal_hook::flag::register_usize(signal, self.signal.clone(), signal as usize).map_err(|e| {
                Problem::no(format!("cannot listen for interruptions: {e}"))
                    .fix("leave the build in place and try again later")
            })?;
            self.actions.push(id);
        }
        self.check()
    }

    pub(super) fn check(&self) -> Result<()> {
        #[cfg(unix)]
        {
            use signal_hook::consts::{SIGINT, SIGTERM};
            let name = match self.signal.load(std::sync::atomic::Ordering::Acquire) as i32 {
                SIGINT => "SIGINT",
                SIGTERM => "SIGTERM",
                _ => return Ok(()),
            };
            Err(Problem::no(format!("cleanup interrupted by {name}"))
                .fix("check the remaining build files before trying again"))
        }
        #[cfg(windows)]
        Ok(())
    }

    #[cfg(windows)]
    pub(super) fn output(&self, command: &mut Command, _: Instant) -> io::Result<Output> {
        command.output()
    }

    /// Command::output can block indefinitely on either pipe. Read one
    /// chunk per pipe at a time and check for cancellation between chunks.
    #[cfg(unix)]
    pub(super) fn output(&self, command: &mut Command, until: Instant) -> io::Result<Output> {
        use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
        use std::os::fd::AsFd;
        use std::os::unix::process::CommandExt;
        use std::process::Stdio;

        fn nonblocking(pipe: &Option<impl AsFd>) -> io::Result<()> {
            let fd = pipe.as_ref().ok_or_else(|| io::Error::other("missing Git pipe"))?;
            Ok(fcntl_setfl(fd, fcntl_getfl(fd)? | OFlags::NONBLOCK)?)
        }

        fn read(pipe: &mut Option<impl io::Read>, bytes: &mut Vec<u8>) -> io::Result<bool> {
            let Some(reader) = pipe else { return Ok(false) };
            let mut block = [0; 16384];
            match reader.read(&mut block) {
                Ok(0) => *pipe = None,
                Ok(n) => bytes.extend_from_slice(&block[..n]),
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => {
                    return Ok(false);
                }
                Err(e) => return Err(e),
            }
            Ok(true)
        }

        let proceed = || {
            if self.signal.load(std::sync::atomic::Ordering::Acquire) != 0 {
                return Err(io::Error::from(io::ErrorKind::Interrupted));
            }
            if Instant::now() >= until {
                return Err(io::Error::from(io::ErrorKind::TimedOut));
            }
            Ok(())
        };
        proceed()?;
        let child =
            command.process_group(0).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        let mut running = Running { child, reaped: false };
        let child = &mut running.child;
        nonblocking(&child.stdout)?;
        nonblocking(&child.stderr)?;
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        loop {
            proceed()?;
            let out = read(&mut child.stdout, &mut stdout)?;
            let err = read(&mut child.stderr, &mut stderr)?;
            if child.stdout.is_none()
                && child.stderr.is_none()
                && let Some(status) = child.try_wait()?
            {
                running.reaped = true;
                return Ok(Output { status, stdout, stderr });
            }
            if !out && !err {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
    }
}

/// Keep the group leader unreaped while any helper can still hold a pipe.
/// Until wait returns, its PID cannot have been recycled for another group.
#[cfg(unix)]
struct Running {
    child: std::process::Child,
    reaped: bool,
}

#[cfg(unix)]
impl Drop for Running {
    fn drop(&mut self) {
        use rustix::process::{Pid, Signal, kill_process_group};
        if !self.reaped {
            let group = Pid::from_child(&self.child);
            if group != Pid::INIT {
                let _ = kill_process_group(group, Signal::KILL);
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[cfg(unix)]
impl Drop for Interrupt {
    fn drop(&mut self) {
        // signal-hook chains prior handlers. Unregister removes our actions
        // without restoring default dispositions, so only do this at shutdown.
        for id in self.actions.drain(..) {
            signal_hook::low_level::unregister(id);
        }
    }
}

pub(super) struct Guard {
    path: PathBuf,
    file: Option<File>,
    #[cfg(unix)]
    parent: File,
}

fn busy(path: &Path) -> Problem {
    Problem::no(format!("cannot reserve {}", path.display()))
        .fix("check the lock and let Git and Cargo finish before trying again")
}

impl Guard {
    fn create(_parent: &File, path: PathBuf) -> Result<Self> {
        let fail = |e| Problem::file(&path, &e).fix("check the folder and let Git and Cargo finish first");
        #[cfg(unix)]
        let parent = _parent.try_clone().map_err(fail)?;
        #[cfg(unix)]
        let new = {
            use rustix::fs::{Mode, OFlags, openat};
            let name = path.file_name().ok_or_else(|| busy(&path))?;
            let flags = OFlags::CREATE | OFlags::EXCL | OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            openat(&parent, name, flags, Mode::RUSR | Mode::WUSR).map(File::from).map_err(io::Error::from)
        };
        #[cfg(windows)]
        let new = {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::*;
            // Windows closes this handle even on abrupt termination. Only
            // index.lock is ours unconditionally, once create_new succeeds.
            let index = path.ends_with("index.lock");
            File::options()
                .write(true)
                .create_new(true)
                .access_mode(FILE_READ_ATTRIBUTES | FILE_READ_DATA | FILE_WRITE_DATA | DELETE)
                .share_mode(if index { FILE_SHARE_READ } else { FILE_SHARE_READ | FILE_SHARE_WRITE })
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | if index { FILE_FLAG_DELETE_ON_CLOSE } else { 0 })
                .open(&path)
        };
        let file = new.map_err(|e| if e.kind() == io::ErrorKind::AlreadyExists { busy(&path) } else { fail(e) })?;
        Ok(Self {
            path,
            file: Some(file),
            #[cfg(unix)]
            parent,
        })
    }

    pub(super) fn cargo(parent: &File, path: PathBuf) -> Result<Self> {
        let mut guard = Self::create(parent, path)?;
        let file = guard.file.as_ref().ok_or_else(|| busy(&guard.path))?;
        if file.try_lock().is_err() {
            // Cargo might have locked our new file between create and lock.
            // It now owns this name. Leave it in place.
            guard.file.take();
            return Err(busy(&guard.path));
        }
        guard.verify()?;
        Ok(guard)
    }

    pub(super) fn verify(&self) -> Result<()> {
        let file = self.file.as_ref().ok_or_else(|| busy(&self.path))?;
        let held = file.metadata().map_err(|e| Problem::file(&self.path, &e))?;
        if held.len() != 0 {
            return Err(busy(&self.path));
        }
        #[cfg(windows)]
        if self.path.ends_with("index.lock") {
            // This handle denies both replacement and writes. Windows may
            // deny a second open by name while deletion is pending.
            return Ok(());
        }
        if !same_entry(&held, &checked(&self.path)?) {
            return Err(busy(&self.path));
        }
        Ok(())
    }

    fn unlink(&mut self) -> Result<()> {
        let Some(file) = self.file.take() else { return Ok(()) };
        let fail = |e| Problem::file(&self.path, &e).fix("check the lock left after cleanup");
        if file.metadata().map_err(fail)?.len() != 0 {
            return Err(busy(&self.path));
        }
        // On Unix, compare the name in the held parent to the still open
        // file. Windows deletes by handle and excludes replacement.
        #[cfg(unix)]
        let result = inventory::release(&self.parent, &self.path, &file);
        #[cfg(windows)]
        let result = if self.path.ends_with("index.lock") { Ok(()) } else { inventory::release(&file) };
        result.map_err(fail)
    }

    pub(super) fn release(mut self) -> Result<()> {
        self.unlink()
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.unlink();
    }
}

/// Git updates an index by exclusively creating index.lock alongside it.
/// Restrict this protocol to the ordinary index of this linked checkout.
pub(super) struct Index {
    admin: PathBuf,
    directory: File,
    index: inventory::Entry,
    guard: Guard,
}

fn unlocked(admin: &Path) -> Result<()> {
    let path = admin.join("locked");
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Problem::file(&path, &e)),
        Ok(_) => Err(Problem::no("the worktree or build changed during the check: the worktree is locked")
            .fix("choose another finished worktree")),
    }
}

fn admin(here: &Path, place: &Path) -> Result<PathBuf> {
    let unknown = || {
        Problem::no("cannot identify the linked worktree's Git index")
            .fix("check git worktree list and use the ordinary worktree index")
    };
    if std::env::var_os("GIT_INDEX_FILE").is_some() {
        return Err(unknown());
    }
    let common = common(here).ok_or_else(unknown)?;
    let dir = PathBuf::from(git(place, &["rev-parse", "--absolute-git-dir"])?);
    let index = PathBuf::from(git(place, &["rev-parse", "--path-format=absolute", "--git-path", "index"])?);
    if dir.parent() != Some(&common.join("worktrees"))
        || real(&dir).as_ref() != Some(&dir)
        || index != dir.join("index")
        || !checked(&index)?.is_file()
    {
        return Err(unknown());
    }
    let back = dir.join("gitdir");
    let data = checked(&back)?;
    if !data.is_file() {
        return Err(unknown());
    }
    let name = io::read_to_string(open_entry(&back, &data, false)?).map_err(|e| Problem::file(&back, &e))?;
    if real(Path::new(name.strip_suffix('\n').unwrap_or(&name))) != Some(place.join(".git")) {
        return Err(unknown());
    }
    unlocked(&dir)?;
    Ok(dir)
}

pub(super) fn available(here: &Path, place: &Path) -> bool {
    admin(here, place).is_ok_and(|dir| {
        fs::symlink_metadata(dir.join("index.lock")).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
    })
}

impl Index {
    pub(super) fn reserve(here: &Path, place: &Path, interrupt: &mut Interrupt) -> Result<Self> {
        let admin = admin(here, place)?;
        let directory = inventory::directory(&admin)?;
        interrupt.listen()?;
        let guard = Guard::create(&directory, admin.join("index.lock"))?;
        let path = admin.join("index");
        let index = inventory::Entry::new(&path, checked(&path)?)?;
        let held = Self { admin, directory, index, guard };
        held.verify()?;
        Ok(held)
    }

    pub(super) fn verify(&self) -> Result<()> {
        let held = self.directory.metadata().map_err(|e| Problem::file(&self.admin, &e))?;
        if !same_entry(&held, &checked(&self.admin)?) {
            return Err(busy(&self.admin));
        }
        self.guard.verify()?;
        let path = self.admin.join("index");
        self.index.verify(&path, &checked(&path)?)?;
        unlocked(&self.admin)
    }

    pub(super) fn release(self) -> Result<()> {
        self.guard.release()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn the_guarded_wait_drains_both_pipes_and_observes_its_deadline() {
        use std::time::Duration;
        let interrupt = Interrupt::default();
        let mut command = Command::new("sh");
        command.args(["-c", "head -c 262144 /dev/zero >&2 && head -c 262144 /dev/zero"]);
        let out = interrupt.output(&mut command, Instant::now() + Duration::from_secs(5)).unwrap();
        assert!(out.status.success());
        assert_eq!((out.stdout.len(), out.stderr.len()), (262144, 262144));

        let mut command = Command::new("sleep");
        command.arg("30");
        let error = interrupt.output(&mut command, Instant::now() + Duration::from_millis(50)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn an_exclusive_guard_leaves_on_unwind_and_allows_a_retry() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("index.lock");
        let parent = inventory::directory(root.path()).unwrap();
        let result = std::panic::catch_unwind(|| {
            let _guard = Guard::create(&parent, path.clone()).unwrap();
            assert!(Guard::create(&parent, path.clone()).is_err());
            panic!("interrupted check");
        });
        assert!(result.is_err() && !path.exists());
        Guard::create(&parent, path.clone()).unwrap().release().unwrap();
        assert!(!path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_replacement_lock_belongs_to_somebody_else_even_if_empty() {
        let root = tempfile::tempdir().unwrap();
        let parent = inventory::directory(root.path()).unwrap();
        let path = root.path().join("index.lock");
        let guard = Guard::create(&parent, path.clone()).unwrap();
        fs::rename(&path, root.path().join("moved")).unwrap();
        fs::write(&path, "").unwrap();
        assert!(guard.verify().is_err());
        assert!(guard.release().is_err());
        assert!(path.is_file() && root.path().join("moved").is_file());
    }

    #[cfg(windows)]
    #[test]
    fn closing_the_windows_handle_alone_releases_only_our_index_lock() {
        let root = tempfile::tempdir().unwrap();
        let parent = inventory::directory(root.path()).unwrap();
        let path = root.path().join("index.lock");
        let mut guard = Guard::create(&parent, path.clone()).unwrap();
        guard.verify().unwrap();
        let handle = guard.file.take().unwrap();
        drop(guard);
        assert!(Guard::create(&parent, path.clone()).is_err());
        assert!(fs::rename(&path, root.path().join("moved")).is_err());
        // Model process termination, which closes handles without running Drop.
        drop(handle);
        assert!(!path.exists());
        fs::write(&path, "held").unwrap();
        assert!(Guard::create(&parent, path.clone()).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "held");
    }
}
