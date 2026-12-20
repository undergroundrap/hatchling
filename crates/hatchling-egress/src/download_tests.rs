use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::mpsc::Receiver;

use super::*;
use crate::https::tests::{Ending, Pki, pki, serve};

/// Bytes that differ from place to place, so a piece kept at the wrong one
/// shows: longer than one piece.
fn body() -> Vec<u8> {
    (0..PIECE_BYTES * 2 + 100)
        .map(|at| u8::try_from(at % 251).unwrap())
        .collect()
}

fn sha(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// A file of a test's own, holding `bytes`, gone when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn holding(name: &str, bytes: &[u8]) -> Self {
        let path = std::env::temp_dir().join(format!("hatchling-dl-{}-{name}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        Self(path)
    }

    fn open(&self) -> File {
        File::options()
            .read(true)
            .write(true)
            .open(&self.0)
            .unwrap()
    }

    fn holds(&self) -> Vec<u8> {
        std::fs::read(&self.0).unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// An answer: its status, headers and body.
fn answer(status: &str, headers: &[String], body: &[u8]) -> Vec<u8> {
    let mut answer = format!("HTTP/1.1 {status}\r\n").into_bytes();
    for header in headers {
        answer.extend_from_slice(header.as_bytes());
        answer.extend_from_slice(b"\r\n");
    }
    answer.extend_from_slice(b"\r\n");
    answer.extend_from_slice(body);
    answer
}

/// The whole file, said to be as long as it is.
fn whole(body: &[u8]) -> Vec<u8> {
    answer("200 OK", &[format!("Content-Length: {}", body.len())], body)
}

/// The file from byte `from` on.
fn rest(body: &[u8], from: usize) -> Vec<u8> {
    let part = body.get(from..).unwrap();
    answer(
        "206 Partial Content",
        &[
            format!("Content-Length: {}", part.len()),
            format!(
                "Content-Range: bytes {from}-{}/{}",
                body.len() - 1,
                body.len()
            ),
        ],
        part,
    )
}

fn sent_on(to: &str) -> Vec<u8> {
    answer(
        "302 Found",
        &[format!("Location: {to}"), String::from("Content-Length: 5")],
        b"moved",
    )
}

/// What a download came to.
struct Outcome {
    result: Result<(), DownloadError>,
    /// The request heads the servers read, in order.
    asked: Vec<String>,
    /// The `host:port` names looked up, in order.
    looked_up: Vec<String>,
    /// How often it waited, and how long each time.
    waited: Vec<Duration>,
    /// What it said it held, in order.
    said: Vec<u64>,
}

impl Outcome {
    /// The head of the request the server at `nth` read.
    fn ask(&self, nth: usize) -> &str {
        self.asked.get(nth).unwrap()
    }
}

/// One server's answer: whose certificate it has, what it says, and how it
/// ends.
type Answer<'a> = (&'a Pki, Vec<u8>, Ending);

/// Downloads a file of `size` and `sha256` from `https://files.example/big`
/// into `file`, each request answered by the next of `answers`.
fn run(size: usize, sha256: [u8; 32], file: &Scratch, answers: Vec<Answer<'_>>) -> Outcome {
    run_within(size, sha256, file, answers, DOWNLOAD_TIME, |_| false)
}

fn run_within(
    size: usize,
    sha256: [u8; 32],
    file: &Scratch,
    answers: Vec<Answer<'_>>,
    time: Duration,
    internal: impl Fn(IpAddr) -> bool,
) -> Outcome {
    let roots: String = answers
        .iter()
        .map(|(pki, ..)| pki.ca_pem.as_str())
        .collect();
    let tls = if roots.is_empty() {
        TlsClient::bundled().unwrap()
    } else {
        TlsClient::with_operator_bundle(roots.as_bytes()).unwrap()
    };
    let (addrs, heads): (Vec<SocketAddr>, Vec<Receiver<String>>) = answers
        .into_iter()
        .map(|(pki, answer, ending)| serve(pki, answer, ending))
        .unzip();
    let next = Cell::new(0);
    let looked_up = RefCell::new(Vec::new());
    let pauses = RefCell::new(Vec::new());
    let ways = Ways {
        resolve: |destination: &str| {
            looked_up.borrow_mut().push(destination.to_owned());
            let at = next.replace(next.get() + 1);
            Ok(addrs.get(at).copied().into_iter().collect())
        },
        internal,
        pause: |time| {
            pauses.borrow_mut().push(time);
            assert!(pauses.borrow().len() < 50, "it never gives up");
        },
    };
    let url = WebUrl::parse("https://files.example/big").unwrap();
    let wanted = Wanted {
        url: &url,
        size: u64::try_from(size).unwrap(),
        sha256,
    };
    let mut said = Vec::new();
    let result = download_with(
        &tls,
        &wanted,
        &mut file.open(),
        &mut |held| said.push(held),
        &ways,
        time,
    );
    // A server says what it was asked before it answers.
    let asked = heads
        .iter()
        .map_while(|head| head.try_recv().ok())
        .collect();
    Outcome {
        result,
        asked,
        looked_up: looked_up.take(),
        waited: pauses.take(),
        said,
    }
}

#[test]
fn a_file_is_fetched_whole_and_says_how_far_it_has_come() {
    let body = body();
    let site = pki("files.example");
    let file = Scratch::holding("whole", b"");
    let out = run(
        body.len(),
        sha(&body),
        &file,
        vec![(&site, whole(&body), Ending::Notify)],
    );
    out.result.as_ref().unwrap();
    assert_eq!(file.holds(), body);
    assert_eq!(out.said.last(), Some(&u64::try_from(body.len()).unwrap()));
    assert!(out.said.is_sorted_by(|before, after| before < after));
    assert_eq!(out.asked.len(), 1, "{:?}", out.asked);
    let asked = out.asked.concat();
    assert!(asked.starts_with("GET /big HTTP/1.1\r\n"), "{asked}");
    assert!(!asked.contains("Range:"), "nothing is held yet: {asked}");
    assert!(out.waited.is_empty());
}

/// A file already whole is checked, and nothing is asked for.
#[test]
fn a_file_already_whole_needs_no_network() {
    let body = body();
    let file = Scratch::holding("already", &body);
    let out = run(body.len(), sha(&body), &file, Vec::new());
    out.result.as_ref().unwrap();
    assert!(out.looked_up.is_empty());
    assert_eq!(file.holds(), body);
}

#[test]
fn a_part_already_held_is_kept_and_only_the_rest_asked_for() {
    let body = body();
    let site = pki("files.example");
    let file = Scratch::holding("part", body.get(..70_000).unwrap());
    let out = run(
        body.len(),
        sha(&body),
        &file,
        vec![(&site, rest(&body, 70_000), Ending::Notify)],
    );
    out.result.as_ref().unwrap();
    assert_eq!(file.holds(), body);
    assert!(out.ask(0).contains("\r\nRange: bytes=70000-\r\n"));
}

/// A connection that breaks loses nothing: the next try asks for the rest,
/// after a wait.
#[test]
fn a_broken_connection_goes_on_where_it_stopped() {
    let body = body();
    let site = pki("files.example");
    let file = Scratch::holding("broken", b"");
    let mut cut = whole(&body);
    cut.truncate(cut.len() - 1_000);
    let from = body.len() - 1_000;
    let out = run(
        body.len(),
        sha(&body),
        &file,
        vec![
            (&site, cut, Ending::Notify),
            (&site, rest(&body, from), Ending::Notify),
        ],
    );
    out.result.as_ref().unwrap();
    assert_eq!(file.holds(), body);
    let range = format!("\r\nRange: bytes={from}-\r\n");
    assert!(out.ask(1).contains(&range));
    assert_eq!(out.waited, [Duration::from_secs(1)]);
}

/// A server that can't give a part gives the whole: it replaces what was
/// held.
#[test]
fn the_whole_file_in_answer_to_a_part_replaces_it() {
    let body = body();
    let site = pki("files.example");
    let file = Scratch::holding("replaced", &[9; 500]);
    let out = run(
        body.len(),
        sha(&body),
        &file,
        vec![(&site, whole(&body), Ending::Notify)],
    );
    out.result.as_ref().unwrap();
    assert_eq!(file.holds(), body);
}

/// File hosts send large files on to another host, and small ones to
/// another path of their own. Each is looked up and checked afresh.
#[test]
fn redirects_are_followed_to_other_hosts_and_paths() {
    let body = body();
    let site = pki("files.example");
    let near = pki("near.example");
    let file = Scratch::holding("sent-on", b"");
    let out = run(
        body.len(),
        sha(&body),
        &file,
        vec![
            (&site, sent_on("/cache/big?sig=a%2Fb"), Ending::Notify),
            (
                &site,
                sent_on("https://near.example/x?expires=1"),
                Ending::Notify,
            ),
            (&near, whole(&body), Ending::Notify),
        ],
    );
    out.result.as_ref().unwrap();
    assert_eq!(file.holds(), body);
    assert!(
        out.ask(1)
            .starts_with("GET /cache/big?sig=a%2Fb HTTP/1.1\r\n")
    );
    assert!(out.ask(2).starts_with("GET /x?expires=1 HTTP/1.1\r\n"));
    assert_eq!(
        out.looked_up,
        ["files.example:443", "files.example:443", "near.example:443"]
    );
}

#[test]
fn a_redirect_without_end_or_to_nowhere_fails() {
    let site = pki("files.example");
    let file = Scratch::holding("round", b"");
    let round = (0..=MAX_REDIRECTS + 1)
        .map(|_| (&site, sent_on("/big"), Ending::Notify))
        .collect();
    let out = run(5, sha(b"hello"), &file, round);
    assert!(matches!(out.result, Err(DownloadError::TooManyRedirects)));
    assert_eq!(out.looked_up.len(), MAX_REDIRECTS + 1);

    let nowhere = answer("302 Found", &[String::from("Content-Length: 0")], b"");
    let out = run(
        5,
        sha(b"hello"),
        &file,
        vec![(&site, nowhere, Ending::Notify)],
    );
    assert!(matches!(
        out.result,
        Err(DownloadError::Site(FetchError::NoLocation))
    ));

    let plain = sent_on("http://files.example/big");
    let out = run(
        5,
        sha(b"hello"),
        &file,
        vec![(&site, plain, Ending::Notify)],
    );
    assert!(matches!(
        out.result,
        Err(DownloadError::Site(FetchError::BadRedirect(_)))
    ));
}

/// A name that leads inside the network is refused before a connection,
/// and not tried again.
#[test]
fn an_internal_address_is_never_connected_to() {
    let site = pki("files.example");
    let file = Scratch::holding("inside", b"");
    let out = run_within(
        5,
        sha(b"hello"),
        &file,
        vec![(&site, whole(b"hello"), Ending::Notify)],
        DOWNLOAD_TIME,
        |address| address.is_loopback(),
    );
    assert!(matches!(
        out.result,
        Err(DownloadError::Site(FetchError::Internal { .. }))
    ));
    assert_eq!(out.looked_up.len(), 1);
    assert!(out.asked.is_empty(), "it was asked: {:?}", out.asked);
    assert!(file.holds().is_empty());

    // Nor when a site outside sends the download on to it.
    let seen = Cell::new(0);
    let out = run_within(
        5,
        sha(b"hello"),
        &file,
        vec![
            (&site, sent_on("/inside"), Ending::Notify),
            (&site, whole(b"hello"), Ending::Notify),
        ],
        DOWNLOAD_TIME,
        |_| seen.replace(seen.get() + 1) == 1,
    );
    assert!(matches!(
        out.result,
        Err(DownloadError::Site(FetchError::Internal { .. }))
    ));
    assert_eq!(out.looked_up.len(), 2);
    assert_eq!(out.asked.len(), 1, "only the first was asked");
}

/// What callers use looks names up itself, and refuses the same addresses.
#[test]
fn a_download_reaches_nothing_on_this_machine() {
    let file = Scratch::holding("this-machine", b"he");
    let url = WebUrl::parse("https://localhost/big").unwrap();
    let wanted = Wanted {
        url: &url,
        size: 5,
        sha256: sha(b"hello"),
    };
    let tls = TlsClient::bundled().unwrap();
    let result = download(&tls, &wanted, &mut file.open(), &mut |_| {});
    assert!(
        matches!(
            result,
            Err(DownloadError::Site(FetchError::Internal { .. }))
        ),
        "{result:?}"
    );
    assert_eq!(file.holds(), b"he");
}

/// Nothing past the file's length is kept, whatever else the server sends.
#[test]
fn what_follows_the_file_is_not_kept() {
    let site = pki("files.example");
    let file = Scratch::holding("more", b"");
    let mut answer = whole(b"hello");
    answer.extend_from_slice(b" and more");
    let out = run(
        5,
        sha(b"hello"),
        &file,
        vec![(&site, answer, Ending::Notify)],
    );
    out.result.as_ref().unwrap();
    assert_eq!(file.holds(), b"hello");
}

/// A coded answer isn't the file's own bytes: what's held is left alone.
#[test]
fn a_coded_answer_is_refused_before_a_byte_is_kept() {
    let site = pki("files.example");
    for (name, coding, taken) in [
        ("chunked", "Transfer-Encoding: chunked", false),
        ("gzip", "Content-Encoding: gzip", false),
        ("identity", "Content-Encoding: identity", true),
    ] {
        let file = Scratch::holding(name, b"hel");
        let offered = answer(
            "206 Partial Content",
            &[
                String::from("Content-Length: 2"),
                String::from("Content-Range: bytes 3-4/5"),
                coding.to_owned(),
            ],
            b"lo",
        );
        let out = run(
            5,
            sha(b"hello"),
            &file,
            vec![(&site, offered, Ending::Notify)],
        );
        if taken {
            out.result.as_ref().unwrap();
        } else {
            assert!(matches!(out.result, Err(DownloadError::Coded)), "{name}");
            assert_eq!(file.holds(), b"hel", "{name}");
        }
    }
}

/// A server that can't give a part, and breaks off at a different place each
/// time, brings nothing new by growing back.
#[test]
fn growing_back_to_what_was_held_brings_nothing() {
    let site = pki("files.example");
    let file = Scratch::holding("back", b"");
    let answers = [4, 3, 4, 3, 4, 3, 4, 3]
        .into_iter()
        .map(|came| {
            let mut one = whole(b"hello");
            one.truncate(one.len() - (5 - came));
            (&site, one, Ending::Notify)
        })
        .collect();
    let out = run(5, sha(b"hello"), &file, answers);
    assert!(matches!(
        out.result,
        Err(DownloadError::Site(FetchError::Failed))
    ));
    assert_eq!(
        out.looked_up.len(),
        6,
        "the first, then five that brought nothing"
    );
}

/// Another file of the same size is found out, and nothing of it is left.
#[test]
fn a_file_with_another_hash_is_refused_and_emptied() {
    let site = pki("files.example");
    let file = Scratch::holding("other", b"");
    let out = run(
        5,
        sha(b"hello"),
        &file,
        vec![(&site, whole(b"jello"), Ending::Notify)],
    );
    assert!(matches!(out.result, Err(DownloadError::WrongHash)));
    assert!(file.holds().is_empty());
}

/// When what was held is the wrong part, the file is fetched once more from
/// nothing; a second wrong one isn't.
#[test]
fn a_wrong_part_is_fetched_again_from_nothing_once() {
    let site = pki("files.example");
    let file = Scratch::holding("wrong-part", b"jel");
    let out = run(
        5,
        sha(b"hello"),
        &file,
        vec![
            (&site, rest(b"hello", 3), Ending::Notify),
            (&site, whole(b"hello"), Ending::Notify),
        ],
    );
    out.result.as_ref().unwrap();
    assert_eq!(file.holds(), b"hello");

    let file = Scratch::holding("wrong-whole", b"jello");
    let out = run(
        5,
        sha(b"hello"),
        &file,
        vec![
            (&site, whole(b"cello"), Ending::Notify),
            (&site, whole(b"hello"), Ending::Notify),
        ],
    );
    assert!(matches!(out.result, Err(DownloadError::WrongHash)));
    assert_eq!(out.looked_up.len(), 1);
}

/// What's longer than the file can't be its start.
#[test]
fn a_held_file_that_is_too_long_is_started_over() {
    let site = pki("files.example");
    let file = Scratch::holding("long", b"hello and more");
    let out = run(
        5,
        sha(b"hello"),
        &file,
        vec![(&site, whole(b"hello"), Ending::Notify)],
    );
    out.result.as_ref().unwrap();
    assert_eq!(file.holds(), b"hello");
    assert!(!out.ask(0).contains("Range:"));
    // It's emptied before it's read: what was left there may be huge.
    let file = Scratch::holding("long", b"hello and more");
    assert_eq!(Held::read(&mut file.open(), 5).unwrap().have, 0);
    assert!(file.holds().is_empty());
    // One exactly as long may be the file.
    let file = Scratch::holding("long", b"hello");
    assert_eq!(Held::read(&mut file.open(), 5).unwrap().have, 5);
}

/// An answer of any other size, or another part, is refused before a byte
/// of it is kept.
#[test]
fn an_answer_of_another_size_or_part_is_refused() {
    let site = pki("files.example");
    let part = |length: usize, range: &str| {
        answer(
            "206 Partial Content",
            &[
                format!("Content-Length: {length}"),
                format!("Content-Range: {range}"),
            ],
            &vec![b'l'; length],
        )
    };
    for (name, held, offered) in [
        ("longer", "", whole(b"hello!")),
        ("shorter", "", whole(b"hell")),
        ("unsaid", "", answer("200 OK", &[], b"hello")),
        (
            "said-twice",
            "",
            answer(
                "200 OK",
                &[
                    String::from("Content-Length: 5"),
                    String::from("Content-Length: 5"),
                ],
                b"hello",
            ),
        ),
        ("other-part", "hel", part(2, "bytes 2-4/5")),
        ("other-total", "hel", part(2, "bytes 3-4/6")),
        ("other-length", "hel", part(3, "bytes 3-4/5")),
    ] {
        let file = Scratch::holding(name, held.as_bytes());
        let out = run(
            5,
            sha(b"hello"),
            &file,
            vec![(&site, offered, Ending::Notify)],
        );
        assert!(
            matches!(out.result, Err(DownloadError::WrongSize)),
            "{name}: {:?}",
            out.result
        );
        assert_eq!(file.holds(), held.as_bytes(), "{name}");
    }
}

/// A part nobody asked for isn't taken.
#[test]
fn a_part_is_only_taken_when_one_was_asked_for() {
    let site = pki("files.example");
    let file = Scratch::holding("unasked", b"");
    let out = run(
        5,
        sha(b"hello"),
        &file,
        vec![(&site, rest(b"hello", 0), Ending::Notify)],
    );
    assert!(matches!(out.result, Err(DownloadError::Status(206))));
}

/// A server in trouble is asked again, waiting longer each time, and given
/// up on after a few tries that brought nothing. A plain no is final.
#[test]
fn trouble_is_tried_again_a_few_times_and_a_no_is_final() {
    let site = pki("files.example");
    let says = |status: &str| answer(status, &[String::from("Content-Length: 0")], b"");
    let file = Scratch::holding("trouble", b"");
    let out = run(
        5,
        sha(b"hello"),
        &file,
        vec![
            (&site, says("503 Service Unavailable"), Ending::Notify),
            (&site, says("429 Too Many Requests"), Ending::Notify),
            (&site, whole(b"hello"), Ending::Notify),
        ],
    );
    out.result.as_ref().unwrap();
    assert_eq!(out.waited, [2, 4].map(Duration::from_secs));

    let file = Scratch::holding("no", b"");
    let out = run(
        5,
        sha(b"hello"),
        &file,
        vec![(&site, says("404 Not Found"), Ending::Notify)],
    );
    assert!(matches!(out.result, Err(DownloadError::Status(404))));
    assert!(out.waited.is_empty());

    // Nothing answers: every name it looks up has no address.
    let out = run(5, sha(b"hello"), &file, Vec::new());
    assert!(matches!(
        out.result,
        Err(DownloadError::Site(FetchError::Unresolved))
    ));
    assert_eq!(out.looked_up.len(), 5);
    assert_eq!(out.waited, [2, 4, 8, 16].map(Duration::from_secs));
}

/// Tries that each bring something don't count towards giving up.
#[test]
fn a_connection_that_keeps_breaking_still_gets_there() {
    let body = b"abcdefgh";
    let site = pki("files.example");
    let file = Scratch::holding("breaking", b"");
    let answers = (0..body.len())
        .map(|from| {
            let mut one = if from == 0 {
                whole(body)
            } else {
                rest(body, from)
            };
            one.truncate(one.len() - (body.len() - from - 1));
            (&site, one, Ending::Notify)
        })
        .collect();
    let out = run(body.len(), sha(body), &file, answers);
    out.result.as_ref().unwrap();
    assert_eq!(file.holds(), body);
    assert_eq!(out.said, [1, 2, 3, 4, 5, 6, 7, 8]);
}

/// The time holds in every part of a download: before it starts, while an
/// answer has stopped coming, and over redirects that each take a while.
#[test]
fn a_download_has_a_time_it_must_be_done_in() {
    let site = pki("files.example");
    let late = |answer| (&site, answer, Ending::Late(Duration::from_millis(300)));
    let mut stops = whole(b"hello");
    stops.truncate(stops.len() - 1);
    for (name, time, answers, kept) in [
        ("at-once", 0, Vec::new(), "hel"),
        (
            "stopped",
            1_000,
            vec![(&site, stops, Ending::Hold(Duration::from_secs(5)))],
            "hell",
        ),
        (
            "sent-round",
            1_000,
            vec![
                late(sent_on("/a")),
                late(sent_on("/b")),
                late(sent_on("/c")),
                late(whole(b"hello")),
            ],
            "hel",
        ),
    ] {
        let file = Scratch::holding(name, b"hel");
        let started = Instant::now();
        let out = run_within(
            5,
            sha(b"hello"),
            &file,
            answers,
            Duration::from_millis(time),
            |_| false,
        );
        assert!(
            matches!(out.result, Err(DownloadError::TooSlow)),
            "{name}: {:?}",
            out.result
        );
        assert!(started.elapsed() < Duration::from_secs(4), "{name}");
        assert_eq!(file.holds(), kept.as_bytes(), "{name}: what came is kept");
    }
}
