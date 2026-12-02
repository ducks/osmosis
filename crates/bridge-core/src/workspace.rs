//! Root-anchored snapshot reads. These controls apply to artifact export, not native
//! harness execution. Native sandbox compatibility must be checked separately.
use bridge_protocol::{BridgeError, ErrorCode};
use std::path::Path;

pub const MAX_ARTIFACT_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_TASK_ARTIFACT_BYTES: i64 = 100 * 1024 * 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    Read,
    Execute,
    Message,
    Artifact,
}
impl Permission {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Execute => "execute",
            Self::Message => "message",
            Self::Artifact => "artifact",
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootIdentity {
    pub path: String,
    pub device: String,
    pub inode: String,
}
fn denied() -> BridgeError {
    BridgeError::new(
        ErrorCode::PermissionDenied,
        "Workspace or file is not accessible",
    )
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use rustix::fs::{Mode, OFlags, ResolveFlags, open, openat2};
    use std::{fs::File, io::Read, os::unix::fs::MetadataExt, path::Component};
    pub struct WorkspaceRoot {
        directory: File,
        identity: RootIdentity,
    }
    impl WorkspaceRoot {
        /// Operator configuration only. Pin the directory descriptor and persist
        /// its identity; future opens must match that identity before any export.
        pub fn open(path: &Path) -> Result<Self, BridgeError> {
            let canonical = path.canonicalize().map_err(|_| denied())?;
            let fd = open(
                &canonical,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
                Mode::empty(),
            )
            .map_err(|_| denied())?;
            let directory = File::from(fd);
            let metadata = directory.metadata().map_err(|_| denied())?;
            let identity = RootIdentity {
                path: canonical.to_str().ok_or_else(denied)?.into(),
                device: metadata.dev().to_string(),
                inode: metadata.ino().to_string(),
            };
            Ok(Self {
                directory,
                identity,
            })
        }
        pub fn identity(&self) -> &RootIdentity {
            &self.identity
        }
        pub fn snapshot(&self, relative: &Path) -> Result<Vec<u8>, BridgeError> {
            if relative.as_os_str().is_empty()
                || !relative
                    .components()
                    .all(|c| matches!(c, Component::Normal(_)))
            {
                return Err(denied());
            }
            let fd = openat2(
                &self.directory,
                relative,
                OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
                ResolveFlags::BENEATH
                    | ResolveFlags::NO_SYMLINKS
                    | ResolveFlags::NO_MAGICLINKS
                    | ResolveFlags::NO_XDEV,
            )
            .map_err(|e| {
                if e == rustix::io::Errno::NOSYS {
                    BridgeError::new(
                        ErrorCode::UnsupportedOperation,
                        "Kernel does not support safe artifact opens",
                    )
                } else {
                    denied()
                }
            })?;
            let file = File::from(fd);
            let before = file.metadata().map_err(|_| denied())?;
            // Reject hard links as well as devices, FIFOs and directory handles.
            if !before.is_file() || before.nlink() != 1 || before.len() > MAX_ARTIFACT_BYTES as u64
            {
                return Err(denied());
            }
            let mut bytes = Vec::new();
            (&file)
                .take(MAX_ARTIFACT_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| denied())?;
            let after = file.metadata().map_err(|_| denied())?;
            if bytes.len() > MAX_ARTIFACT_BYTES
                || after.nlink() != 1
                || after.len() != bytes.len() as u64
                || before.len() != after.len()
                || before.mtime() != after.mtime()
                || before.mtime_nsec() != after.mtime_nsec()
                || before.ctime() != after.ctime()
                || before.ctime_nsec() != after.ctime_nsec()
            {
                return Err(denied());
            }
            Ok(bytes)
        }
    }
}
#[cfg(not(target_os = "linux"))]
mod platform {
    use super::*;
    pub struct WorkspaceRoot {
        identity: RootIdentity,
    }
    impl WorkspaceRoot {
        pub fn open(_path: &Path) -> Result<Self, BridgeError> {
            Err(BridgeError::new(
                ErrorCode::UnsupportedOperation,
                "Safe artifact capture is implemented only on Linux",
            ))
        }
        pub fn identity(&self) -> &RootIdentity {
            &self.identity
        }
        pub fn snapshot(&self, _path: &Path) -> Result<Vec<u8>, BridgeError> {
            Err(denied())
        }
    }
}
pub use platform::WorkspaceRoot;
