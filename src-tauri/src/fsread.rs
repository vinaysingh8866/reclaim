//! Low-level directory listing.
//!
//! On macOS we use `getattrlistbulk(2)`, which returns the name, type, inode,
//! link count and allocated size for a whole batch of entries in a single
//! syscall. That avoids a separate `lstat` per file, which is where most of the
//! time goes in a naive `read_dir` + `metadata` walk.

use std::io;
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EntryKind {
    File,
    Dir,
    Symlink,
    Other,
}

#[derive(Debug)]
pub struct Entry {
    /// Empty unless the `keep_name` filter passed to `list` asked for it.
    pub name: Box<str>,
    pub kind: EntryKind,
    /// Allocated bytes on disk (all forks), like `du`.
    pub size: u64,
    pub ino: u64,
    pub nlink: u32,
    pub mount_point: bool,
    /// For directories: number of entries inside, if the filesystem reports it.
    pub entry_count: Option<u32>,
}

pub use imp::{list, DirFd};

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use std::cell::RefCell;
    use std::ffi::CString;
    use std::mem::size_of;
    use std::os::unix::ffi::OsStrExt;
    use std::ptr::read_unaligned;

    const ATTR_CMN_NAME: u32 = 0x0000_0001;
    const ATTR_CMN_OBJTYPE: u32 = 0x0000_0008;
    const ATTR_CMN_FILEID: u32 = 0x0200_0000;
    const ATTR_CMN_ERROR: u32 = 0x2000_0000;
    const ATTR_CMN_RETURNED_ATTRS: u32 = 0x8000_0000;
    const ATTR_DIR_ENTRYCOUNT: u32 = 0x0000_0002;
    const ATTR_DIR_MOUNTSTATUS: u32 = 0x0000_0004;
    const DIR_MNTSTATUS_MNTPOINT: u32 = 0x0000_0001;
    const ATTR_FILE_LINKCOUNT: u32 = 0x0000_0001;
    const ATTR_FILE_ALLOCSIZE: u32 = 0x0000_0004;

    const VREG: u32 = 1;
    const VDIR: u32 = 2;
    const VLNK: u32 = 5;

    // 128 KiB per thread, reused across calls. u64 for alignment.
    thread_local! {
        static BUF: RefCell<Vec<u64>> = RefCell::new(vec![0u64; 16 * 1024]);
    }

    const OPEN_FLAGS: libc::c_int =
        libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW;

    /// An open directory. Children are opened relative to it with `openat`,
    /// so the kernel never re-resolves long absolute paths.
    pub struct DirFd(libc::c_int);

    impl Drop for DirFd {
        fn drop(&mut self) {
            unsafe { libc::close(self.0) };
        }
    }

    impl DirFd {
        pub fn open(path: &Path) -> io::Result<DirFd> {
            let c = CString::new(path.as_os_str().as_bytes())
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
            Self::check(unsafe { libc::open(c.as_ptr(), OPEN_FLAGS) })
        }

        pub fn open_child(&self, name: &str) -> io::Result<DirFd> {
            let c = CString::new(name).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
            Self::check(unsafe { libc::openat(self.0, c.as_ptr(), OPEN_FLAGS) })
        }

        fn check(raw: libc::c_int) -> io::Result<DirFd> {
            if raw < 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(DirFd(raw))
            }
        }
    }

    /// List `dir`, keeping entry names only where `keep_name(kind, size, name)`
    /// says so. Skipping names for ordinary small files avoids millions of
    /// allocations on big trees. With `expected` (the entry count reported by
    /// the parent listing) we stop as soon as we have them all, saving the
    /// final empty `getattrlistbulk` call per directory.
    pub fn list(
        dir: &DirFd,
        expected: Option<u32>,
        keep_name: impl Fn(EntryKind, u64, &[u8]) -> bool,
        out: &mut Vec<Entry>,
    ) -> io::Result<()> {
        let fd = dir;

        let mut al: libc::attrlist = unsafe { std::mem::zeroed() };
        al.bitmapcount = libc::ATTR_BIT_MAP_COUNT as _;
        al.commonattr = ATTR_CMN_RETURNED_ATTRS
            | ATTR_CMN_NAME
            | ATTR_CMN_ERROR
            | ATTR_CMN_OBJTYPE
            | ATTR_CMN_FILEID;
        al.dirattr = ATTR_DIR_ENTRYCOUNT | ATTR_DIR_MOUNTSTATUS;
        al.fileattr = ATTR_FILE_LINKCOUNT | ATTR_FILE_ALLOCSIZE;

        BUF.with(|cell| {
            let mut buf = cell.borrow_mut();
            let cap = buf.len() * size_of::<u64>();
            let base = buf.as_mut_ptr() as *mut u8;
            loop {
                let n = unsafe {
                    libc::getattrlistbulk(
                        fd.0,
                        &mut al as *mut _ as *mut libc::c_void,
                        base as *mut libc::c_void,
                        cap,
                        0,
                    )
                };
                if n < 0 {
                    let e = io::Error::last_os_error();
                    if e.raw_os_error() == Some(libc::EINTR) {
                        continue;
                    }
                    return Err(e);
                }
                if n == 0 {
                    return Ok(());
                }
                let mut off = 0usize;
                for _ in 0..n {
                    // SAFETY: the kernel filled `buf` with `n` packed records, each
                    // starting with its own u32 length. Fields appear in the order
                    // documented in getattrlist(2): returned set, error, then
                    // common/dir/file attrs in bit order, each only if returned.
                    unsafe {
                        let rec = base.add(off);
                        let len = read_unaligned(rec as *const u32) as usize;
                        off += len;
                        let mut p = rec.add(4);
                        let ret: libc::attribute_set_t = read_unaligned(p as *const _);
                        p = p.add(size_of::<libc::attribute_set_t>());

                        let mut err = 0u32;
                        if ret.commonattr & ATTR_CMN_ERROR != 0 {
                            err = read_unaligned(p as *const u32);
                            p = p.add(4);
                        }
                        let mut name: &[u8] = &[];
                        if ret.commonattr & ATTR_CMN_NAME != 0 {
                            let r: libc::attrreference_t = read_unaligned(p as *const _);
                            let s = p.offset(r.attr_dataoffset as isize);
                            name = std::slice::from_raw_parts(s, r.attr_length as usize);
                            if let Some(z) = name.iter().position(|&b| b == 0) {
                                name = &name[..z];
                            }
                            p = p.add(size_of::<libc::attrreference_t>());
                        }
                        let mut objtype = 0u32;
                        if ret.commonattr & ATTR_CMN_OBJTYPE != 0 {
                            objtype = read_unaligned(p as *const u32);
                            p = p.add(4);
                        }
                        let mut ino = 0u64;
                        if ret.commonattr & ATTR_CMN_FILEID != 0 {
                            ino = read_unaligned(p as *const u64);
                            p = p.add(8);
                        }
                        let mut entry_count = None;
                        if ret.dirattr & ATTR_DIR_ENTRYCOUNT != 0 {
                            entry_count = Some(read_unaligned(p as *const u32));
                            p = p.add(4);
                        }
                        let mut mnt = 0u32;
                        if ret.dirattr & ATTR_DIR_MOUNTSTATUS != 0 {
                            mnt = read_unaligned(p as *const u32);
                            p = p.add(4);
                        }
                        let mut nlink = 1u32;
                        if ret.fileattr & ATTR_FILE_LINKCOUNT != 0 {
                            nlink = read_unaligned(p as *const u32);
                            p = p.add(4);
                        }
                        let mut size = 0u64;
                        if ret.fileattr & ATTR_FILE_ALLOCSIZE != 0 {
                            size = read_unaligned(p as *const i64).max(0) as u64;
                        }

                        if err != 0 || name.is_empty() {
                            continue;
                        }
                        let kind = match objtype {
                            VREG => EntryKind::File,
                            VDIR => EntryKind::Dir,
                            VLNK => EntryKind::Symlink,
                            _ => EntryKind::Other,
                        };
                        let name: Box<str> = if keep_name(kind, size, name) {
                            String::from_utf8_lossy(name).into()
                        } else {
                            Box::default()
                        };
                        out.push(Entry {
                            name,
                            kind,
                            size,
                            ino,
                            nlink,
                            mount_point: mnt & DIR_MNTSTATUS_MNTPOINT != 0,
                            entry_count,
                        });
                    }
                }
                if expected.is_some_and(|e| out.len() >= e as usize) {
                    return Ok(());
                }
            }
        })
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::*;

    use std::path::PathBuf;

    pub struct DirFd(PathBuf);

    impl DirFd {
        pub fn open(path: &Path) -> io::Result<DirFd> {
            Ok(DirFd(path.to_path_buf()))
        }
        pub fn open_child(&self, name: &str) -> io::Result<DirFd> {
            Ok(DirFd(self.0.join(name)))
        }
    }

    pub fn list(
        dir: &DirFd,
        _expected: Option<u32>,
        _keep_name: impl Fn(EntryKind, u64, &[u8]) -> bool,
        out: &mut Vec<Entry>,
    ) -> io::Result<()> {
        for ent in std::fs::read_dir(&dir.0)? {
            let Ok(ent) = ent else { continue };
            let Ok(md) = ent.metadata() else { continue };
            let ft = md.file_type();
            let kind = if ft.is_symlink() {
                EntryKind::Symlink
            } else if ft.is_dir() {
                EntryKind::Dir
            } else if ft.is_file() {
                EntryKind::File
            } else {
                EntryKind::Other
            };
            #[cfg(unix)]
            let (size, ino, nlink) = {
                use std::os::unix::fs::MetadataExt;
                (md.blocks() * 512, md.ino(), md.nlink() as u32)
            };
            #[cfg(not(unix))]
            let (size, ino, nlink) = (md.len(), 0, 1);
            out.push(Entry {
                name: ent.file_name().to_string_lossy().into(),
                kind,
                size,
                ino,
                nlink,
                mount_point: false,
                entry_count: None,
            });
        }
        Ok(())
    }
}
