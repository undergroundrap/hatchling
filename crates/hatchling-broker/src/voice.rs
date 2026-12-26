//! `hatchling-broker voice on | off | status`: puts the speech models in
//! place, takes them away, or says how they stand (WO-049).
//!
//! Voice is on when every file is there and is the one pinned, and off when
//! they're gone. There's no setting beside them, so nothing can say it's on
//! when it isn't.
//!
//! It's a command, run as root, and not a switch in the app: whatever the
//! service can write, something that took it over could change
//! ([`crate::speech_files`]).

use std::fs::File;
use std::io::{IsTerminal as _, Write};
use std::path::Path;
use std::process::{Command, ExitCode};

use crate::doctor::{SERVICE_SETTINGS, is_program, service_cell_cgroup, systemctl};
use crate::environment as env;
use crate::service_settings::read_trusted;
use crate::speech_cell::speech_program;
use crate::speech_files::{self, Home, MODELS, SPEECH_DIR, SpeechFile, Stands};
use crate::windows_setup::here;

/// The command, as typed.
pub const VOICE: &str = "voice";

/// What a command that changes the files holds, where only root can make one.
const LOCK: &str = "/run/hatchling-voice.lock";

/// What fetches a file into the one it's handed, telling how many bytes that
/// holds as it goes.
type Fetch<'f> = dyn FnMut(&SpeechFile, &File, &mut dyn FnMut(u64)) -> Result<(), String> + 'f;

/// Runs `voice` with `args`, the words after it.
#[must_use]
pub fn voice_main(args: &[String]) -> ExitCode {
    let word = args.first().map_or("status", String::as_str);
    let files = Files {
        home: Home {
            dir: Path::new(SPEECH_DIR),
            top: Path::new("/"),
            owner: 0,
            lock: Path::new(LOCK),
        },
        all: &MODELS,
    };
    let mut out = std::io::stdout();
    let live = out.is_terminal();
    // Found once: an update may put another in its place meanwhile.
    let this = std::env::current_exe();
    let mut fetch = |file: &SpeechFile, part: &File, said: &mut dyn FnMut(u64)| {
        let this = this
            .as_ref()
            .map_err(|error| format!("cannot find its own program: {error}"))?;
        speech_files::fetched_by(Command::new(this), file, part, said)
    };
    let done = needs_root(word, hatchling_sys::euid())
        .and_then(|()| {
            needs_program(
                word,
                &|key| std::env::var(key).ok(),
                Path::new(SERVICE_SETTINGS),
                hatchling_sys::euid(),
                &|| service_cell_cgroup(systemctl),
            )
        })
        .and_then(|()| files.run(word, &mut fetch, live, &mut out));
    match done {
        Ok((code, said)) => {
            let _ = writeln!(out, "{}", here(&said));
            ExitCode::from(code)
        }
        Err(why) => {
            let _ = writeln!(std::io::stderr(), "{VOICE}: {}", here(&why));
            ExitCode::from(failed(word))
        }
    }
}

/// Refuses `word` to a `user` who isn't root, if it changes anything.
///
/// # Errors
///
/// How to run it.
fn needs_root(word: &str, user: u32) -> Result<(), String> {
    if word == "status" || user == 0 {
        return Ok(());
    }
    Err(format!(
        "its files are kept where only root can change them, so run it as root: sudo hatchling-broker {VOICE} {word}"
    ))
}

/// Refuses an `on` that would fetch what nothing here could use: the models are
/// hundreds of megabytes, and it takes the program that hears and speaks to
/// make a call, and a cgroup for its cells. `get` is the environment's
/// settings, and `service` is the service's, which `owner` has to own. The
/// service's unit may give its cells the cgroup that `unit` finds.
///
/// # Errors
///
/// What's missing, and that nothing was fetched.
fn needs_program(
    word: &str,
    get: &impl Fn(&str) -> Option<String>,
    service: &Path,
    owner: u32,
    unit: &dyn Fn() -> Option<String>,
) -> Result<(), String> {
    if word != "on" {
        return Ok(());
    }
    let mut program = speech_program(get).map_err(|error| error.to_string())?;
    if program.is_none() && service.exists() {
        let settings = read_trusted(service, owner)
            .map_err(|unread| format!("{}\n{}", unread.what, unread.fix))?;
        program =
            speech_program(|key| settings.get(key).cloned()).map_err(|error| error.to_string())?;
        if program.is_some()
            && !settings.contains_key(env::HATCHLING_CELL_CGROUP.name)
            && unit().is_none()
        {
            return Err(String::from(
                "nothing was fetched: no calls can be made on this machine. What hears and speaks needs a cgroup of its own, and cells here are held by process limits alone",
            ));
        }
    }
    match program {
        Some(program) if is_program(&program) => Ok(()),
        Some(program) => Err(format!(
            "nothing was fetched: {}, which HATCHLING_SPEECH names, isn't there or isn't a program, so no call could be made with the models",
            program.display()
        )),
        None => Err(String::from(
            "nothing was fetched: this install can't make calls. It has no program that hears and speaks (HATCHLING_SPEECH isn't set)",
        )),
    }
}

/// The code to end with when `word` couldn't be done. For `status` it's 2, as
/// for anything that isn't right: its 1 says there are no models.
fn failed(word: &str) -> u8 {
    if word == "status" { 2 } else { 1 }
}

/// The speech models' files, and where they're kept.
#[derive(Debug, Clone, Copy)]
struct Files<'f> {
    home: Home<'f>,
    all: &'f [SpeechFile],
}

impl Files<'_> {
    /// Does what `word` says, and for any other than on and off tells how they
    /// stand: the code to end with and what to say.
    fn run(
        &self,
        word: &str,
        fetch: &mut Fetch<'_>,
        live: bool,
        out: &mut dyn Write,
    ) -> Result<(u8, String), String> {
        match word {
            "on" => self.on(fetch, live, out),
            "off" => self.off(),
            _ => self.status(),
        }
    }

    /// Puts in place what isn't there and right, with `fetch`: the code to end
    /// with and what to say. `out` is told what's fetched and whom to credit,
    /// and, if it's `live`, how far each file has come.
    fn on(
        &self,
        fetch: &mut Fetch<'_>,
        live: bool,
        out: &mut dyn Write,
    ) -> Result<(u8, String), String> {
        let _ = writeln!(
            out,
            "The speech models are {} MB in all. What's here already isn't fetched again.",
            megabytes(self.all.iter().map(|file| file.size).sum())
        );
        for credit in self.credits() {
            let _ = writeln!(out, "  {credit}");
        }
        speech_files::place(&self.home, self.all, &mut |file, part| {
            let _ = writeln!(out, "Fetching {}, {} MB", file.name, megabytes(file.size));
            let fetched = fetch(file, part, &mut |held| {
                if live {
                    let _ = write!(out, "\r{:>3}%", percent(held, file.size));
                    let _ = out.flush();
                }
            });
            if live {
                let _ = writeln!(out);
            }
            fetched
        })?;
        Ok((
            0,
            format!(
                "The speech models are in place, in {}. To talk with Hatchling, press Call in the app's chat; this says whether calls can be made here: sudo hatchling-broker doctor\nTo take them away: sudo hatchling-broker {VOICE} off",
                self.home.dir.display()
            ),
        ))
    }

    /// Takes every file away: the code to end with and what to say.
    fn off(&self) -> Result<(u8, String), String> {
        let gone = speech_files::clear(&self.home, self.all)?;
        Ok((
            0,
            if gone == 0 {
                String::from("There were no speech models here.")
            } else {
                format!(
                    "The speech models' files are gone, {} MB of them. To fetch them again: sudo hatchling-broker {VOICE} on",
                    megabytes(gone)
                )
            },
        ))
    }

    /// How the files stand: 0 with all of them right, 1 with none there, and 2
    /// for anything between. Each is read whole.
    fn status(&self) -> Result<(u8, String), String> {
        speech_files::made(&self.home)?;
        let mut said = Vec::new();
        let (mut right, mut missing) = (0, 0);
        let (mut unfinished, mut finished) = (Vec::new(), Vec::new());
        for file in self.all {
            let stands = speech_files::stands(self.home.dir, file)?;
            if stands == Stands::Right {
                right += 1;
                finished.push(file);
            } else {
                unfinished.push(file);
            }
            said.push(match stands {
                Stands::Right => format!("{}: in place, and the one pinned", file.name),
                Stands::Wrong => format!("{}: not the one pinned", file.name),
                Stands::Missing => {
                    missing += 1;
                    format!("{}: not here", file.name)
                }
            });
        }
        let half = speech_files::half_fetched(self.home.dir, unfinished);
        if half > 0 {
            said.push(format!(
                "{} MB of a download have come so far. If no command is at it now, on goes on with it, and off takes it away",
                megabytes(half)
            ));
        }
        if missing == self.all.len() {
            let half = if half > 0 { said.pop() } else { None };
            return Ok((
                1,
                format!(
                    "The speech models aren't here. To fetch them, {} MB: sudo hatchling-broker {VOICE} on{}",
                    megabytes(self.all.iter().map(|file| file.size).sum()),
                    half.map_or_else(String::new, |half| format!("\n{half}"))
                ),
            ));
        }
        let over = speech_files::half_fetched(self.home.dir, finished);
        if over > 0 {
            said.push(format!(
                "{} MB are left over from fetching them. If no command is at it now, on clears them away",
                megabytes(over)
            ));
        }
        let whole = right == self.all.len();
        said.push(if whole {
            String::from("The speech models are in place.")
        } else {
            format!("To put that right: sudo hatchling-broker {VOICE} on")
        });
        said.extend(self.credits().into_iter().map(String::from));
        Ok((if whole { 0 } else { 2 }, said.join("\n")))
    }

    /// Whom to credit, each once.
    fn credits(&self) -> Vec<&'static str> {
        let mut credits = Vec::new();
        for file in self.all {
            if !credits.contains(&file.credit) {
                credits.push(file.credit);
            }
        }
        credits
    }
}

/// `bytes` in whole megabytes, rounded up.
const fn megabytes(bytes: u64) -> u64 {
    bytes.div_ceil(1_000_000)
}

/// How many hundredths of `size` `held` is, rounded down.
const fn percent(held: u64, size: u64) -> u64 {
    match held.saturating_mul(100).checked_div(size) {
        Some(percent) => percent,
        None => 100,
    }
}

#[cfg(test)]
#[path = "voice_tests.rs"]
mod tests;
