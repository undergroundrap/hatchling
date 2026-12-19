//! The speech models' files (WO-049): which they are, and putting them where
//! only root can change them.
//!
//! - **Built in.** Each file's address, size and SHA-256 are part of this
//!   program, with whom to credit. Nothing a download says changes them.
//! - **Root places, and never parses.** The part that talks to the network is
//!   a process of its own with no rights ([`fetch_main`]): it's told a file's
//!   name, and writes what comes to the one file it's handed. Root copies that,
//!   hashing as it copies, and only a copy with the right hash gets the file's
//!   name ([`place`]). A fetcher that was taken over can give root wrong bytes,
//!   and root refuses them.
//! - **Why a copy.** The fetcher could leave something behind that still holds
//!   the file it wrote. The copy is a file it never held.
//! - **Read-only to Hatchling.** The service can read the files and not change
//!   them: were it taken over, the models would still be the ones pinned here.
//! - **It goes on.** A download that broke off is kept, and the next call
//!   fetches the rest. A file already in place and whole isn't fetched again.

use std::fs::{File, OpenOptions, Permissions};
use std::io::{BufRead as _, BufReader, Read, Seek as _, Write};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use hatchling_egress::TlsClient;
use hatchling_egress::download::{DownloadError, Wanted, download};
use hatchling_egress::web::WebUrl;
use sha2::{Digest as _, Sha256};

/// Where the speech models are: root's, and readable by everyone.
pub const SPEECH_DIR: &str = "/usr/local/share/hatchling/speech";

/// Room left free beside the files, so placing them never fills the disk.
const SPARE_BYTES: u64 = 512 * 1024 * 1024;

/// How much is copied and hashed at a time.
const PIECE_BYTES: usize = 64 * 1024;

/// The fetcher's subcommand: `hatchling-broker speech-fetch <name>`, started
/// only by [`fetched_by`].
pub const SPEECH_FETCH_SUBCOMMAND: &str = "speech-fetch";

/// The least time between two words of how far a download has come.
const WORD_EVERY: Duration = Duration::from_millis(500);

/// The longest line read from the fetcher.
const MAX_LINE_BYTES: u64 = 512;

/// What a line of the fetcher's that says why it failed starts with. Its
/// others are how many bytes it holds.
const FAILED: &str = "failed: ";

/// One of a speech model's files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpeechFile {
    /// Its name in [`SPEECH_DIR`].
    pub name: &'static str,
    /// Where it's fetched from, at a fixed revision.
    pub url: &'static str,
    /// Its size in bytes.
    pub size: u64,
    /// Its SHA-256, as 64 lowercase hex digits.
    pub sha256: &'static str,
    /// Whom its licence asks to credit, and the licence.
    pub credit: &'static str,
}

/// The listener's credit: the model's makers, and who put it in this form.
const PARAKEET: &str = "Parakeet TDT 0.6B v3 by NVIDIA, CC-BY-4.0; converted to ONNX by csukuangfj for sherpa-onnx (Hugging Face)";

/// As [`PARAKEET`], for the files another project converted.
const PARAKEET_DECODER: &str =
    "Parakeet TDT 0.6B v3 by NVIDIA, CC-BY-4.0; converted to ONNX by istupakov (Hugging Face)";

/// The listener's files: sound to words.
pub const LISTENER: [SpeechFile; 3] = [
    SpeechFile {
        name: "listener-encoder.onnx",
        url: "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/resolve/47ae16ffe8296c615b38407145d645adf5f9e8c0/encoder.int8.onnx",
        size: 653_312_901,
        sha256: "269c3819b33395c9a85b68afa6378d76cb52ccb2f38cb9e657285c23e0a1ebe8",
        credit: PARAKEET,
    },
    SpeechFile {
        name: "listener-decoder.onnx",
        url: "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/12905fe4f1766394867ef901b8ef4673a1f4fe2b/decoder_joint-model.onnx",
        size: 72_520_894,
        sha256: "71908bef686a06e9be1c75479cc9137bd577709ad1384bd197e432c1dc1da583",
        credit: PARAKEET_DECODER,
    },
    SpeechFile {
        name: "listener-words.txt",
        url: "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/12905fe4f1766394867ef901b8ef4673a1f4fe2b/vocab.txt",
        size: 93_939,
        sha256: "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
        credit: PARAKEET_DECODER,
    },
];

/// How one of the files stands in a directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stands {
    /// There, whole, and the one pinned.
    Right,
    /// Something is there, and it isn't the one pinned.
    Wrong,
    /// Not there.
    Missing,
}

/// How `file` stands in `dir`: all of it is read.
///
/// # Errors
///
/// When what's there can't be read, saying why.
pub fn stands(dir: &Path, file: &SpeechFile) -> Result<Stands, String> {
    let path = dir.join(file.name);
    let said = |error: std::io::Error| format!("cannot read {}: {error}", path.display());
    let mut found = match File::open(&path) {
        Ok(found) => found,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Stands::Missing),
        Err(error) => return Err(said(error)),
    };
    if found.metadata().map_err(said)?.len() != file.size {
        return Ok(Stands::Wrong);
    }
    let hash = copy_hashing(&mut found, &mut std::io::sink(), file.size).map_err(said)?;
    Ok(if hash == file.sha256 {
        Stands::Right
    } else {
        Stands::Wrong
    })
}

/// Puts each of `files` in `dir`, which only root can change, unless it's
/// there and right already: `fetch` is given the file and where to write it,
/// with what an earlier call left there.
///
/// Every file that has its name in `dir` when this returns, whatever it
/// returns, is either right or as it was before.
///
/// # Errors
///
/// Why a file couldn't be put there: no room, `fetch`'s reason, or that what
/// it brought isn't the file.
pub fn place(
    dir: &Path,
    files: &[SpeechFile],
    fetch: &mut dyn FnMut(&SpeechFile, &File) -> Result<(), String>,
) -> Result<(), String> {
    let mut wanted = Vec::new();
    for file in files {
        if stands(dir, file)? != Stands::Right {
            wanted.push(file);
        }
    }
    let free = hatchling_sys::space(dir).map_err(|error| error.to_string())?;
    room(&wanted, free.available)?;
    for file in wanted {
        let part = dir.join(format!(".{}.part", file.name));
        let held = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&part)
            .map_err(|error| format!("cannot write {}: {error}", part.display()))?;
        fetch(file, &held).map_err(|why| format!("{}: {why}", file.name))?;
        take(dir, file, held)?;
        std::fs::remove_file(&part)
            .map_err(|error| format!("cannot remove {}: {error}", part.display()))?;
    }
    Ok(())
}

/// Whether `free` bytes are enough to place `wanted`: all of them, the largest
/// twice (as it came, and its copy), and [`SPARE_BYTES`].
fn room(wanted: &[&SpeechFile], free: u64) -> Result<(), String> {
    let largest = wanted.iter().map(|file| file.size).max().unwrap_or(0);
    let all: u64 = wanted.iter().map(|file| file.size).sum();
    let needed = all + largest + SPARE_BYTES;
    if wanted.is_empty() || free >= needed {
        return Ok(());
    }
    Err(format!(
        "the speech models need {} MB of room here, and {} MB is free",
        needed.div_ceil(1_000_000),
        free / 1_000_000
    ))
}

/// Gives `file` its name in `dir`, as a copy of what `came`, if that's what it
/// holds. What isn't is emptied, so the next call starts over.
fn take(dir: &Path, file: &SpeechFile, mut came: File) -> Result<(), String> {
    let new = dir.join(format!(".{}.new", file.name));
    let said = |error: std::io::Error| format!("cannot put {} in place: {error}", file.name);
    match std::fs::remove_file(&new) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(said(error)),
        Ok(()) | Err(_) => {}
    }
    let mut copy = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&new)
        .map_err(said)?;
    came.rewind().map_err(said)?;
    let hash = copy_hashing(&mut came, &mut copy, file.size).map_err(said)?;
    if hash != file.sha256 {
        came.set_len(0).map_err(said)?;
        std::fs::remove_file(&new).map_err(said)?;
        return Err(format!(
            "{}: what came isn't the file expected, so it was thrown away",
            file.name
        ));
    }
    copy.set_permissions(Permissions::from_mode(0o644))
        .map_err(said)?;
    copy.sync_all().map_err(said)?;
    std::fs::rename(&new, dir.join(file.name)).map_err(said)?;
    File::open(dir).and_then(|dir| dir.sync_all()).map_err(said)
}

/// Copies at most `size` bytes of `from` to `to`, and gives the SHA-256 of what
/// was written, as lowercase hex.
fn copy_hashing(from: &mut impl Read, to: &mut impl Write, size: u64) -> std::io::Result<String> {
    let mut hash = Sha256::new();
    let mut from = from.take(size);
    let mut piece = vec![0; PIECE_BYTES];
    loop {
        let read = from.read(&mut piece)?;
        let got = piece.get(..read).unwrap_or_default();
        if got.is_empty() {
            return Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect());
        }
        hash.update(got);
        to.write_all(got)?;
    }
}

/// Has `fetcher`, this program as a process of its own, fetch `file` into
/// `part`, and says to `said` how many bytes it holds each time it says so.
///
/// It's given nothing else of this process's: `part` as its stdin, and no
/// setting. What it says is read as a number, or as a reason cut short and
/// without control characters, since it talks to the network.
///
/// # Errors
///
/// Its reason, or that it couldn't be started or ended badly.
pub fn fetched_by(
    mut fetcher: Command,
    file: &SpeechFile,
    part: &File,
    said: &mut dyn FnMut(u64),
) -> Result<(), String> {
    let failed = |error: std::io::Error| format!("the download couldn't be started: {error}");
    let mut child = fetcher
        .args([SPEECH_FETCH_SUBCOMMAND, file.name])
        .env_clear()
        .stdin(Stdio::from(part.try_clone().map_err(failed)?))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(failed)?;
    let mut why = None;
    if let Some(out) = child.stdout.take() {
        let mut out = BufReader::new(out);
        loop {
            let mut line = Vec::new();
            match out
                .by_ref()
                .take(MAX_LINE_BYTES)
                .read_until(b'\n', &mut line)
            {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            let line = String::from_utf8_lossy(&line);
            if let Some(reason) = line.strip_prefix(FAILED) {
                why = Some(
                    reason
                        .chars()
                        .filter(|c| !c.is_control())
                        .collect::<String>(),
                );
            } else if let Ok(held) = line.trim().parse::<u64>() {
                said(held.min(file.size));
            }
        }
    }
    let ended = child
        .wait()
        .map_err(|error| format!("the download couldn't be waited for: {error}"))?;
    if ended.success() {
        return Ok(());
    }
    Err(why.unwrap_or_else(|| format!("the download ended without saying why ({ended})")))
}

/// `hatchling-broker speech-fetch <name>`: fetches that file into this
/// process's stdin. Started by root, it gives up every right first.
#[must_use]
pub fn fetch_main(name: Option<&str>) -> ExitCode {
    let mut out = std::io::stdout();
    let fetched = without_rights().and_then(|mut part| {
        let file = LISTENER
            .iter()
            .find(|file| Some(file.name) == name)
            .ok_or_else(|| String::from("it names no file of a speech model"))?;
        fetch(file, &mut part, &mut out, download)
    });
    match fetched {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            let _ = writeln!(out, "{FAILED}{why}");
            ExitCode::FAILURE
        }
    }
}

/// Becomes the egress authority's user for good, when run as root, and takes
/// the file it was handed.
fn without_rights() -> Result<File, String> {
    let user = crate::egress_authority::egress_user().map_err(|error| error.to_string())?;
    if let Some((uid, gid)) = user {
        hatchling_sys::drop_to(uid, gid).map_err(|error| error.to_string())?;
    }
    hatchling_sys::take_stdin()
        .map(File::from)
        .map_err(|error| error.to_string())
}

/// Fetches `file` into `part` with `download`, saying to `out` how many bytes it
/// holds: now and then, and at the end.
fn fetch(
    file: &SpeechFile,
    part: &mut File,
    out: &mut impl Write,
    download: impl FnOnce(
        &TlsClient,
        &Wanted<'_>,
        &mut File,
        &mut dyn FnMut(u64),
    ) -> Result<(), DownloadError>,
) -> Result<(), String> {
    let url = WebUrl::parse(file.url).map_err(|refusal| refusal.to_string())?;
    let wanted = Wanted {
        url: &url,
        size: file.size,
        sha256: digest(file.sha256).ok_or_else(|| String::from("its SHA-256 isn't one"))?,
    };
    let tls = TlsClient::bundled().map_err(|error| error.to_string())?;
    let mut last: Option<Instant> = None;
    download(&tls, &wanted, part, &mut |held| {
        if held == file.size || last.is_none_or(|last| last.elapsed() >= WORD_EVERY) {
            let _ = writeln!(out, "{held}");
            last = Some(Instant::now());
        }
    })
    .map_err(|error| error.to_string())
}

/// The 32 bytes that 64 hex digits write.
fn digest(hex: &str) -> Option<[u8; 32]> {
    let mut bytes = [0; 32];
    if hex.len() != 64 || !hex.bytes().all(|digit| digit.is_ascii_hexdigit()) {
        return None;
    }
    for (at, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(hex.get(at * 2..at * 2 + 2)?, 16).ok()?;
    }
    Some(bytes)
}

#[cfg(test)]
#[path = "speech_files_tests.rs"]
mod tests;
