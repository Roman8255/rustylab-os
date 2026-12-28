//! A folder held open. Everything is done by name inside it and no link is ever followed, so a
//! folder that somebody swaps for a link in the meantime (another computer on the share) cannot
//! lead anywhere else.

use std::ffi::{CStr, CString, OsStr, OsString};
use std::fs::File;
use std::io::{Error, ErrorKind, Result};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;

pub(super) struct Dir(OwnedFd);

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Kind {
    File,
    Dir,
    Link,
    Other,
}

#[derive(Clone, Copy)]
pub(super) struct Stat {
    pub kind: Kind,
    pub size: u64,
    pub mtime: i64,
    pub dev: u64,
}

const FOLDER: libc::c_int = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;

fn c(name: &OsStr) -> Result<CString> {
    CString::new(name.as_bytes()).map_err(|_| ErrorKind::InvalidInput.into())
}

/// One part of a path and nothing else.
fn part(name: &OsStr) -> Result<CString> {
    let b = name.as_bytes();
    if b.is_empty() || b == b"." || b == b".." || b.contains(&b'/') {
        return Err(ErrorKind::InvalidInput.into());
    }
    c(name)
}

fn ok(r: libc::c_int) -> Result<libc::c_int> {
    if r < 0 { Err(Error::last_os_error()) } else { Ok(r) }
}

impl Dir {
    fn from(fd: libc::c_int) -> Result<Dir> {
        // SAFETY: a descriptor that `open` just gave us and nobody else holds
        ok(fd).map(|fd| Dir(unsafe { OwnedFd::from_raw_fd(fd) }))
    }

    /// `path` has to be resolved already (`canonicalize`).
    pub fn open(path: &Path) -> Result<Dir> {
        let p = c(path.as_os_str())?;
        // SAFETY: a terminated string, and the result is checked
        Dir::from(unsafe { libc::open(p.as_ptr(), FOLDER) })
    }

    fn openat(&self, name: &CStr, flags: libc::c_int) -> Result<libc::c_int> {
        // SAFETY: our own open descriptor and a terminated string; the mode is only used with O_CREAT
        ok(unsafe { libc::openat(self.0.as_raw_fd(), name.as_ptr(), flags, 0o644 as libc::c_uint) })
    }

    /// The file system the folder is on.
    pub fn dev(&self) -> Result<u64> {
        use std::os::unix::fs::MetadataExt;
        Ok(File::from(self.0.try_clone()?).metadata()?.dev())
    }

    pub fn child(&self, name: &OsStr) -> Result<Dir> {
        Dir::from(self.openat(&part(name)?, FOLDER)?)
    }

    pub fn stat(&self, name: &OsStr) -> Result<Stat> {
        let name = part(name)?;
        let mut s = std::mem::MaybeUninit::<libc::stat>::uninit();
        // SAFETY: the buffer is written by `fstatat` before it is read
        let s = unsafe {
            ok(libc::fstatat(self.0.as_raw_fd(), name.as_ptr(), s.as_mut_ptr(), libc::AT_SYMLINK_NOFOLLOW))?;
            s.assume_init()
        };
        let kind = match s.st_mode & libc::S_IFMT {
            libc::S_IFREG => Kind::File,
            libc::S_IFDIR => Kind::Dir,
            libc::S_IFLNK => Kind::Link,
            _ => Kind::Other,
        };
        // the widths differ between systems
        #[allow(clippy::unnecessary_cast)]
        Ok(Stat { kind, size: s.st_size.max(0) as u64, mtime: s.st_mtime as i64, dev: s.st_dev as u64 })
    }

    /// The names in the folder, at most `most`; `true` when there are more.
    pub fn names(&self, most: usize) -> Result<(Vec<OsString>, bool)> {
        // a descriptor of its own, which `closedir` closes
        let fd = self.openat(c".", FOLDER)?;
        // SAFETY: the descriptor is ours and goes over to the stream
        let stream = unsafe { libc::fdopendir(fd) };
        if stream.is_null() {
            let e = Error::last_os_error();
            // SAFETY: `fdopendir` did not take it
            unsafe { libc::close(fd) };
            return Err(e);
        }
        let (mut names, mut more) = (Vec::new(), false);
        loop {
            // SAFETY: an open stream; the entry is copied before the next call
            let entry = unsafe { libc::readdir(stream) };
            if entry.is_null() {
                break;
            }
            // SAFETY: `d_name` is terminated
            let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
            if name == b"." || name == b".." {
                continue;
            }
            if names.len() == most {
                more = true;
                break;
            }
            names.push(OsString::from_vec(name.to_vec()));
        }
        // SAFETY: opened above, not used again
        unsafe { libc::closedir(stream) };
        Ok((names, more))
    }

    /// A regular file, to read.
    pub fn open_file(&self, name: &OsStr) -> Result<File> {
        // without O_NONBLOCK a pipe put in its place would hold us forever
        let fd = self.openat(&part(name)?, libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)?;
        // SAFETY: a descriptor that `openat` just gave us
        let f = unsafe { File::from_raw_fd(fd) };
        if f.metadata()?.is_file() { Ok(f) } else { Err(ErrorKind::InvalidInput.into()) }
    }

    /// A file that was not there before.
    pub fn create(&self, name: &OsStr) -> Result<File> {
        let fd = self.openat(&part(name)?, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC)?;
        // SAFETY: as above
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    pub fn mkdir(&self, name: &OsStr) -> Result<()> {
        let name = part(name)?;
        // SAFETY: our descriptor and a terminated string
        ok(unsafe { libc::mkdirat(self.0.as_raw_fd(), name.as_ptr(), 0o755) }).map(drop)
    }

    /// Removes a file, a link (not what it points to) or an empty folder.
    pub fn unlink(&self, name: &OsStr, folder: bool) -> Result<()> {
        let name = part(name)?;
        // SAFETY: as above
        ok(unsafe { libc::unlinkat(self.0.as_raw_fd(), name.as_ptr(), if folder { libc::AT_REMOVEDIR } else { 0 }) }).map(drop)
    }

    /// Moves `from` here into `to_dir`. Never writes over anything that is there.
    pub fn rename_new(&self, from: &OsStr, to_dir: &Dir, to: &OsStr) -> Result<()> {
        let (a, b) = (part(from)?, part(to)?);
        let (fa, fb) = (self.0.as_raw_fd(), to_dir.0.as_raw_fd());
        // SAFETY: two open descriptors and two terminated strings
        #[cfg(target_os = "linux")]
        let r = unsafe { libc::syscall(libc::SYS_renameat2, fa, a.as_ptr(), fb, b.as_ptr(), 1 as libc::c_uint /* RENAME_NOREPLACE */) } as libc::c_int;
        #[cfg(target_vendor = "apple")]
        let r = unsafe { libc::renameatx_np(fa, a.as_ptr(), fb, b.as_ptr(), libc::RENAME_EXCL) };
        #[cfg(not(any(target_os = "linux", target_vendor = "apple")))]
        let r = -1;
        let Err(e) = ok(r) else { return Ok(()) };
        // some file systems (FUSE ones) cannot do it in one step: look, then move
        if cfg!(any(target_os = "linux", target_vendor = "apple")) && !matches!(e.raw_os_error(), Some(libc::EINVAL | libc::ENOSYS | libc::ENOTSUP)) {
            return Err(e);
        }
        match to_dir.stat(to) {
            Ok(_) => Err(ErrorKind::AlreadyExists.into()),
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
            // SAFETY: as above
            Err(_) => ok(unsafe { libc::renameat(fa, a.as_ptr(), fb, b.as_ptr()) }).map(drop),
        }
    }
}

/// (size, free for us) of the file system a folder is on.
pub(super) fn space(path: &Path) -> Option<(u64, u64)> {
    let p = c(path.as_os_str()).ok()?;
    let mut s = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: the buffer is written by `statvfs` before it is read
    let s = unsafe {
        ok(libc::statvfs(p.as_ptr(), s.as_mut_ptr())).ok()?;
        s.assume_init()
    };
    #[allow(clippy::unnecessary_cast)]
    let unit = s.f_frsize as u64;
    #[allow(clippy::unnecessary_cast)]
    Some((unit.saturating_mul(s.f_blocks as u64), unit.saturating_mul(s.f_bavail as u64)))
}
