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
//! - **Shut in.** The fetcher has a user nothing else runs as, so there's no
//!   other process it may signal or look into; no terminal; kernel limits on
//!   its memory and on the file it writes; and no other file it may write, nor
//!   program it may run (Landlock, where the kernel has it). It's the first
//!   process of a pid namespace: when it ends, or its time does, or whoever
//!   asked for it, all it started ends too ([`shut_in`]). It does have the
//!   network, this machine's own services included, as any program here does.
//! - **Why a copy.** The placed file is one the fetcher never held.
//! - **One at a time.** A call that changes the files holds a lock only root
//!   can make, so two can't mix theirs and nobody else can keep one waiting.
//! - **Read-only to Hatchling.** The service can read the files and not change
//!   them: were it taken over, the models would still be the ones pinned here.
//! - **It goes on.** A download that broke off is kept, and the next call
//!   fetches the rest. A file already in place and whole isn't fetched again.

use std::fs::{DirBuilder, File, OpenOptions, Permissions};
use std::io::{Read, Seek as _, Write};
use std::os::fd::AsFd as _;
use std::os::unix::fs::{
    DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _,
};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use hatchling_egress::TlsClient;
use hatchling_egress::download::{DOWNLOAD_TIME, DownloadError, Wanted, download};
use hatchling_egress::web::WebUrl;
use sha2::{Digest as _, Sha256};

/// Where the speech models are: root's, and readable by everyone.
pub const SPEECH_DIR: &str = "/usr/local/share/hatchling/speech";

/// Room left free beside the files, so placing them never fills the disk: half
/// a gigabyte.
const SPARE_BYTES: u64 = 500_000_000;

/// How much is copied and hashed at a time.
const PIECE_BYTES: usize = 65_536;

/// The fetcher's subcommand: `hatchling-broker speech-fetch <name>`, started
/// only by [`fetched_by`].
pub const SPEECH_FETCH_SUBCOMMAND: &str = "speech-fetch";

/// The user the fetcher runs as when root starts it; nothing else does.
pub const FETCH_USER: &str = "hatchling-fetch";

/// The memory the fetcher may map: it holds a piece of a file at a time.
/// A gigabyte is room for what starting takes.
const FETCH_MEMORY: u64 = 1_000_000_000;

/// The processes and threads the fetcher's user may have: itself, so it can't
/// get round the limit on its memory with more of them.
const FETCH_PROCESSES: u64 = 1;

/// One more than the highest descriptor the fetcher may open.
const FETCH_FILES: u64 = 64;

/// The longest the fetcher may run: the download's own time, and a little for
/// it to say it was too slow.
const FETCH_TIME: Duration = DOWNLOAD_TIME.saturating_add(Duration::from_secs(60));

/// The least time between two words of how far a download has come.
const WORD_EVERY: Duration = Duration::from_millis(500);

/// The most that's kept of a line from the fetcher.
const MAX_LINE_BYTES: usize = 512;

/// The most a pipe holds: what's read of one once its writer has ended.
const PIPE_BYTES: usize = 65_536;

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
const PARAKEET: &str = "Parakeet Ultra by Moondream, trained further from Parakeet TDT 0.6B v3 by NVIDIA, CC-BY-4.0; converted to ONNX by Masterx and drakulavich (Hugging Face)";

/// The speaker's credit, and its voices'.
const PHONON: &str =
    "Phonon 31M and its voices by Gradium, built on Pocket TTS and Mimi by Kyutai, Apache-2.0";

/// The speech models' files.
///
/// The first three are the listener's, sound to words: every weight in them was held against Moondream's own file when they
/// were pinned. The rest are the speaker's, words to sound, and the voices it
/// has.
pub const MODELS: [SpeechFile; 16] = [
    SpeechFile {
        name: "listener-encoder.onnx",
        url: "https://huggingface.co/drakulavich/parakeet-tdt-0.6b-ultra-onnx/resolve/2358d15a9854003c81547067b9f619c64c2696cd/encoder-model.int8.onnx",
        size: 655_248_516,
        sha256: "8124da5362adb8d340a02c0a7a4d5f02946592401651a3f3e75beb6f245181f1",
        credit: PARAKEET,
    },
    SpeechFile {
        name: "listener-decoder.onnx",
        url: "https://huggingface.co/drakulavich/parakeet-tdt-0.6b-ultra-onnx/resolve/2358d15a9854003c81547067b9f619c64c2696cd/decoder_joint-model.onnx",
        size: 72_520_893,
        sha256: "87cdaae0a1102f6be1cb2bb45d6a7d4d914b23b764d5fba704a82960f988f958",
        credit: PARAKEET,
    },
    SpeechFile {
        name: "listener-words.txt",
        url: "https://huggingface.co/drakulavich/parakeet-tdt-0.6b-ultra-onnx/resolve/2358d15a9854003c81547067b9f619c64c2696cd/vocab.txt",
        size: 93_939,
        sha256: "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
        credit: PARAKEET,
    },
    SpeechFile {
        name: "speaker.gguf",
        url: "https://huggingface.co/gradium/phonon-31m-en/resolve/0a1604157a6c659480e779361a61f809451d0d49/model.q8.gguf",
        size: 64_512_352,
        sha256: "a7d9aad2cd6dc66473f24a08bc6d2939030ef4d751ef82349361fbef3272dbae",
        credit: PHONON,
    },
    SpeechFile {
        name: "speaker-config.json",
        url: "https://huggingface.co/gradium/phonon-31m-en/resolve/0a1604157a6c659480e779361a61f809451d0d49/config.json",
        size: 4_634,
        sha256: "b5d0f88353638370d94035b7d73d7d6577c0554d78f8d7ecfd40490aae39ae85",
        credit: PHONON,
    },
    SpeechFile {
        name: "speaker-words.json",
        url: "https://huggingface.co/gradium/phonon-31m-en/resolve/0a1604157a6c659480e779361a61f809451d0d49/tokenizer.json",
        size: 277_967,
        sha256: "691a00068fa7b989f2f3e5ae5daa2d1a5bb319f2d5360deafcfb19a8bb6e7936",
        credit: PHONON,
    },
    SpeechFile {
        name: "voice-everly.safetensors",
        url: "https://huggingface.co/gradium/phonon-voices/resolve/48cc4f312168a83651a71485b58640f09ad4bc36/voices/vjFyp2BcCyTlUmYb.safetensors",
        size: 256_136,
        sha256: "958ea94da14f46dd48c7f64adac11ed2ad2aa45f7ccd165dfebab5272664402e",
        credit: PHONON,
    },
    SpeechFile {
        name: "voice-harper.safetensors",
        url: "https://huggingface.co/gradium/phonon-voices/resolve/48cc4f312168a83651a71485b58640f09ad4bc36/voices/4SZHfMpw-p46Ywgs.safetensors",
        size: 256_136,
        sha256: "6b3da6e2d796a20c51af892c482bd6509fb88267a221aff83c870843dee2a123",
        credit: PHONON,
    },
    SpeechFile {
        name: "voice-hadley.safetensors",
        url: "https://huggingface.co/gradium/phonon-voices/resolve/48cc4f312168a83651a71485b58640f09ad4bc36/voices/bXwrkHhURL1VFJdG.safetensors",
        size: 256_136,
        sha256: "a879938aa9a2df0a8220bdadef88137929f71e887bd91e7db205bd5fa11661d2",
        credit: PHONON,
    },
    SpeechFile {
        name: "voice-delia.safetensors",
        url: "https://huggingface.co/gradium/phonon-voices/resolve/48cc4f312168a83651a71485b58640f09ad4bc36/voices/nGzMHMPAWGaJFHOo.safetensors",
        size: 256_136,
        sha256: "a0c3dcb91b2247eca56536be9ae8e8becc1c807b1136c5fe101552d6a155b24a",
        credit: PHONON,
    },
    SpeechFile {
        name: "voice-easton.safetensors",
        url: "https://huggingface.co/gradium/phonon-voices/resolve/48cc4f312168a83651a71485b58640f09ad4bc36/voices/LMDIYE0Oa377Qh6Z.safetensors",
        size: 256_136,
        sha256: "45c582673cb20edb04ddcca2b5a8865ddfb0a82599efadb269021e87d20fbdd4",
        credit: PHONON,
    },
    SpeechFile {
        name: "voice-preston.safetensors",
        url: "https://huggingface.co/gradium/phonon-voices/resolve/48cc4f312168a83651a71485b58640f09ad4bc36/voices/qIxlZ7Ei8KvWlyQH.safetensors",
        size: 256_136,
        sha256: "6e04b84d3ae8751b22bca0a4f63936f9cb648f4f2182b2d0788071ea1c0b68a1",
        credit: PHONON,
    },
    SpeechFile {
        name: "voice-miles.safetensors",
        url: "https://huggingface.co/gradium/phonon-voices/resolve/48cc4f312168a83651a71485b58640f09ad4bc36/voices/d9XCyhjo4JhkHF1d.safetensors",
        size: 256_136,
        sha256: "eab20e4f159b48cfbc01b1885804e24f681f80e7a64f909182763a4e3361bee8",
        credit: PHONON,
    },
    SpeechFile {
        name: "voice-maeve.safetensors",
        url: "https://huggingface.co/gradium/phonon-voices/resolve/48cc4f312168a83651a71485b58640f09ad4bc36/voices/6PWnV0Nq4wu7RVBT.safetensors",
        size: 256_136,
        sha256: "56494ee67d533ad227ff0dfd0b1c13ff5aa91f1ad6e596e66c2986ba3005e844",
        credit: PHONON,
    },
    SpeechFile {
        name: "voice-hugh.safetensors",
        url: "https://huggingface.co/gradium/phonon-voices/resolve/48cc4f312168a83651a71485b58640f09ad4bc36/voices/YyKcxPG7iIgS3jsK.safetensors",
        size: 256_136,
        sha256: "3169d74b47a54d1eb15e4c243f56393abe9fe90c7e1c308ecf96ee67618b152a",
        credit: PHONON,
    },
    SpeechFile {
        name: "voice-edwin.safetensors",
        url: "https://huggingface.co/gradium/phonon-voices/resolve/48cc4f312168a83651a71485b58640f09ad4bc36/voices/zUCxzrOrugTSis03.safetensors",
        size: 256_136,
        sha256: "ff1d0735b8b45710462b1d1f846da040f970c6eb62c7c2f36dbfb8e5bde74f1e",
        credit: PHONON,
    },
];

/// The voices the speaker has, by name: each is one of [`MODELS`].
pub fn voices() -> impl Iterator<Item = &'static str> {
    MODELS.iter().filter_map(|file| {
        file.name
            .strip_prefix("voice-")?
            .strip_suffix(".safetensors")
    })
}

/// The names of the files the cell that listens works with, or the one that
/// speaks in `voice`: its own, and neither the other's nor another voice's.
pub fn worked_with(voice: Option<&str>) -> impl Iterator<Item = &'static str> {
    MODELS.iter().map(|file| file.name).filter(move |name| {
        voice.map_or_else(
            || name.starts_with("listener-"),
            |voice| {
                name.starts_with("speaker")
                    || name
                        .strip_prefix("voice-")
                        .and_then(|name| name.strip_suffix(".safetensors"))
                        .is_some_and(|name| name == voice)
            },
        )
    })
}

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

/// How `file` stands in `dir`: all of it is read. A link, a file of another
/// owner than `dir`'s, one others can write or one they can't read isn't right,
/// whatever it holds.
///
/// # Errors
///
/// When what's there can't be read, or is a directory, saying so.
pub fn stands(dir: &Path, file: &SpeechFile) -> Result<Stands, String> {
    let path = dir.join(file.name);
    let said = |error: std::io::Error| format!("cannot read {}: {error}", path.display());
    let seen = match std::fs::symlink_metadata(&path) {
        Ok(seen) => seen,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Stands::Missing),
        Err(error) => return Err(said(error)),
    };
    if seen.is_dir() {
        return Err(format!("{} is a directory: remove it", path.display()));
    }
    let owner = std::fs::metadata(dir).map_err(said)?.uid();
    let kept = seen.is_file() && seen.uid() == owner && seen.mode() & 0o066 == 0o044;
    if !kept || seen.len() != file.size {
        return Ok(Stands::Wrong);
    }
    let mut found = File::open(&path).map_err(said)?;
    let hash = copy_hashing(&mut found, &mut std::io::sink(), file.size).map_err(said)?;
    Ok(if hash == file.sha256 {
        Stands::Right
    } else {
        Stands::Wrong
    })
}

/// Whether each of `files` is in `dir`, by its size alone: what they hold was
/// checked as root put them where nobody else writes, and [`stands`] reads them.
#[must_use]
pub fn all_there(dir: &Path, files: &[SpeechFile]) -> bool {
    files.iter().all(|file| {
        std::fs::symlink_metadata(dir.join(file.name))
            .is_ok_and(|there| there.is_file() && there.len() == file.size)
    })
}

/// Where the files are kept.
#[derive(Debug, Clone, Copy)]
pub struct Home<'d> {
    /// The directory they're in, and `top`, the one it's looked at from: `/`,
    /// but for a test's own.
    pub dir: &'d Path,
    /// See `dir`.
    pub top: &'d Path,
    /// Who alone may change them: nobody else may write any directory from
    /// `top` down to `dir`.
    pub owner: u32,
    /// The file a command that changes them holds, which nobody else can open.
    /// It isn't in `dir`: an update makes everything there readable.
    pub lock: &'d Path,
}

/// Puts each of `files` in its `home`, made if need be, unless it's there and
/// right already: `fetch` is given the file and where to write it,
/// with what an earlier call left there.
///
/// No other call goes on beside it. What an earlier call left that's of
/// no more use is removed first.
///
/// Every file that has its name there when this returns, whatever it
/// returns, is either right or as it was before.
///
/// # Errors
///
/// Why a file couldn't be put there: another call is at it, others can write
/// its directory, no room, `fetch`'s reason, or that what it brought isn't the file.
pub fn place(
    home: &Home<'_>,
    files: &[SpeechFile],
    fetch: &mut dyn FnMut(&SpeechFile, &File) -> Result<(), String>,
) -> Result<(), String> {
    let _held = held(home)?;
    make_dir(home)?;
    fit(home)?;
    let dir = home.dir;
    let mut wanted = Vec::new();
    for file in files {
        remove(&new_path(dir, file))?;
        let part = part_path(dir, file);
        if stands(dir, file)? == Stands::Right {
            remove(&part)?;
            continue;
        }
        match std::fs::symlink_metadata(&part) {
            Ok(came) if is_ours(&came) && came.len() <= file.size => {}
            Ok(_) | Err(_) => remove(&part)?,
        }
        wanted.push(file);
    }
    let free = hatchling_sys::space(dir).map_err(|error| error.to_string())?;
    let here = half_fetched(dir, wanted.iter().copied());
    room(&wanted, here, free.available)?;
    for file in wanted {
        let part = part_path(dir, file);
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
        remove(&part)?;
    }
    Ok(())
}

/// Makes the directory of `home`, and any it's in, if it isn't there: readable
/// by everyone whatever the umask is, in one step, and only where nobody else
/// can put something in its place.
fn make_dir(home: &Home<'_>) -> Result<(), String> {
    let mut above = home.dir;
    let mut missing = Vec::new();
    while !is_there(above)? {
        missing.push(above);
        above = above.parent().unwrap_or(home.top);
    }
    if missing.is_empty() {
        return Ok(());
    }
    fit(&Home {
        dir: above,
        ..*home
    })?;
    for dir in missing.into_iter().rev() {
        hatchling_sys::with_umask(0o022, || DirBuilder::new().mode(0o755).create(dir))
            .map_err(|error| format!("cannot make {}: {error}", dir.display()))?;
    }
    Ok(())
}

/// Whether something is at `path`, a link to nothing too.
fn is_there(path: &Path) -> Result<bool, String> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("cannot look at {}: {error}", path.display())),
    }
}

/// Takes `files` out of their `home`, with what's left of any download of them,
/// and then its directory if nothing else is in it: how many bytes went.
///
/// # Errors
///
/// As for [`place`], or which couldn't be removed. The others go all the same.
pub fn clear(home: &Home<'_>, files: &[SpeechFile]) -> Result<u64, String> {
    let _held = held(home)?;
    if !made(home)? {
        return Ok(0);
    }
    let dir = home.dir;
    let mut gone = 0;
    let mut left = Vec::new();
    for file in files {
        for path in [
            dir.join(file.name),
            part_path(dir, file),
            new_path(dir, file),
        ] {
            let here = std::fs::symlink_metadata(&path).map_or(0, |seen| seen.len());
            match remove(&path) {
                Ok(()) => gone += here,
                Err(why) => left.push(why),
            }
        }
    }
    if !left.is_empty() {
        return Err(left.join("; "));
    }
    // Something else may be in it, and then it stays.
    let _ = std::fs::remove_dir(dir);
    Ok(gone)
}

/// How many bytes of `files` wait in `dir`, half fetched or half copied.
#[must_use]
pub fn half_fetched<'f>(dir: &Path, files: impl IntoIterator<Item = &'f SpeechFile>) -> u64 {
    files
        .into_iter()
        .flat_map(|file| [part_path(dir, file), new_path(dir, file)])
        .filter_map(|path| std::fs::symlink_metadata(path).ok())
        .map(|part| part.len())
        .sum()
}

/// Where what came of `file` is, until it's whole.
fn part_path(dir: &Path, file: &SpeechFile) -> PathBuf {
    dir.join(format!(".{}.part", file.name))
}

/// Where the copy of `file` is made, until it's known to be right.
fn new_path(dir: &Path, file: &SpeechFile) -> PathBuf {
    dir.join(format!(".{}.new", file.name))
}

/// Removes the file at `path`, if there is one.
fn remove(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("cannot remove {}: {error}", path.display()))
        }
        Ok(()) | Err(_) => Ok(()),
    }
}

/// Whether `file` is one this user made here, and no link to another.
fn is_ours(file: &std::fs::Metadata) -> bool {
    file.is_file() && file.uid() == hatchling_sys::euid() && file.nlink() == 1
}

/// Whether the directory of `home` is there: it may be missing, but not unfit.
///
/// # Errors
///
/// What's wrong with it, as a place to keep the files in: only its owner may be
/// able to change what's in it or put another in its place, and everyone must
/// be able to read it.
pub fn made(home: &Home<'_>) -> Result<bool, String> {
    if !is_there(home.dir)? {
        return Ok(false);
    }
    fit(home)?;
    Ok(true)
}

/// Says what's wrong with the directory of `home`, or one it's in.
fn fit(home: &Home<'_>) -> Result<(), String> {
    hatchling_sys::trusted_dir_chain_from(home.top, home.dir, &[home.owner]).map_err(|error| {
        format!(
            "{} must be kept where only user {} can change it: {error}. One that others can write is put right, as root, with chmod go-w",
            home.dir.display(),
            home.owner
        )
    })?;
    for dir in home.dir.ancestors() {
        let seen = std::fs::metadata(dir)
            .map_err(|error| format!("cannot look at {}: {error}", dir.display()))?;
        if seen.mode() & 0o055 != 0o055 {
            return Err(format!(
                "not everyone can read {}: as root, chmod 755 {0}",
                dir.display()
            ));
        }
        if dir == home.top {
            break;
        }
    }
    Ok(())
}

/// Holds `home` for this call alone.
fn held(home: &Home<'_>) -> Result<hatchling_sys::HeldLock, String> {
    hatchling_sys::try_lock(home.lock)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| String::from("another command is changing the speech models already"))
}

/// Whether `free` bytes are enough to place `wanted`, `here` bytes of which have
/// come already: the rest of them, a copy of the largest, and [`SPARE_BYTES`].
fn room(wanted: &[&SpeechFile], here: u64, free: u64) -> Result<(), String> {
    let largest = wanted.iter().map(|file| file.size).max().unwrap_or(0);
    let all: u64 = wanted.iter().map(|file| file.size).sum();
    let needed = all.saturating_sub(here) + largest + SPARE_BYTES;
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
/// holds. A copy that can't be finished is taken away: on a full disk it's
/// what fills it.
fn take(dir: &Path, file: &SpeechFile, came: File) -> Result<(), String> {
    let new = new_path(dir, file);
    let taken = copy_over(dir, file, &new, came);
    if taken.is_err() {
        let _ = remove(&new);
    }
    taken
}

/// Does [`take`]'s work by way of `new`. What came and isn't `file` is emptied,
/// so the next call starts over.
fn copy_over(dir: &Path, file: &SpeechFile, new: &Path, mut came: File) -> Result<(), String> {
    let said = |error: std::io::Error| format!("cannot put {} in place: {error}", file.name);
    let mut copy = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(new)
        .map_err(said)?;
    came.rewind().map_err(said)?;
    let hash = copy_hashing(&mut came, &mut copy, file.size).map_err(said)?;
    if hash != file.sha256 {
        came.set_len(0).map_err(said)?;
        return Err(format!(
            "{}: what came isn't the file expected, so it was thrown away",
            file.name
        ));
    }
    copy.set_permissions(Permissions::from_mode(0o644))
        .map_err(said)?;
    copy.sync_all().map_err(said)?;
    std::fs::rename(new, dir.join(file.name)).map_err(said)?;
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
            return Ok(hex(&hash.finalize()));
        }
        hash.update(got);
        to.write_all(got)?;
    }
}

/// `bytes` as lowercase hex.
fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        // Writing to a String doesn't fail.
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Has `fetcher`, this program as a process of its own, fetch `file` into
/// `part`, and says to `said` now and then how many bytes it holds.
///
/// It's given nothing else of this process's: `part` as its stdin, no setting,
/// and no file this process has open. What it says is read as a number, or as a
/// reason cut short and kept to plain letters, since it talks to the network.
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
    // Rust's own are closed as a program starts; one this process was itself
    // started with isn't, until it's marked.
    hatchling_sys::cloexec_fds_above_stderr().map_err(|error| error.to_string())?;
    let mut child = fetcher
        .args([SPEECH_FETCH_SUBCOMMAND, file.name])
        .arg(std::process::id().to_string())
        .env_clear()
        .stdin(Stdio::from(part.try_clone().map_err(failed)?))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(failed)?;
    let watch = match hatchling_sys::watch_child(child.id()) {
        Ok(watch) => watch,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error.to_string());
        }
    };
    let mut heard = Heard {
        size: file.size,
        said,
        last: None,
        why: None,
    };
    if let Some(mut out) = child.stdout.take() {
        heard.listen(&mut out, |out| watch.readable_or_ended(out.as_fd()));
    }
    let why = heard.why;
    let ended = child
        .wait()
        .map_err(|error| format!("the download couldn't be waited for: {error}"))?;
    if ended.success() {
        return Ok(());
    }
    Err(why.unwrap_or_else(|| format!("the download ended without saying why ({ended})")))
}

/// What's been heard of a fetcher.
struct Heard<'s> {
    /// The size of the file it fetches.
    size: u64,
    /// What's told how much it holds.
    said: &'s mut dyn FnMut(u64),
    /// What that was last told, and when.
    last: Option<(u64, Instant)>,
    /// Why it failed, if it said.
    why: Option<String>,
}

impl Heard<'_> {
    /// Takes every line of `out`, until it's closed or the fetcher has ended.
    /// `ready` waits, and says whether there's something to read and whether
    /// the fetcher has ended.
    fn listen<R: Read>(&mut self, out: &mut R, ready: impl Fn(&R) -> (bool, bool)) {
        let mut line = Vec::new();
        let mut piece = vec![0; PIPE_BYTES];
        // Once it has ended, what it said is in the pipe already. Something it
        // left behind may hold the pipe open, or go on writing to it, and
        // isn't waited for.
        let mut left = PIPE_BYTES;
        while left > 0 {
            let (readable, ended) = ready(out);
            if !readable {
                break;
            }
            let read = out.read(&mut piece).unwrap_or(0);
            let got = piece.get(..read).unwrap_or_default();
            if got.is_empty() {
                break;
            }
            for &byte in got {
                if byte == b'\n' {
                    self.line(&line);
                    line.clear();
                } else if line.len() < MAX_LINE_BYTES {
                    line.push(byte);
                }
            }
            if ended {
                left = left.saturating_sub(read);
            }
        }
        self.line(&line);
    }

    /// Takes a line: how much it holds, passed on now and then and when it's
    /// the whole file, or why it failed. Any other is nothing.
    fn line(&mut self, line: &[u8]) {
        let line = String::from_utf8_lossy(line);
        if let Some(reason) = line.strip_prefix(FAILED) {
            self.why = Some(reason.chars().filter(|c| matches!(c, ' '..='~')).collect());
        } else if let Ok(held) = line.trim().parse::<u64>() {
            let held = held.min(self.size);
            let due = self.last.is_none_or(|(was, at)| {
                was != held && (held == self.size || at.elapsed() >= WORD_EVERY)
            });
            if due {
                (self.said)(held);
                self.last = Some((held, Instant::now()));
            }
        }
    }
}

/// `hatchling-broker speech-fetch <name> <pid>`: fetches that file into this
/// process's stdin, for its parent `pid`. Started by root, what fetches is
/// [`shut_in`].
#[must_use]
pub fn fetch_main(args: &[String]) -> ExitCode {
    let code = fetch_for(args).unwrap_or_else(|why| {
        let _ = writeln!(std::io::stdout(), "{FAILED}{why}");
        1
    });
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}

/// [`fetch_main`], giving the code to end with, or why nothing was fetched.
fn fetch_for(args: &[String]) -> Result<i32, String> {
    let [name, parent] = args else {
        return Err(String::from("it takes a file's name and who asked"));
    };
    let file = MODELS
        .iter()
        .find(|file| file.name == name)
        .ok_or_else(|| String::from("it names no file of a speech model"))?;
    let parent = parent
        .parse()
        .map_err(|_| String::from("who asked isn't a process"))?;
    let run = || {
        let mut out = std::io::stdout();
        let fetched = hatchling_sys::take_stdin()
            .map_err(|error| error.to_string())
            .and_then(|part| fetch(file, &mut File::from(part), &mut out, download));
        match fetched {
            Ok(()) => 0,
            Err(why) => {
                let _ = writeln!(out, "{FAILED}{why}");
                1
            }
        }
    };
    // Run by hand, it has the rights of whoever runs it, and no more.
    crate::keeper::service_user(FETCH_USER, "its downloads")?.map_or_else(
        || Ok(run()),
        |user| shut_in(user, parent, file.size, FETCH_TIME, run),
    )
}

/// Runs `run` as `user`, its uid and gid, in a process with no rights, no
/// terminal and no say over any other, and gives the code it ended with.
///
/// It may write only to files it's handed, none longer than `bytes`, and run no
/// program: that's Landlock's, where the kernel has it. It ends by `time`, or when
/// `parent`, this process's, does, and with it all it started: it's the first
/// process of a pid namespace. This process stays outside as root, and touches
/// nothing `run` brings.
///
/// For a process that has done nothing yet, as root: it makes a session of its
/// own and takes on the limits itself.
///
/// # Errors
///
/// Why it couldn't be shut in, when `run` wasn't called; or that it was still
/// running at `time`.
pub fn shut_in(
    (uid, gid): (u32, u32),
    parent: i32,
    bytes: u64,
    time: Duration,
    run: impl FnOnce() -> i32,
) -> Result<i32, String> {
    use hatchling_sys::{ForkResult, Limit};
    let ready = || -> Result<_, hatchling_sys::Error> {
        let parent = hatchling_sys::watch_parent(parent)?;
        hatchling_sys::own_session()?;
        hatchling_sys::hold_to(Limit::FileSize, bytes)?;
        hatchling_sys::hold_to(Limit::AddressSpace, FETCH_MEMORY)?;
        hatchling_sys::hold_to(Limit::Processes, FETCH_PROCESSES)?;
        hatchling_sys::hold_to(Limit::OpenFiles, FETCH_FILES)?;
        hatchling_sys::unshare_pid()?;
        Ok((parent, hatchling_sys::self_pidfd()?, hatchling_sys::fork()?))
    };
    let (parent, me, forked) = ready().map_err(|error| error.to_string())?;
    match forked {
        ForkResult::Child => {
            // Changing user takes away the signal that ends it with its
            // parent, so that's asked for again after.
            let shut = hatchling_sys::drop_to(uid, gid)
                .and_then(|()| hatchling_sys::set_pdeathsig(me.as_fd()))
                .and_then(|()| only_reads());
            hatchling_sys::exit_child(match shut {
                Ok(()) => run(),
                Err(error) => {
                    let _ = writeln!(std::io::stdout(), "{FAILED}{error}");
                    1
                }
            })
        }
        ForkResult::Parent { child } => child
            .wait_with_parent(&parent, time)
            .map(hatchling_sys::child_exit_code)
            .map_err(|_| String::from("the download didn't end in time")),
    }
}

/// Holds this process, for good, to reading files: it may open none to write,
/// and run none. A kernel without Landlock leaves it to its user's rights.
fn only_reads() -> Result<(), hatchling_sys::Error> {
    use hatchling_sys::landlock::{Access, Confinement};
    let Some(mut held) = Confinement::new()? else {
        return Ok(());
    };
    held.allow(Path::new("/"), Access::Read)?;
    held.restrict_self()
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
