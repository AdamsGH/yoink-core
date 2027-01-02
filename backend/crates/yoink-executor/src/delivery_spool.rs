use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::{fd::AsFd, unix::fs::FileExt},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use rustix::{
    fs::{AtFlags, FlockOperation, Mode, OFlags, flock, fstat, mkdirat, openat, renameat, statat},
    io::Errno,
    process::geteuid,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, OwnedMutexGuard};
use uuid::Uuid;
use yoink_domain::ContentMetadata;
use yoink_worker_protocol::{MediaInfoReport, MediaTimings, VideoPresentation};

use super::{ExecutorError, MAX_ARTIFACT, MAX_ARTIFACTS, MAX_WORKSPACE, ValidatedArtifact};

const PRIVATE_DIR: Mode = Mode::from_bits_truncate(0o700);
const PRIVATE_FILE: Mode = Mode::from_bits_truncate(0o600);
const DIR_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const TTL: Duration = Duration::from_secs(24 * 60 * 60);
const MAX_SPOOL_BYTES: u64 = 32 * 1024 * 1024 * 1024;
const MAX_BATCHES: usize = 128;
const MAX_MANIFEST: u64 = 2 * 1024 * 1024;
const MAX_PREVIEW: u64 = 199_999;
const STAGE: &str = ".stage-";
const TRASH: &str = ".trash-";

/// Private, short-lived storage for retrying delivery of validated artifacts.
///
/// The root must be dedicated to the spool. Its parent must already exist and
/// the service must control the root path (no concurrent move or replacement).
/// The root is created on first save, or must already be private to this uid.
/// Loaded descriptors remain readable even after removal of their batch.
#[derive(Clone)]
pub struct DeliverySpool {
    root: PathBuf,
    gate: Arc<Mutex<()>>,
}

impl DeliverySpool {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            gate: Arc::new(Mutex::new(())),
        }
    }

    pub async fn save(
        &self,
        key: Uuid,
        artifacts: &[ValidatedArtifact],
        timings: Option<MediaTimings>,
    ) -> Result<(), ExecutorError> {
        let reservation = batch_size(
            artifacts.len(),
            artifacts.iter().map(|a| {
                (
                    a.size_bytes,
                    a.clip_preview.as_ref().map(|preview| preview.len() as u64),
                )
            }),
        )?;
        // Wait before cloning files and sidecars so queued saves stay cheap.
        let guard = self.gate.clone().lock_owned().await;
        // Duplicated descriptors share a cursor. All payload I/O is positional.
        let artifacts = artifacts
            .iter()
            .map(|a| {
                Ok(ValidatedArtifact {
                    file: a.file.try_clone().map_err(|_| ExecutorError::Io)?,
                    filename: a.filename.clone(),
                    media_type: a.media_type.clone(),
                    size_bytes: a.size_bytes,
                    metadata: a.metadata.clone(),
                    media_info: a.media_info.clone(),
                    video: a.video,
                    clip_preview: a.clip_preview.clone(),
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.run_locked(guard, move |path| {
            save(path, key, artifacts, timings, reservation)
        })
        .await
    }

    #[cfg(test)]
    async fn load(
        &self,
        key: Uuid,
    ) -> Result<(Vec<ValidatedArtifact>, Option<MediaTimings>), ExecutorError> {
        self.load_bounded(
            key,
            super::ArtifactLimits {
                max_artifacts: MAX_ARTIFACTS,
                max_artifact_bytes: MAX_ARTIFACT,
                max_workspace_bytes: MAX_WORKSPACE,
            },
        )
        .await
    }

    pub async fn load_bounded(
        &self,
        key: Uuid,
        limits: super::ArtifactLimits,
    ) -> Result<(Vec<ValidatedArtifact>, Option<MediaTimings>), ExecutorError> {
        self.run(move |path| load(path, key, limits)).await
    }

    pub async fn remove(&self, key: Uuid) -> Result<(), ExecutorError> {
        self.run(move |path| {
            if let Some(root) = open_root(path, false)? {
                retire(path, &root, &key.to_string())?;
            }
            Ok(())
        })
        .await
    }

    pub async fn sweep(&self) -> Result<(), ExecutorError> {
        self.run(|path| {
            if let Some(root) = open_root(path, false)? {
                scan(path, &root, false, SystemTime::now())?;
            }
            Ok(())
        })
        .await
    }

    async fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce(&Path) -> Result<T, ExecutorError> + Send + 'static,
    ) -> Result<T, ExecutorError> {
        let guard = self.gate.clone().lock_owned().await;
        self.run_locked(guard, job).await
    }

    async fn run_locked<T: Send + 'static>(
        &self,
        guard: OwnedMutexGuard<()>,
        job: impl FnOnce(&Path) -> Result<T, ExecutorError> + Send + 'static,
    ) -> Result<T, ExecutorError> {
        let path = self.root.clone();
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            job(&path)
        })
        .await
        .map_err(|_| ExecutorError::Io)?
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u8,
    key: Uuid,
    entries: Vec<Entry>,
    timings: Option<MediaTimings>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    filename: String,
    media_type: String,
    payload: Blob,
    preview: Option<Blob>,
    metadata: Option<ContentMetadata>,
    media_info: Option<MediaInfoReport>,
    video: Option<VideoPresentation>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Blob {
    size: u64,
    digest: [u8; 32],
}

impl Entry {
    fn validate(&self) -> Result<(), ExecutorError> {
        if self.filename.is_empty()
            || self.filename.len() > 64
            || self.filename.starts_with('.')
            || !self
                .filename
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
            || self.media_type.len() > 64
            || !self
                .media_type
                .split_once('/')
                .is_some_and(|(kind, format)| {
                    [kind, format].into_iter().all(|part| {
                        !part.is_empty()
                            && part
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b"-+.".contains(&b))
                    })
                })
            || self.metadata.as_ref().is_some_and(|m| !m.valid())
            || self
                .media_info
                .as_ref()
                .is_some_and(|m| !m.valid() || m.size_bytes != self.payload.size)
            || self.video.is_some_and(|video| {
                self.media_type != "video/mp4"
                    || !(1..=16384).contains(&video.width)
                    || !(1..=16384).contains(&video.height)
                    || !(1..=i32::MAX as u32).contains(&video.duration)
            })
        {
            return Err(ExecutorError::UnsafeArtifact);
        }
        Ok(())
    }
}

fn batch_size(
    count: usize,
    entries: impl Iterator<Item = (u64, Option<u64>)>,
) -> Result<u64, ExecutorError> {
    if !(1..=MAX_ARTIFACTS).contains(&count) {
        return Err(ExecutorError::ResourceLimit);
    }
    let mut payload = 0;
    let mut sidecars = MAX_MANIFEST + 32;
    for (size, preview) in entries {
        if !(1..=MAX_ARTIFACT).contains(&size)
            || preview.is_some_and(|size| !(1..=MAX_PREVIEW).contains(&size))
        {
            return Err(ExecutorError::ResourceLimit);
        }
        payload += size;
        sidecars += preview.unwrap_or(0);
    }
    if payload > MAX_WORKSPACE {
        return Err(ExecutorError::ResourceLimit);
    }
    Ok(payload + sidecars)
}

fn open_root(path: &Path, create: bool) -> Result<Option<File>, ExecutorError> {
    let name = path.file_name().ok_or(ExecutorError::InvalidConfig)?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = match File::open(parent) {
        Ok(parent) => parent,
        Err(e) if !create && e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(ExecutorError::Io),
    };
    if create {
        match mkdirat(&parent, name, PRIVATE_DIR) {
            Ok(()) | Err(Errno::EXIST) => {}
            Err(_) => return Err(ExecutorError::Io),
        }
        // Persist the root entry even if a previous creator did not finish.
        parent.sync_all().map_err(|_| ExecutorError::Io)?;
    }
    let root = match openat(&parent, name, DIR_FLAGS, Mode::empty()) {
        Ok(fd) => File::from(fd),
        Err(Errno::NOENT) if !create => return Ok(None),
        Err(_) => return Err(ExecutorError::UnsafeArtifact),
    };
    check_mode(&root, PRIVATE_DIR)?;
    // Independent instances pointed at the same root also share the bound.
    flock(&root, FlockOperation::LockExclusive).map_err(|_| ExecutorError::Io)?;
    Ok(Some(root))
}

fn check_mode(fd: impl AsFd, mode: Mode) -> Result<rustix::fs::Stat, ExecutorError> {
    let stat = fstat(fd).map_err(|_| ExecutorError::Io)?;
    if stat.st_uid != geteuid().as_raw() || stat.st_mode & (0o7777 & !mode.bits()) != 0 {
        return Err(ExecutorError::UnsafeArtifact);
    }
    Ok(stat)
}

fn expired(modified: SystemTime, now: SystemTime) -> bool {
    now.duration_since(modified).is_ok_and(|age| age >= TTL)
}

fn is_key(name: &str) -> bool {
    Uuid::parse_str(name).is_ok_and(|key| key.to_string() == name)
}

fn scan(
    path: &Path,
    root: &File,
    count_usage: bool,
    now: SystemTime,
) -> Result<(usize, u64), ExecutorError> {
    let mut count = 0;
    let mut bytes = 0u64;
    // Take the listing before deleting entries so usage reflects a stable set.
    let entries = fs::read_dir(path)
        .and_then(|entries| entries.collect::<io::Result<Vec<_>>>())
        .map_err(|_| ExecutorError::Io)?;
    for entry in entries {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name
            .strip_prefix(STAGE)
            .or_else(|| name.strip_prefix(TRASH))
            .is_some_and(is_key)
        {
            // With the root locked, staging directories can only be crash leftovers.
            discard(path, name)?;
            root.sync_all().map_err(|_| ExecutorError::Io)?;
        } else if is_key(name) {
            let metadata = fs::symlink_metadata(entry.path()).map_err(|_| ExecutorError::Io)?;
            if expired(metadata.modified().map_err(|_| ExecutorError::Io)?, now) {
                retire(path, root, name)?;
            } else if count_usage {
                if !metadata.is_dir() {
                    return Err(ExecutorError::UnsafeArtifact);
                }
                count += 1;
                let mut files = 0;
                for file in fs::read_dir(entry.path()).map_err(|_| ExecutorError::Io)? {
                    let file = file.map_err(|_| ExecutorError::Io)?;
                    let metadata =
                        fs::symlink_metadata(file.path()).map_err(|_| ExecutorError::Io)?;
                    files += 1;
                    if files > 2 * MAX_ARTIFACTS + 1 || !metadata.is_file() {
                        return Err(ExecutorError::UnsafeArtifact);
                    }
                    bytes = bytes.saturating_add(metadata.len());
                }
            }
        }
    }
    Ok((count, bytes))
}

fn discard(path: &Path, name: &str) -> Result<(), ExecutorError> {
    let path = path.join(name);
    let result = match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(&path),
        Ok(_) => fs::remove_file(&path),
        Err(e) => Err(e),
    };
    match result {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(ExecutorError::Io),
    }
}

fn retire(path: &Path, root: &File, name: &str) -> Result<(), ExecutorError> {
    let trash = format!("{TRASH}{name}");
    match renameat(root, name, root, &trash) {
        Ok(()) => {
            root.sync_all().map_err(|_| ExecutorError::Io)?;
            discard(path, &trash)?;
            root.sync_all().map_err(|_| ExecutorError::Io)?;
        }
        Err(Errno::NOENT) => {}
        Err(_) => return Err(ExecutorError::Io),
    }
    Ok(())
}

fn save(
    path: &Path,
    key: Uuid,
    artifacts: Vec<ValidatedArtifact>,
    timings: Option<MediaTimings>,
    reservation: u64,
) -> Result<(), ExecutorError> {
    let root = open_root(path, true)?.ok_or(ExecutorError::Io)?;
    let (batches, bytes) = scan(path, &root, true, SystemTime::now())?;
    if batches >= MAX_BATCHES || bytes.saturating_add(reservation) > MAX_SPOOL_BYTES {
        return Err(ExecutorError::ResourceLimit);
    }
    let name = key.to_string();
    match statat(&root, &name, AtFlags::SYMLINK_NOFOLLOW) {
        Err(Errno::NOENT) => {}
        Ok(_) => return Err(ExecutorError::UnsafeArtifact),
        Err(_) => return Err(ExecutorError::Io),
    }
    let stage = format!("{STAGE}{name}");
    mkdirat(&root, &stage, PRIVATE_DIR).map_err(|_| ExecutorError::Io)?;
    let result = (|| {
        let dir = open_dir(&root, &stage)?;
        let mut entries = Vec::with_capacity(artifacts.len());
        for (index, artifact) in artifacts.into_iter().enumerate() {
            let ValidatedArtifact {
                file,
                filename,
                media_type,
                size_bytes,
                metadata,
                media_info,
                video,
                clip_preview,
            } = artifact;
            let mut entry = Entry {
                filename,
                media_type,
                payload: Blob {
                    size: size_bytes,
                    digest: [0; 32],
                },
                preview: None,
                metadata,
                media_info,
                video,
            };
            entry.validate()?;
            let mut output = create_file(&dir, &format!("{index}.media"))?;
            entry.payload.digest = digest_file(&file, size_bytes, &mut output)?;
            output.sync_all().map_err(|_| ExecutorError::Io)?;
            if let Some(preview) = clip_preview {
                let mut output = create_file(&dir, &format!("{index}.jpg"))?;
                output.write_all(&preview).map_err(|_| ExecutorError::Io)?;
                output.sync_all().map_err(|_| ExecutorError::Io)?;
                entry.preview = Some(Blob {
                    size: preview.len() as u64,
                    digest: Sha256::digest(preview).into(),
                });
            }
            entries.push(entry);
        }
        let manifest = serde_json::to_vec(&Manifest {
            version: 1,
            key,
            entries,
            timings,
        })
        .map_err(|_| ExecutorError::UnsafeArtifact)?;
        if manifest.len() as u64 > MAX_MANIFEST {
            return Err(ExecutorError::ResourceLimit);
        }
        let mut output = create_file(&dir, "manifest")?;
        output
            .write_all(&Sha256::digest(&manifest))
            .map_err(|_| ExecutorError::Io)?;
        output.write_all(&manifest).map_err(|_| ExecutorError::Io)?;
        output.sync_all().map_err(|_| ExecutorError::Io)?;
        dir.set_modified(SystemTime::now())
            .map_err(|_| ExecutorError::Io)?;
        dir.sync_all().map_err(|_| ExecutorError::Io)?;
        renameat(&root, &stage, &root, &name).map_err(|_| ExecutorError::Io)?;
        root.sync_all().map_err(|_| ExecutorError::Io)
    })();
    if result.is_err() {
        // If publication already happened, sweep handles the unreferenced batch.
        let _ = discard(path, &stage);
    }
    result
}

fn load(
    path: &Path,
    key: Uuid,
    limits: super::ArtifactLimits,
) -> Result<(Vec<ValidatedArtifact>, Option<MediaTimings>), ExecutorError> {
    let root = open_root(path, false)?.ok_or(ExecutorError::Io)?;
    let dir = open_dir(&root, &key.to_string())?;
    let modified = dir
        .metadata()
        .and_then(|m| m.modified())
        .map_err(|_| ExecutorError::Io)?;
    if expired(modified, SystemTime::now()) {
        return Err(ExecutorError::Io);
    }
    let (manifest, size) = open_file(&dir, "manifest")?;
    let raw = read_small(manifest, size, MAX_MANIFEST + 32)?;
    let (digest, json) = raw
        .split_at_checked(32)
        .ok_or(ExecutorError::UnsafeArtifact)?;
    if &Sha256::digest(json)[..] != digest {
        return Err(ExecutorError::UnsafeArtifact);
    }
    let manifest: Manifest =
        serde_json::from_slice(json).map_err(|_| ExecutorError::UnsafeArtifact)?;
    if manifest.version != 1 || manifest.key != key {
        return Err(ExecutorError::UnsafeArtifact);
    }
    batch_size(
        manifest.entries.len(),
        manifest
            .entries
            .iter()
            .map(|e| (e.payload.size, e.preview.as_ref().map(|p| p.size))),
    )?;
    if manifest.entries.len() > limits.max_artifacts
        || manifest
            .entries
            .iter()
            .any(|entry| entry.payload.size > limits.max_artifact_bytes)
        || manifest
            .entries
            .iter()
            .map(|entry| entry.payload.size)
            .sum::<u64>()
            > limits.max_workspace_bytes
    {
        return Err(ExecutorError::ResourceLimit);
    }
    let mut artifacts = Vec::with_capacity(manifest.entries.len());
    for (index, entry) in manifest.entries.into_iter().enumerate() {
        entry.validate()?;
        let (file, size) = open_file(&dir, &format!("{index}.media"))?;
        if size != entry.payload.size
            || digest_file(&file, size, io::sink())? != entry.payload.digest
        {
            return Err(ExecutorError::UnsafeArtifact);
        }
        let clip_preview = if let Some(preview) = entry.preview {
            let (file, size) = open_file(&dir, &format!("{index}.jpg"))?;
            if size != preview.size {
                return Err(ExecutorError::UnsafeArtifact);
            }
            let data = read_small(file, size, MAX_PREVIEW)?;
            let digest: [u8; 32] = Sha256::digest(&data).into();
            if digest != preview.digest {
                return Err(ExecutorError::UnsafeArtifact);
            }
            Some(data)
        } else {
            None
        };
        artifacts.push(ValidatedArtifact {
            file,
            filename: entry.filename,
            media_type: entry.media_type,
            size_bytes: size,
            metadata: entry.metadata,
            media_info: entry.media_info,
            video: entry.video,
            clip_preview,
        });
    }
    Ok((artifacts, manifest.timings))
}

fn open_dir(root: &File, name: &str) -> Result<File, ExecutorError> {
    let fd = openat(root, name, DIR_FLAGS, Mode::empty()).map_err(|err| match err {
        Errno::NOENT => ExecutorError::Io,
        _ => ExecutorError::UnsafeArtifact,
    })?;
    check_mode(&fd, PRIVATE_DIR)?;
    Ok(File::from(fd))
}

fn create_file(dir: &File, name: &str) -> Result<File, ExecutorError> {
    openat(
        dir,
        name,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
        PRIVATE_FILE,
    )
    .map(File::from)
    .map_err(|_| ExecutorError::Io)
}

fn open_file(dir: &File, name: &str) -> Result<(File, u64), ExecutorError> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let fd = openat(dir, name, flags, Mode::empty()).map_err(|_| ExecutorError::UnsafeArtifact)?;
    let file = File::from(fd);
    let stat = check_mode(&file, PRIVATE_FILE)?;
    let meta = file.metadata().map_err(|_| ExecutorError::Io)?;
    if !meta.is_file() || stat.st_nlink != 1 {
        return Err(ExecutorError::UnsafeArtifact);
    }
    Ok((file, meta.len()))
}

fn read_small(file: File, size: u64, limit: u64) -> Result<Vec<u8>, ExecutorError> {
    if size > limit {
        return Err(ExecutorError::UnsafeArtifact);
    }
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(size + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ExecutorError::Io)?;
    if bytes.len() as u64 != size {
        return Err(ExecutorError::UnsafeArtifact);
    }
    Ok(bytes)
}

fn digest_file(source: &File, size: u64, mut dest: impl Write) -> Result<[u8; 32], ExecutorError> {
    fn check(source: &File, size: u64) -> Result<(), ExecutorError> {
        let meta = source.metadata().map_err(|_| ExecutorError::Io)?;
        if !meta.is_file() || meta.len() != size {
            return Err(ExecutorError::UnsafeArtifact);
        }
        Ok(())
    }
    check(source, size)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0; 128 * 1024];
    let mut offset = 0;
    while offset < size {
        let len = (size - offset).min(buffer.len() as u64) as usize;
        let chunk = &mut buffer[..len];
        source
            .read_exact_at(chunk, offset)
            .map_err(|_| ExecutorError::Io)?;
        dest.write_all(chunk).map_err(|_| ExecutorError::Io)?;
        hasher.update(chunk);
        offset += len as u64;
    }
    check(source, size)?;
    Ok(hasher.finalize().into())
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Seek, SeekFrom},
        os::unix::fs::{PermissionsExt, symlink},
    };

    use yoink_worker_protocol::{ArtifactDescriptor, ArtifactPath, ClipMethod, MediaInfoStream};

    use super::*;

    const VIDEO: &[u8] = b"\0\0\0\x18ftypisom";
    const PREVIEW: &[u8] = include_bytes!("../tests/clip-preview.jpg");

    fn artifact() -> ValidatedArtifact {
        let workspace = tempfile::tempdir().unwrap();
        fs::write(workspace.path().join("clip.mp4"), VIDEO).unwrap();
        fs::write(workspace.path().join("clip.mp4.preview.jpg"), PREVIEW).unwrap();
        crate::load_artifact_kind(
            workspace.path(),
            &ArtifactDescriptor {
                path: ArtifactPath::parse("clip.mp4").unwrap(),
                media_type: "video/mp4".into(),
                size_bytes: VIDEO.len() as u64,
                metadata: Some(ContentMetadata {
                    title: "test title".into(),
                    ..Default::default()
                }),
                media_info: Some(MediaInfoReport {
                    size_bytes: VIDEO.len() as u64,
                    streams: vec![MediaInfoStream {
                        kind: "video".into(),
                        codec: "h264".into(),
                        width: Some(1280),
                        height: Some(720),
                    }],
                }),
                video: Some(VideoPresentation {
                    width: 1280,
                    height: 720,
                    duration: 123,
                    streaming: true,
                }),
            },
            1024,
            false,
            false,
            true,
        )
        .unwrap()
    }

    fn setup() -> (tempfile::TempDir, PathBuf, DeliverySpool) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("spool");
        let spool = DeliverySpool::new(path.clone());
        (dir, path, spool)
    }

    #[tokio::test]
    async fn restart_round_trip_preserves_cursors_order_and_metadata() {
        let (_temp, path, spool) = setup();
        let key = Uuid::new_v4();
        let mut sources = [artifact(), artifact()];
        sources[0].file.seek(SeekFrom::Start(5)).unwrap();
        sources[1].filename = "second.mp4".into();
        let timings = Some(MediaTimings {
            fetch_ms: 145,
            processing_ms: 10,
            clip_method: Some(ClipMethod::SmartCut),
        });
        spool.clone().save(key, &sources, timings).await.unwrap();
        assert_eq!(sources[0].file.stream_position().unwrap(), 5);
        assert_eq!(sources[1].file.stream_position().unwrap(), 0);
        drop(spool);

        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let batch = path.join(key.to_string());
        assert_eq!(
            fs::metadata(&batch).unwrap().permissions().mode() & 0o777,
            0o700
        );
        for item in fs::read_dir(batch).unwrap() {
            assert_eq!(
                item.unwrap().metadata().unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        let restarted = DeliverySpool::new(path);
        for (items, size, total) in [(1, 100, 200), (2, 1, 200), (2, 100, 15)] {
            let limits = super::super::ArtifactLimits {
                max_artifacts: items,
                max_artifact_bytes: size,
                max_workspace_bytes: total,
            };
            assert_eq!(
                restarted.load_bounded(key, limits).await.unwrap_err(),
                ExecutorError::ResourceLimit
            );
        }
        let (loaded, saved_timings) = restarted.load(key).await.unwrap();
        assert_eq!(saved_timings, timings);
        assert_eq!(loaded.len(), sources.len());
        restarted.remove(key).await.unwrap();
        restarted.remove(key).await.unwrap();
        assert!(restarted.load(key).await.is_err());
        for (loaded, source) in loaded.into_iter().zip(sources) {
            assert_eq!(loaded.filename, source.filename);
            assert_eq!(loaded.media_type, source.media_type);
            assert_eq!(loaded.size_bytes, source.size_bytes);
            assert_eq!(loaded.metadata, source.metadata);
            assert_eq!(loaded.media_info, source.media_info);
            assert_eq!(loaded.video, source.video);
            assert_eq!(loaded.clip_preview(), Some(PREVIEW));
            let mut got = Vec::new();
            loaded.into_file().read_to_end(&mut got).unwrap();
            assert_eq!(got, VIDEO);
        }
    }

    #[tokio::test]
    async fn invalid_save_leaves_no_partial_batch_and_duplicate_keeps_original() {
        let (_temp, path, spool) = setup();
        let key = Uuid::new_v4();
        let good = artifact();
        let mut bad = artifact();
        bad.size_bytes += 1;
        bad.media_info = None;
        assert_eq!(
            spool.save(key, &[good, bad], None).await,
            Err(ExecutorError::UnsafeArtifact)
        );
        assert!(fs::read_dir(&path).unwrap().next().is_none());
        assert!(spool.load(key).await.is_err());

        spool.save(key, &[artifact()], None).await.unwrap();
        let mut other = artifact();
        other.filename = "replacement.mp4".into();
        let restarted = DeliverySpool::new(path);
        assert_eq!(
            restarted.save(key, &[other], None).await,
            Err(ExecutorError::UnsafeArtifact)
        );
        let (loaded, _) = restarted.load(key).await.unwrap();
        assert_eq!(loaded[0].filename, "media.mp4");
    }

    #[tokio::test]
    async fn refuses_corrupt_payload_preview_and_manifest() {
        let (_temp, path, spool) = setup();
        for name in ["0.media", "0.jpg", "manifest"] {
            let key = Uuid::new_v4();
            spool.save(key, &[artifact()], None).await.unwrap();
            let file = path.join(key.to_string()).join(name);
            let mut data = fs::read(&file).unwrap();
            data[0] ^= 1;
            fs::write(file, data).unwrap();
            assert_eq!(
                spool.load(key).await.unwrap_err(),
                ExecutorError::UnsafeArtifact,
                "{name}"
            );
            spool.remove(key).await.unwrap();
        }
    }

    #[tokio::test]
    async fn refuses_symlinks_hardlinks_and_non_private_entries() {
        let (temp, path, spool) = setup();
        let key = Uuid::new_v4();
        let other = temp.path().join("other");
        fs::create_dir(&other).unwrap();
        symlink(&other, &path).unwrap();
        assert_eq!(
            spool.save(key, &[artifact()], None).await,
            Err(ExecutorError::UnsafeArtifact)
        );
        assert!(fs::read_dir(&other).unwrap().next().is_none());
        fs::remove_file(&path).unwrap();

        spool.save(key, &[artifact()], None).await.unwrap();
        let payload = path.join(key.to_string()).join("0.media");
        fs::set_permissions(&payload, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            spool.load(key).await.unwrap_err(),
            ExecutorError::UnsafeArtifact
        );
        fs::set_permissions(&payload, fs::Permissions::from_mode(0o600)).unwrap();
        let target = other.join("payload");
        fs::hard_link(&payload, &target).unwrap();
        assert_eq!(
            spool.load(key).await.unwrap_err(),
            ExecutorError::UnsafeArtifact
        );
        fs::remove_file(&payload).unwrap();
        symlink(&target, &payload).unwrap();
        assert_eq!(
            spool.load(key).await.unwrap_err(),
            ExecutorError::UnsafeArtifact
        );
        spool.remove(key).await.unwrap();
        assert_eq!(fs::read(target).unwrap(), VIDEO);
    }

    #[tokio::test]
    async fn expires_committed_and_incomplete_batches_without_touching_unknown_paths() {
        let (_temp, path, spool) = setup();
        let old = Uuid::new_v4();
        let live = Uuid::new_v4();
        spool.sweep().await.unwrap();
        assert!(!path.exists());
        spool.save(old, &[artifact()], None).await.unwrap();
        spool.save(live, &[artifact()], None).await.unwrap();
        let old_path = path.join(old.to_string());
        File::open(&old_path)
            .unwrap()
            .set_modified(SystemTime::now() - TTL - Duration::from_secs(60))
            .unwrap();
        assert_eq!(spool.load(old).await.unwrap_err(), ExecutorError::Io);
        let stage = path.join(format!("{STAGE}{}", Uuid::new_v4()));
        fs::create_dir(&stage).unwrap();
        fs::write(stage.join("partial"), VIDEO).unwrap();
        let unrelated = path.join(format!("{STAGE}not-a-uuid"));
        fs::write(&unrelated, VIDEO).unwrap();

        spool.sweep().await.unwrap();
        assert!(!old_path.exists());
        assert!(!stage.exists());
        assert!(spool.load(live).await.is_ok());
        assert_eq!(fs::read(unrelated).unwrap(), VIDEO);
    }

    #[tokio::test]
    async fn rejects_admission_at_batch_limit_without_evicting_unexpired_data() {
        let (_temp, path, spool) = setup();
        let live = Uuid::new_v4();
        spool.save(live, &[artifact()], None).await.unwrap();
        for _ in 1..MAX_BATCHES {
            fs::create_dir(path.join(Uuid::new_v4().to_string())).unwrap();
        }
        let key = Uuid::new_v4();
        assert_eq!(
            spool.save(key, &[artifact()], None).await,
            Err(ExecutorError::ResourceLimit)
        );
        assert!(!path.join(key.to_string()).exists());
        assert!(spool.load(live).await.is_ok());
    }
}
