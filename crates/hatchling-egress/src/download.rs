//! Fetching one large file whose size and hash are known beforehand: a
//! speech model, say (WO-049).
//!
//! - **The hash decides.** A file counts only when it's whole and its
//!   SHA-256 is the one built into Hatchling. Who served it doesn't matter,
//!   so a redirect to another site is followed: file hosts send large files
//!   on to a server near you.
//! - **Nothing inside the network.** Every host, each redirect's too, is
//!   resolved and refused if any address of it is internal, then pinned
//!   ([`crate::web::resolved`]).
//! - **It goes on where it stopped.** What the file already holds is read
//!   back and hashed, and only the rest is asked for. If the whole turns
//!   out wrong, it's fetched once more from nothing when an earlier call had
//!   left a part: that may have been what was wrong.
//! - **Bounded.** An answer that isn't exactly as long as what's missing is
//!   refused before a byte of it is kept, so a file is never longer than it
//!   should be. Redirects, tries that bring nothing, and the time in all
//!   have limits.
//! - **Never held in memory.** Each piece is written as it comes.

use std::fs::File;
use std::io::{BufReader, Read, Seek as _, SeekFrom, Write as _};
use std::net::{IpAddr, SocketAddr, ToSocketAddrs as _};
use std::time::{Duration, Instant};

use sha2::{Digest as _, Sha256};

use crate::web::{FetchError, WebUrl};
use crate::{EgressRequest, TlsClient, is_internal};

/// The most redirects one try follows.
pub const MAX_REDIRECTS: usize = 5;

/// How many tries in a row may bring nothing before a download gives up.
pub const FRUITLESS_TRIES: u32 = 5;

/// The most a download takes in all, five hours: a gigabyte at about half a
/// megabit a second.
pub const DOWNLOAD_TIME: Duration = Duration::from_secs(18_000);

/// How much is read, hashed and written at a time.
const PIECE_BYTES: usize = 64 * 1024;

/// A file to fetch, known beforehand.
#[derive(Debug, Clone, Copy)]
pub struct Wanted<'a> {
    /// Where it's asked for.
    pub url: &'a WebUrl,
    /// Its size in bytes.
    pub size: u64,
    /// Its SHA-256.
    pub sha256: [u8; 32],
}

/// Why a download failed.
#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    /// A site couldn't be reached, or may not be.
    #[error(transparent)]
    Site(#[from] FetchError),
    /// More than [`MAX_REDIRECTS`] redirects.
    #[error("the site sent the download on more than {MAX_REDIRECTS} times")]
    TooManyRedirects,
    /// An answer other than the file or a redirect.
    #[error("the site answered with status {0}")]
    Status(u16),
    /// An answer that isn't as long as what's missing, or doesn't say how
    /// long it is or which part of the file it holds.
    #[error("the site offered a file of another size")]
    WrongSize,
    /// An answer that isn't the file's own bytes, but some coding of them.
    #[error("the site sent the file in a coding that wasn't asked for")]
    Coded,
    /// A whole file with another hash. It's been emptied.
    #[error("the file isn't the one expected: its SHA-256 differs")]
    WrongHash,
    /// It took longer than [`DOWNLOAD_TIME`]. What came is kept.
    #[error("the download took too long")]
    TooSlow,
    /// The file couldn't be read or written.
    #[error("the download couldn't be written: {0}")]
    Disk(#[from] std::io::Error),
}

impl DownloadError {
    /// Whether the same request may work in a moment.
    const fn may_pass(&self) -> bool {
        matches!(
            self,
            Self::Site(FetchError::Failed | FetchError::Unresolved) | Self::Status(429 | 500..=599)
        )
    }
}

/// How a download reaches the network and waits: the system's ways, or a
/// test's.
struct Ways<R, I, P> {
    /// The addresses of a `host:port`.
    resolve: R,
    /// Whether an address is internal.
    internal: I,
    /// Waits.
    pause: P,
}

/// Fetches `wanted` into `file`, going on from what it already holds, and
/// says to `said` how many bytes it holds each time that grows.
///
/// When this returns `Ok`, `file` holds exactly the file wanted, and it's
/// on the disk.
///
/// # Errors
///
/// The [`DownloadError`] that says why it doesn't. What came so far is kept
/// for the next call, except after [`DownloadError::WrongHash`].
pub fn download(
    tls: &TlsClient,
    wanted: &Wanted<'_>,
    file: &mut File,
    said: &mut dyn FnMut(u64),
) -> Result<(), DownloadError> {
    let ways = Ways {
        resolve: |destination: &str| destination.to_socket_addrs().map(Iterator::collect),
        internal: is_internal,
        pause: std::thread::sleep,
    };
    download_with(tls, wanted, file, said, &ways, DOWNLOAD_TIME)
}

/// [`download`], by `ways`, in at most `time`.
fn download_with<R, I, P>(
    tls: &TlsClient,
    wanted: &Wanted<'_>,
    file: &mut File,
    said: &mut dyn FnMut(u64),
    ways: &Ways<R, I, P>,
    time: Duration,
) -> Result<(), DownloadError>
where
    R: Fn(&str) -> std::io::Result<Vec<SocketAddr>>,
    I: Fn(IpAddr) -> bool,
    P: Fn(Duration),
{
    let started = Instant::now();
    let until = started.checked_add(time).unwrap_or(started);
    let mut held = Held::read(file, wanted.size)?;
    let mut from_nothing = held.have == 0;
    loop {
        let mut fruitless = 0;
        // The most held so far: a server that can't give a part starts the
        // file over each time, and growing back to it is nothing new.
        let mut most = held.have;
        while held.have < wanted.size {
            match attempt(tls, wanted, &mut held, said, ways, until) {
                Ok(()) => {}
                Err(error) if error.may_pass() => {
                    fruitless = if held.have > most { 0 } else { fruitless + 1 };
                    most = most.max(held.have);
                    if fruitless == FRUITLESS_TRIES {
                        return Err(error);
                    }
                    (ways.pause)(Duration::from_secs(1 << fruitless));
                }
                Err(error) => return Err(error),
            }
        }
        if held.hash.clone().finalize().as_slice() == wanted.sha256 {
            held.file.sync_all()?;
            return Ok(());
        }
        held.empty()?;
        if from_nothing {
            return Err(DownloadError::WrongHash);
        }
        from_nothing = true;
    }
}

/// The file as far as it has come.
struct Held<'f> {
    file: &'f mut File,
    hash: Sha256,
    have: u64,
}

impl<'f> Held<'f> {
    /// What `file` already holds, read back and hashed. One longer than
    /// `size` can't be the start of the file, and is emptied.
    fn read(file: &'f mut File, size: u64) -> std::io::Result<Self> {
        let mut held = Self {
            file,
            hash: Sha256::new(),
            have: 0,
        };
        if held.file.metadata()?.len() > size {
            held.empty()?;
        }
        held.file.rewind()?;
        let mut piece = vec![0; PIECE_BYTES];
        loop {
            let read = held.file.read(&mut piece)?;
            if read == 0 {
                return Ok(held);
            }
            held.count(piece.get(..read).unwrap_or_default());
        }
    }

    /// Takes the next `piece` of the file.
    fn add(&mut self, piece: &[u8]) -> std::io::Result<()> {
        self.file.write_all(piece)?;
        self.count(piece);
        Ok(())
    }

    /// Counts and hashes a piece the file holds.
    fn count(&mut self, piece: &[u8]) {
        self.hash.update(piece);
        let more = u64::try_from(piece.len()).unwrap_or(u64::MAX);
        self.have = self.have.saturating_add(more);
    }

    /// Starts over from nothing.
    fn empty(&mut self) -> std::io::Result<()> {
        self.file.set_len(0)?;
        self.hash = Sha256::new();
        self.have = 0;
        Ok(())
    }
}

/// One try: asks for what's missing, follows redirects, and keeps what
/// comes, up to the end, to where the connection broke, or to the time
/// `until`.
fn attempt<R, I, P>(
    tls: &TlsClient,
    wanted: &Wanted<'_>,
    held: &mut Held<'_>,
    said: &mut dyn FnMut(u64),
    ways: &Ways<R, I, P>,
    until: Instant,
) -> Result<(), DownloadError>
where
    R: Fn(&str) -> std::io::Result<Vec<SocketAddr>>,
    I: Fn(IpAddr) -> bool,
{
    let mut url = wanted.url.clone();
    for _ in 0..=MAX_REDIRECTS {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(DownloadError::TooSlow);
        }
        let destination = url.origin().destination();
        let addrs = crate::web::resolved(&destination, &ways.resolve, &ways.internal)?;
        let bytes = crate::local::request_bytes(&request(&url, destination, held.have), None)
            .map_err(|_| FetchError::Failed)?;
        let stream = crate::https::open(
            tls,
            &addrs,
            &url.origin().destination(),
            &bytes,
            &crate::Cut::default(),
            left,
        )
        .map_err(|_| FetchError::Failed)?;
        let mut reader = BufReader::new(stream);
        let (status, headers) =
            crate::local::read_head(&mut reader).map_err(|_| FetchError::Failed)?;
        let header = |name: &str| {
            let mut named = headers
                .iter()
                .filter(|(key, _)| key.eq_ignore_ascii_case(name));
            let first = named.next().map(|(_, value)| value.as_str());
            first.filter(|_| named.next().is_none())
        };
        let coded = headers.iter().any(|(key, value)| {
            key.eq_ignore_ascii_case("transfer-encoding")
                || key.eq_ignore_ascii_case("content-encoding") && !crate::scrub::is_identity(value)
        });
        let length = header("content-length").and_then(|length| length.parse::<u64>().ok());
        match status {
            200 | 206 if coded => return Err(DownloadError::Coded),
            206 if held.have > 0 => {
                let range = format!(
                    "bytes {}-{}/{}",
                    held.have,
                    wanted.size.saturating_sub(1),
                    wanted.size
                );
                if header("content-range") != Some(range.as_str())
                    || length != Some(wanted.size - held.have)
                {
                    return Err(DownloadError::WrongSize);
                }
            }
            // The whole file, whatever was asked for.
            200 => {
                if length != Some(wanted.size) {
                    return Err(DownloadError::WrongSize);
                }
                held.empty()?;
            }
            301 | 302 | 303 | 307 | 308 => {
                let location = header("location").ok_or(FetchError::NoLocation)?;
                url = url.join(location).map_err(FetchError::BadRedirect)?;
                continue;
            }
            other => return Err(DownloadError::Status(other)),
        }
        return keep(&mut reader, wanted.size, held, said);
    }
    Err(DownloadError::TooManyRedirects)
}

/// The request for `url`, from byte `have` on.
fn request(url: &WebUrl, destination: String, have: u64) -> EgressRequest {
    let mut headers = vec![(String::from("User-Agent"), String::from("Hatchling"))];
    if have > 0 {
        headers.push((String::from("Range"), format!("bytes={have}-")));
    }
    EgressRequest {
        method: String::from("GET"),
        destination,
        path: url.target().to_owned(),
        headers,
        body: Vec::new(),
        surrogate_b64: String::new(),
    }
}

/// Keeps what `reader` gives until the file is `size` long.
fn keep(
    reader: &mut impl Read,
    size: u64,
    held: &mut Held<'_>,
    said: &mut dyn FnMut(u64),
) -> Result<(), DownloadError> {
    held.file.seek(SeekFrom::Start(held.have))?;
    let mut rest = reader.take(size.saturating_sub(held.have));
    let mut piece = vec![0; PIECE_BYTES];
    while held.have < size {
        let read =
            crate::local::read_some(&mut rest, &mut piece).map_err(|_| FetchError::Failed)?;
        if read == 0 {
            return Err(FetchError::Failed.into());
        }
        held.add(piece.get(..read).unwrap_or_default())?;
        said(held.have);
    }
    Ok(())
}

#[cfg(test)]
#[path = "download_tests.rs"]
mod tests;
