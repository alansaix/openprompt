//! OpenPrompt's own Node.js, for a computer that has none - or one too old.
//!
//! Claude and Codex are driven through adapter packages written in JavaScript,
//! and two CLIs (Codex, Copilot) install through npm. Sending the user to
//! nodejs.org for that was the step people did not come back from. So when the
//! machine has no usable Node, Install / Connect fetches one into
//! `~/.openprompt/node` and uses it for these things only: it goes last on the
//! PATH OpenPrompt gives its children, so a Node the user installs later wins,
//! and nothing of theirs is changed.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use sha2::{Digest, Sha256};

/// The release fetched. An LTS line; bump it together with [`BUILDS`].
pub const VERSION: &str = "24.22.2";

/// The oldest Node the adapters run on (`claude-agent-acp` declares `>=22`).
pub const MIN_MAJOR: u32 = 22;

/// One official build: `(platform, archive extension, SHA-256 of the archive)`.
/// The sums are the ones in https://nodejs.org/dist/v24.22.2/SHASUMS256.txt.
/// They are pinned here rather than fetched beside the archive, so a download
/// that was swapped or cut short on the way is refused, not run.
const BUILDS: &[(&str, &str, &str)] = &[
    (
        "darwin-arm64",
        "tar.gz",
        "aa9549349e47dffaa42dcf95d6e06ade8c4bdafc980979883b88767670df385a",
    ),
    (
        "darwin-x64",
        "tar.gz",
        "d5e336d588c45be0c37dbd52cc29895593009ca4997a77a1fd02815131ed0e52",
    ),
    (
        "linux-arm64",
        "tar.gz",
        "95c264150aceb7f3437a29fd6984924f5f8d1511ea3cbd6c508b83f6c555dae2",
    ),
    (
        "linux-x64",
        "tar.gz",
        "361718c444e49af2ca5a110c83ba6a8901143f23ab285ebbef0341f391f482a9",
    ),
    (
        "win-arm64",
        "zip",
        "f47968c213105077f64c6510f007632c0ca2574802a0b5067c327c49abe1c468",
    ),
    (
        "win-x64",
        "zip",
        "ca1bff5d8ead13c9f2ea404a176db46bd430704d5b5113734049fa365e7799e2",
    ),
];

/// The build for the computer this copy runs on, if nodejs.org publishes one.
fn build() -> Option<&'static (&'static str, &'static str, &'static str)> {
    // The official Linux builds are glibc ones; they do not start on musl.
    if cfg!(target_env = "musl") {
        return None;
    }
    let os = if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else if cfg!(windows) {
        "win"
    } else {
        return None;
    };
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else if cfg!(target_arch = "x86_64") {
        "x64"
    } else {
        return None;
    };
    let platform = format!("{os}-{arch}");
    BUILDS.iter().find(|(p, _, _)| *p == platform)
}

/// Whether [`ensure`] can do anything here. Where it can't, the row still has
/// to send the user to nodejs.org.
pub fn available() -> bool {
    build().is_some()
}

/// Where the runtimes live, one folder per release as its archive names it.
pub fn root() -> PathBuf {
    crate::paths::app_data_dir().join("node")
}

/// Where the private npm installs `-g` packages. Not inside the runtime: a
/// CLI installed that way has to outlive the Node release that installed it.
pub fn npm_prefix() -> PathBuf {
    crate::paths::app_data_dir().join("npm")
}

/// The folder a global npm prefix links its commands into.
pub fn npm_bin_dir() -> PathBuf {
    // On Windows npm links commands into the prefix itself.
    if cfg!(windows) {
        npm_prefix()
    } else {
        npm_prefix().join("bin")
    }
}

/// `v24.11.1` → `(24, 11, 1)`; also reads the `node-v24.11.1-darwin-arm64` of
/// a release folder. `None` for anything that isn't a Node version.
pub fn version_of(text: &str) -> Option<(u32, u32, u32)> {
    let text = text.trim();
    let text = text.strip_prefix("node-").unwrap_or(text);
    let mut parts = text.strip_prefix('v')?.splitn(3, '.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch: String = parts
        .next()?
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    Some((major, minor, patch.parse().ok()?))
}

/// The `node` program inside one unpacked release.
fn node_in(release: &Path) -> PathBuf {
    if cfg!(windows) {
        release.join("node.exe")
    } else {
        release.join("bin").join("node")
    }
}

/// The newest usable release under `root`, as the path of its `node`.
fn newest_in(root: &Path) -> Option<PathBuf> {
    std::fs::read_dir(root)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let version = version_of(&entry.file_name().to_string_lossy())?;
            let node = node_in(&entry.path());
            (version.0 >= MIN_MAJOR && node.is_file()).then_some((version, node))
        })
        .max_by_key(|(version, _)| *version)
        .map(|(_, node)| node)
}

/// OpenPrompt's own `node`, if one was fetched.
///
/// ponytail: any release new enough counts, so bumping [`VERSION`] changes what
/// a fresh machine gets and leaves a working one alone. Nothing replaces an
/// old private Node yet; it only ever runs the adapters and npm.
pub fn installed() -> Option<PathBuf> {
    newest_in(&root())
}

/// One fetch at a time: two rows asking at once would unpack over each other.
static FETCHING: Mutex<()> = Mutex::new(());

/// Make sure OpenPrompt has its own Node, fetching it if it doesn't. `report`
/// gets a line whenever there is progress worth showing.
pub fn ensure(report: &dyn Fn(String)) -> Result<PathBuf, String> {
    let _one = FETCHING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(node) = installed() {
        return Ok(node);
    }
    let (platform, ext, sha256) =
        build().ok_or("There is no Node.js download for this kind of computer.")?;
    let name = format!("node-v{VERSION}-{platform}");
    let url = format!("https://nodejs.org/dist/v{VERSION}/{name}.{ext}");
    let root = root();
    // Unpacked beside its final place, then renamed in: a fetch that dies
    // halfway never leaves a folder that looks like a working Node.
    let work = root.join(format!(".fetch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work)
        .map_err(|e| format!("Couldn't create {}: {e}", work.display()))?;
    let fetched = fetch_into(&work, &url, &name, ext, sha256, report);
    let placed = fetched.and_then(|unpacked| {
        let home = root.join(&name);
        let _ = std::fs::remove_dir_all(&home);
        std::fs::rename(&unpacked, &home)
            .map_err(|e| format!("Couldn't put Node.js in place: {e}"))?;
        Ok(node_in(&home))
    });
    let _ = std::fs::remove_dir_all(&work);
    placed
}

/// Download, check, unpack and try the release inside `work`. Returns the
/// unpacked folder.
fn fetch_into(
    work: &Path,
    url: &str,
    name: &str,
    ext: &str,
    sha256: &str,
    report: &dyn Fn(String),
) -> Result<PathBuf, String> {
    let archive = work.join(format!("{name}.{ext}"));
    download(url, &archive, sha256, report)?;
    report("Unpacking Node.js…".to_string());
    unpack(&archive, work, ext)?;
    let unpacked = work.join(name);
    let node = node_in(&unpacked);
    // Run it once here. A build that can't start on this machine (an old OS,
    // a libc it wasn't made for) is better found now than at the first prompt.
    let said = crate::proc::command(&node)
        .arg("--version")
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .map_err(|e| format!("The Node.js that was downloaded doesn't start here: {e}"))?;
    if version_of(&said).is_none() {
        return Err("The Node.js that was downloaded doesn't start on this computer.".to_string());
    }
    Ok(unpacked)
}

/// Stream `url` to `to`, refusing it unless its SHA-256 is `sha256`.
fn download(url: &str, to: &Path, sha256: &str, report: &dyn Fn(String)) -> Result<(), String> {
    let offline = |e: &dyn std::fmt::Display| {
        format!("Couldn't download Node.js. Check the internet connection and try again.\n\n{e}")
    };
    let mut resp = ureq::get(url)
        .config()
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        // The whole body: long enough for a slow line, not forever on a dead one.
        .timeout_recv_body(Some(Duration::from_secs(20 * 60)))
        .build()
        .header(
            "User-Agent",
            concat!("OpenPrompt/", env!("APP_VERSION"), " (desktop)"),
        )
        .call()
        .map_err(|e| offline(&e))?;
    let total = resp.body().content_length().filter(|n| *n > 0);
    let mut body = resp.body_mut().as_reader();
    let mut file =
        std::fs::File::create(to).map_err(|e| format!("Couldn't write {}: {e}", to.display()))?;
    let mut hash = Sha256::new();
    let mut chunk = vec![0u8; 64 * 1024];
    let (mut done, mut told) = (0u64, 0u64);
    report(progress_line(0, total));
    loop {
        let n = body.read(&mut chunk).map_err(|e| offline(&e))?;
        if n == 0 {
            break;
        }
        hash.update(&chunk[..n]);
        file.write_all(&chunk[..n])
            .map_err(|e| format!("Couldn't write {}: {e}", to.display()))?;
        done += n as u64;
        // A line per tenth, not per chunk.
        let step = total.map_or(8 << 20, |t| t / 10).max(1);
        if done / step > told {
            told = done / step;
            report(progress_line(done, total));
        }
    }
    file.flush().map_err(|e| e.to_string())?;
    let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if got != sha256 {
        return Err(
            "The Node.js download didn't match its published checksum, so it was thrown away. \
             Try again."
                .to_string(),
        );
    }
    Ok(())
}

/// "Downloading Node.js… 40% of 51 MB".
fn progress_line(done: u64, total: Option<u64>) -> String {
    let mb = |bytes: u64| bytes.div_ceil(1 << 20);
    match total {
        Some(total) => format!(
            "Downloading Node.js… {}% of {} MB",
            done * 100 / total,
            mb(total)
        ),
        None => format!("Downloading Node.js… {} MB", mb(done)),
    }
}

/// Unpack a release archive into `into`: `.tar.gz` on macOS and Linux, `.zip`
/// on Windows.
fn unpack(archive: &Path, into: &Path, ext: &str) -> Result<(), String> {
    let file = std::fs::File::open(archive).map_err(|e| e.to_string())?;
    let done = if ext == "zip" {
        zip::ZipArchive::new(file)
            .and_then(|mut z| z.extract(into))
            .map_err(|e| e.to_string())
    } else {
        tar::Archive::new(flate2::read::GzDecoder::new(file))
            .unpack(into)
            .map_err(|e| e.to_string())
    };
    done.map_err(|e| format!("Couldn't unpack Node.js: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_read() {
        assert_eq!(version_of("v24.11.1"), Some((24, 11, 1)));
        assert_eq!(version_of("v22.3.0\n"), Some((22, 3, 0)));
        assert_eq!(version_of("node-v24.22.2-darwin-arm64"), Some((24, 22, 2)));
        assert_eq!(version_of("v23.0.0-nightly2024"), Some((23, 0, 0)));
        assert_eq!(version_of("24.11.1"), None);
        assert_eq!(version_of("copilot version: v1.2"), None);
        assert_eq!(version_of(""), None);
    }

    #[test]
    fn every_build_names_a_real_archive() {
        for (platform, ext, sha256) in BUILDS {
            assert!(matches!(*ext, "tar.gz" | "zip"), "{platform}");
            assert_eq!(platform.starts_with("win-"), *ext == "zip", "{platform}");
            assert_eq!(sha256.len(), 64, "{platform}");
            assert!(sha256.bytes().all(|b| b.is_ascii_hexdigit()), "{platform}");
        }
        // The machines the app is built for all have one.
        assert!(available());
    }

    #[test]
    fn newest_usable_release_is_picked() {
        let root = std::env::temp_dir().join(format!("op-node-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let put = |release: &str| {
            let node = node_in(&root.join(release));
            std::fs::create_dir_all(node.parent().unwrap()).unwrap();
            std::fs::write(&node, "").unwrap();
            node
        };
        assert_eq!(newest_in(&root), None);
        // Too old to run the adapters: not ours to use.
        put("node-v20.9.0-darwin-arm64");
        assert_eq!(newest_in(&root), None);
        let old = put("node-v22.4.0-darwin-arm64");
        assert_eq!(newest_in(&root), Some(old));
        let new = put("node-v24.22.2-darwin-arm64");
        // A half-fetched folder, and one with no `node` in it, are not releases.
        std::fs::create_dir_all(root.join(".fetch-123")).unwrap();
        std::fs::create_dir_all(root.join("node-v26.0.0-darwin-arm64")).unwrap();
        assert_eq!(newest_in(&root), Some(new));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Both archive kinds, since the Windows one never runs on the machine
    /// this is built on.
    #[test]
    fn release_archives_unpack() {
        let work = std::env::temp_dir().join(format!("op-unpack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&work);
        std::fs::create_dir_all(&work).unwrap();

        let tgz = work.join("node.tar.gz");
        let gz = flate2::write::GzEncoder::new(
            std::fs::File::create(&tgz).unwrap(),
            flate2::Compression::fast(),
        );
        let mut tar = tar::Builder::new(gz);
        let mut header = tar::Header::new_gnu();
        header.set_size(2);
        header.set_mode(0o755);
        header.set_cksum();
        tar.append_data(&mut header, "node-v1/bin/node", &b"ok"[..])
            .unwrap();
        tar.into_inner().unwrap().finish().unwrap();
        unpack(&tgz, &work.join("unix"), "tar.gz").unwrap();
        assert!(work.join("unix/node-v1/bin/node").is_file());

        let zipped = work.join("node.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&zipped).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("node-v1/node.exe", options).unwrap();
        zip.write_all(b"ok").unwrap();
        zip.start_file("node-v1/node_modules/npm/bin/npm-cli.js", options)
            .unwrap();
        zip.write_all(b"ok").unwrap();
        zip.finish().unwrap();
        unpack(&zipped, &work.join("win"), "zip").unwrap();
        assert!(work.join("win/node-v1/node.exe").is_file());
        assert!(work
            .join("win/node-v1/node_modules/npm/bin/npm-cli.js")
            .is_file());

        // Not an archive at all: an error, not a panic or an empty success.
        std::fs::write(work.join("junk.zip"), "not a zip").unwrap();
        assert!(unpack(&work.join("junk.zip"), &work.join("junk"), "zip").is_err());
        let _ = std::fs::remove_dir_all(&work);
    }

    #[test]
    fn progress_reads_as_a_sentence() {
        assert_eq!(
            progress_line(0, Some(53_068_959)),
            "Downloading Node.js… 0% of 51 MB"
        );
        assert_eq!(
            progress_line(26_534_480, Some(53_068_959)),
            "Downloading Node.js… 50% of 51 MB"
        );
        assert_eq!(progress_line(3 << 20, None), "Downloading Node.js… 3 MB");
    }
}
