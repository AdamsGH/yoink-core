#![forbid(unsafe_code)]

use std::{
    env, fs,
    os::unix::{
        fs::{FileTypeExt, MetadataExt, PermissionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::Command,
};

use landlock::{
    ABI, Access, AccessFs, CompatLevel, Compatible, Ruleset, RulesetAttr, RulesetCreatedAttr,
    RulesetStatus, Scope, path_beneath_rules,
};

const ERROR: &str = "worker launcher failed";
const VAAPI_NODE: &str = "/dev/dri/renderD191";

const WORKER_ENV: [&str; 8] = [
    "YOINK_YOUTUBE_AUTH_SOCKET",
    "YOINK_WORKER_MAX_BYTES",
    "YOINK_WORKER_SOCKET_TIMEOUT_SECS",
    "YOINK_WORKER_PROCESSING_TIMEOUT_SECS",
    "YOINK_WORKER_ALLOWED_PRIVATE_ORIGINS",
    "YOINK_WORKER_ALLOWED_PROXY_ORIGINS",
    "YOINK_WORKER_MAX_ITEMS",
    "YOINK_WORKER_TOTAL_MAX_BYTES",
];

fn main() {
    if run().is_err() {
        eprintln!("{ERROR}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), ()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let (check_only, program, program_args) = match args.as_slice() {
        [] => (
            false,
            PathBuf::from("/usr/local/bin/python"),
            vec!["-I".into(), "-B".into(), "/opt/yoink-worker/main.py".into()],
        ),
        [check] if check == "--check" => (true, PathBuf::new(), Vec::new()),
        [separator, program, rest @ ..] if separator == "--" => {
            let program = PathBuf::from(program);
            if !program.is_absolute() {
                return Err(());
            }
            (false, program, rest.to_vec())
        }
        _ => return Err(()),
    };

    let cwd = env::current_dir()
        .map_err(|_| ())?
        .canonicalize()
        .map_err(|_| ())?;
    validate_cwd(&cwd)?;
    let allowed_env: Vec<_> = WORKER_ENV
        .iter()
        .filter_map(|key| env::var_os(key).map(|value| ((*key).to_owned(), value)))
        .collect();

    if let Some(socket) = env::var_os("YOINK_YOUTUBE_AUTH_SOCKET")
        && socket != "/run/yoink-youtube-auth/adapter.sock"
    {
        return Err(());
    }
    let vaapi_sysfs = if args.is_empty() {
        amd_render_node()
    } else {
        None
    };
    apply_confinement(&cwd, vaapi_sysfs.as_deref())?;

    if check_only {
        return Ok(());
    }

    let mut command = Command::new(program);
    command
        .args(program_args)
        .current_dir(&cwd)
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("LANG", "C.UTF-8")
        .env("HOME", &cwd)
        .env("TMPDIR", &cwd)
        // Keep Deno's node compatibility symlink out of the scanned workspace.
        // The bundled EJS solver runs without a writable cache.
        .env("DENO_DIR", "/usr/local/share/deno")
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .envs(allowed_env);
    if vaapi_sysfs.is_some() {
        command.env("YOINK_WORKER_VAAPI", "1");
    }
    let _error = command.exec();
    Err(())
}

fn validate_cwd(cwd: &Path) -> Result<(), ()> {
    if !cwd.is_absolute() || cwd == Path::new("/") {
        return Err(());
    }

    let metadata = cwd.metadata().map_err(|_| ())?;
    if metadata.permissions().mode() & 0o7777 != 0o700 {
        return Err(());
    }

    const FORBIDDEN: [&str; 10] = [
        "/usr",
        "/lib",
        "/lib64",
        "/opt/yoink-worker",
        "/proc",
        "/sys",
        "/dev",
        "/etc",
        "/root",
        "/home",
    ];
    if FORBIDDEN.iter().any(|path| cwd.starts_with(path)) {
        return Err(());
    }
    Ok(())
}

fn drm_render_minor(rdev: u64) -> Option<u64> {
    // Linux dev_t: DRM major 226 and the original 64 render minors.
    let minor = rdev & 0xff;
    ((rdev >> 8) == 226 && (128..192).contains(&minor)).then_some(minor)
}

fn amd_render_node() -> Option<PathBuf> {
    let metadata = fs::symlink_metadata(VAAPI_NODE).ok()?;
    if !metadata.file_type().is_char_device() {
        return None;
    }
    let minor = drm_render_minor(metadata.rdev())?;
    let sysfs = PathBuf::from(format!("/sys/dev/char/226:{minor}/device"));
    let vendor = fs::read_to_string(sysfs.join("vendor")).ok()?;
    let driver = fs::read_link(sysfs.join("driver")).ok()?;
    (vendor.trim() == "0x1002" && driver.ends_with("amdgpu")).then_some(sysfs)
}

fn apply_confinement(cwd: &Path, vaapi_sysfs: Option<&Path>) -> Result<(), ()> {
    let abi = ABI::V6;
    let mut readonly = vec![
        PathBuf::from("/usr"),
        PathBuf::from("/lib"),
        PathBuf::from("/lib64"),
        PathBuf::from("/opt/yoink-worker"),
        PathBuf::from("/etc/ssl"),
        PathBuf::from("/dev/urandom"),
    ];
    readonly.extend(
        [
            "/etc/hosts",
            "/etc/resolv.conf",
            "/etc/nsswitch.conf",
            "/etc/ld.so.cache",
            "/etc/gai.conf",
        ]
        .iter()
        .map(PathBuf::from),
    );
    readonly.retain(|path| path.exists());

    let read = AccessFs::from_read(abi);
    let mut writable_devices = vec![PathBuf::from("/dev/null")];
    writable_devices.retain(|path| path.exists());
    let mut rules: Vec<_> = path_beneath_rules(&readonly, read).collect();
    rules.extend(path_beneath_rules(
        &writable_devices,
        AccessFs::from_read(abi) | AccessFs::from_write(abi),
    ));
    rules.extend(path_beneath_rules(
        &[cwd.to_path_buf()],
        AccessFs::from_all(abi),
    ));
    if let Some(sysfs) = vaapi_sysfs {
        rules.extend(path_beneath_rules(
            [VAAPI_NODE],
            AccessFs::ReadFile | AccessFs::WriteFile | AccessFs::IoctlDev,
        ));
        // libdrm enumerates node names and reads PCI identity for this device.
        rules.extend(path_beneath_rules(["/dev/dri"], AccessFs::ReadDir));
        rules.extend(path_beneath_rules(
            [
                "vendor",
                "device",
                "subsystem_vendor",
                "subsystem_device",
                "uevent",
            ]
            .map(|name| sysfs.join(name)),
            AccessFs::ReadFile,
        ));
    }

    let status = Ruleset::default()
        .set_compatibility(CompatLevel::HardRequirement)
        .handle_access(AccessFs::from_all(abi))
        .map_err(|_| ())?
        .scope(Scope::Signal | Scope::AbstractUnixSocket)
        .map_err(|_| ())?
        .create()
        .map_err(|_| ())?
        .add_rules(rules)
        .map_err(|_| ())?
        .restrict_self()
        .map_err(|_| ())?;
    if status.ruleset != RulesetStatus::FullyEnforced || !status.no_new_privs {
        return Err(());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{WORKER_ENV, drm_render_minor};

    #[test]
    fn drm_render_nodes_exclude_primary_nodes_and_other_majors() {
        assert_eq!(drm_render_minor((226 << 8) | 129), Some(129));
        assert_eq!(drm_render_minor(226 << 8), None);
        assert_eq!(drm_render_minor((226 << 8) | 192), None);
        assert_eq!(drm_render_minor((227 << 8) | 129), None);
    }

    #[test]
    fn worker_environment_allowlist_contains_typed_processing_limit() {
        assert!(WORKER_ENV.contains(&"YOINK_WORKER_PROCESSING_TIMEOUT_SECS"));
        assert_eq!(WORKER_ENV.len(), 8);
        assert!(!WORKER_ENV.contains(&"DATABASE_URL"));
        assert!(!WORKER_ENV.contains(&"TELEGRAM_BOT_TOKEN"));
        assert!(!WORKER_ENV.contains(&"YOINK_WORKER_VAAPI"));
    }
}
