use std::{ffi::OsStr, fs::File, io::Read, os::fd::OwnedFd};

use rustix::fs::{Mode, OFlags, fstat, openat};

const JPEG_LIMIT: u64 = 199_999;

pub(super) fn load(dir: &OwnedFd, artifact: &OsStr) -> Option<Vec<u8>> {
    let mut name = artifact.to_os_string();
    name.push(".preview.jpg");
    let fd = openat(
        dir,
        name.as_os_str(),
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .ok()?;
    let stat = fstat(&fd).ok()?;
    if stat.st_mode & super::libc_mode_type_mask() != super::libc_mode_regular()
        || stat.st_nlink != 1
        || !(1..=JPEG_LIMIT).contains(&u64::try_from(stat.st_size).ok()?)
    {
        return None;
    }
    let size = usize::try_from(stat.st_size).ok()?;
    let mut jpeg = Vec::with_capacity(size);
    File::from(fd)
        .take(JPEG_LIMIT + 1)
        .read_to_end(&mut jpeg)
        .ok()?;
    (jpeg.len() == size && valid_jpeg(&jpeg)).then_some(jpeg)
}

fn valid_jpeg(jpeg: &[u8]) -> bool {
    let Some(mut data) = jpeg
        .strip_prefix(&[0xff, 0xd8])
        .and_then(|bytes| bytes.strip_suffix(&[0xff, 0xd9]))
    else {
        return false;
    };
    let mut frame = false;
    // The worker writes a baseline JPEG with one scan. Check segment bounds and
    // dimensions before handing the opaque bytes to Telegram.
    while let [0xff, mark, hi, lo, rest @ ..] = data {
        let Some(length) = usize::from(u16::from_be_bytes([*hi, *lo])).checked_sub(2) else {
            return false;
        };
        let Some((segment, remaining)) = rest.split_at_checked(length) else {
            return false;
        };
        match *mark {
            0xc0 if !frame => {
                let [8, hh, hl, wh, wl, 3, components @ ..] = segment else {
                    return false;
                };
                let height = u16::from_be_bytes([*hh, *hl]);
                let width = u16::from_be_bytes([*wh, *wl]);
                if components.len() != 9
                    || !(1..=320).contains(&height)
                    || !(1..=320).contains(&width)
                {
                    return false;
                }
                frame = true;
            }
            0xda => {
                return frame
                    && matches!(segment, [3, _, _, _, _, _, _, 0, 63, 0])
                    && !remaining.is_empty()
                    && remaining
                        .iter()
                        .zip(remaining.iter().skip(1))
                        .all(|(&a, &b)| a != 0xff || b == 0x00)
                    && !remaining.ends_with(&[0xff]);
            }
            0xc4 | 0xdb | 0xe0..=0xef | 0xfe => {}
            _ => return false,
        }
        data = remaining;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_bounded_regular_unlinked_jpeg_sidecars() {
        let temp = tempfile::tempdir().unwrap();
        let fd: OwnedFd = File::open(temp.path()).unwrap().into();
        let name = OsStr::new("clip.mp4");
        let preview = temp.path().join("clip.mp4.preview.jpg");
        let jpg = include_bytes!("../tests/clip-preview.jpg");
        assert!(load(&fd, name).is_none());
        std::fs::write(&preview, jpg).unwrap();
        assert_eq!(load(&fd, name).as_deref(), Some(jpg.as_slice()));

        let target = temp.path().join("different-file");
        std::fs::hard_link(&preview, &target).unwrap();
        assert!(load(&fd, name).is_none());
        std::fs::remove_file(&preview).unwrap();
        std::os::unix::fs::symlink(&target, &preview).unwrap();
        assert!(load(&fd, name).is_none());
        std::fs::remove_file(&preview).unwrap();
        let file = File::create(&preview).unwrap();
        file.set_len(JPEG_LIMIT + 1).unwrap();
        assert!(load(&fd, name).is_none());
    }

    #[test]
    fn rejects_invalid_jpeg_frames_and_sizes() {
        let mut jpg = include_bytes!("../tests/clip-preview.jpg").to_vec();
        let frame = jpg.windows(2).position(|w| w == [0xff, 0xc0]).unwrap();
        assert!(valid_jpeg(&jpg));
        assert!(!valid_jpeg(&jpg[..jpg.len() - 3]));
        jpg[frame + 7..frame + 9].copy_from_slice(&321u16.to_be_bytes());
        assert!(!valid_jpeg(&jpg));
    }
}
