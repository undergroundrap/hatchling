//! A long program isn't started on files that nothing short has tried (#1391).
//!
//! An agent changes a script and starts it on ten minutes of work. A run of a
//! few seconds would have shown the fault. Both the change and what ran since
//! are known from what the run did, so code asks for the short one first.
//!
//! It goes by what the agent says a program takes. Any program that isn't
//! known to only look, that started after the change and ended well, counts
//! as the short run. So it misses some, and holds a program only when nothing
//! at all has come out well on the files as they are. The agent can always
//! start it by saying why nothing short would help. Files that a program
//! changed aren't seen, and no permission depends on this.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use hatchling_core::RoomResult;
use hatchling_core::unrun::{MAX_SCRIPTS, is_script, only_looks, undone};

use crate::flaky::quoted;
use crate::no_tests;
use crate::unrun::named;

/// What counts as long, in seconds.
pub const LONG: u32 = 120;

/// A program started and not seen to end.
#[derive(Debug)]
struct Going {
    /// As it's named to the model.
    name: String,
    /// How many changes there had been.
    at: u64,
}

#[derive(Debug, Default)]
struct Kept {
    /// The scripts changed since something last ended well on them, each with
    /// the number of its last change.
    changed: Vec<(String, u64)>,
    changes: u64,
    going: BTreeMap<String, Going>,
    /// The shortest program that ended, and how long it ran.
    shortest: Option<(String, u64)>,
    /// What last ended badly on the files as they are.
    failed: Option<String>,
    /// Whether the agent said why nothing short would help, for the files as
    /// they are.
    excused: bool,
}

/// What a run changed that nothing has tried yet.
#[derive(Debug, Default)]
pub struct Quick(Mutex<Kept>);

impl Quick {
    /// Nothing changed.
    #[must_use]
    pub const fn new() -> Self {
        Self(Mutex::new(Kept {
            changed: Vec::new(),
            changes: 0,
            going: BTreeMap::new(),
            shortest: None,
            failed: None,
            excused: false,
        }))
    }

    fn lock(&self) -> MutexGuard<'_, Kept> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes that the file at `path` was changed, if it's one that runs.
    pub fn changed(&self, path: &str) {
        if !is_script(path) {
            return;
        }
        let mut kept = self.lock();
        kept.changes += 1;
        kept.failed = None;
        kept.excused = false;
        let at = kept.changes;
        if let Some((_, last)) = kept.changed.iter_mut().find(|(one, _)| one == path) {
            *last = at;
        } else if kept.changed.len() < MAX_SCRIPTS {
            kept.changed.push((path.to_owned(), at));
        }
    }

    /// Notes that the program `argv` was started as `job`.
    pub fn started(&self, job: &str, argv: &[String]) {
        let mut kept = self.lock();
        kept.changed.retain(|(path, _)| !undone(argv, path));
        if !only_looks(argv) {
            let going = Going {
                name: quoted(argv),
                at: kept.changes,
            };
            kept.going.insert(job.to_owned(), going);
        }
    }

    /// Notes how a program ended, when `result` says so.
    pub fn saw(&self, result: &RoomResult) {
        let RoomResult::Ended {
            job,
            exit,
            stopped,
            ran_ms,
            stdout,
            stderr,
            ..
        } = result
        else {
            return;
        };
        let mut kept = self.lock();
        let Some(Going { name, at }) = kept.going.remove(job) else {
            return;
        };
        let well = *exit == Some(0) && no_tests::passed(*exit, [stdout, stderr]) != Some(false);
        if well {
            kept.changed.retain(|(_, changed)| *changed > at);
        }
        if at == kept.changes && stopped.is_none() {
            kept.failed = (!well).then(|| name.clone());
        }
        let short = *ran_ms < u64::from(LONG) * 1000;
        let before = kept.shortest.as_ref().map(|(_, ran)| *ran);
        if short && stopped.is_none() && before.is_none_or(|before| *ran_ms < before) {
            kept.shortest = Some((name, *ran_ms));
        }
    }

    /// What the model is told in place of starting the program `argv`, which
    /// it says `takes` so many seconds: `None` when it may start. `why` is
    /// what it says of why nothing short would help.
    pub fn hold(&self, argv: &[String], takes: Option<u32>, why: Option<&str>) -> Option<String> {
        let takes = takes.filter(|takes| *takes >= LONG)?;
        let mut kept = self.lock();
        kept.excused |= why.is_some_and(|why| !why.trim().is_empty());
        if kept.excused || only_looks(argv) {
            return None;
        }
        let files: Vec<String> = kept.changed.iter().map(|(path, _)| path.clone()).collect();
        let files = named(&files, false)?;
        let last = match (&kept.failed, &kept.shortest) {
            (Some(failed), _) => format!(" {failed} ended badly on them: look at that first."),
            (None, Some((short, ran))) => {
                format!(
                    " The shortest you ran here was {short}, {} seconds.",
                    ran.div_ceil(1000)
                )
            }
            (None, None) => String::new(),
        };
        drop(kept);
        Some(format!(
            "Not started. You say it takes {takes} seconds, and since you changed {files}, nothing has ended well that could have used it. A mistake there would cost all of that time.{last} First run something short that uses what you changed: its tests, or the same program on a small part of the work. When that ends well, start this again. If nothing short could show a mistake, start it with unchecked_because and say why."
        ))
    }
}

#[cfg(test)]
mod tests {
    use hatchling_core::{RoomStopped, RoomText};

    use super::*;

    fn argv(line: &str) -> Vec<String> {
        line.split(' ').map(str::to_owned).collect()
    }

    fn text(said: &str) -> RoomText {
        RoomText {
            head: said.to_owned(),
            tail: String::new(),
            left_out: 0,
            total: 0,
            file: String::from("/session/jobs/j.out"),
            file_cut: false,
        }
    }

    fn ended(job: &str, exit: u8, ran_ms: u64, said: &str) -> RoomResult {
        RoomResult::Ended {
            job: job.to_owned(),
            exit: Some(exit),
            signal: None,
            stopped: None,
            ran_ms,
            stdout: text(said),
            stderr: text(""),
        }
    }

    fn ran(quick: &Quick, line: &str, exit: u8, ran_ms: u64) {
        quick.started("j-1", &argv(line));
        quick.saw(&ended("j-1", exit, ran_ms, ""));
    }

    /// The long program on the files as they are.
    fn long(quick: &Quick) -> Option<String> {
        quick.hold(&argv("python3 sim.py"), Some(300), None)
    }

    /// A long program on a changed script is held until something has ended
    /// well since, by what it names.
    #[test]
    fn a_long_program_waits_for_a_short_one() {
        let quick = Quick::new();
        assert_eq!(long(&quick), None, "nothing was changed");
        quick.changed("notes.md");
        quick.changed("data.json");
        assert_eq!(long(&quick), None, "a note is no script");
        quick.changed("sim.py");
        quick.changed("lib/a.py");
        let held = long(&quick).unwrap();
        assert!(held.contains("takes 300 seconds"), "{held}");
        assert!(held.contains("changed sim.py, lib/a.py, nothing"), "{held}");
        assert!(held.contains("of that time. First run"), "{held}");
        assert!(long(&quick).is_some(), "it's held as often as it's asked");
        for (takes, held) in [(None, false), (Some(119), false), (Some(120), true)] {
            let told = quick.hold(&argv("python3 sim.py"), takes, None);
            assert_eq!(told.is_some(), held, "{takes:?}");
        }
        assert_eq!(quick.hold(&argv("tail -f x.log"), Some(300), None), None);
        ran(&quick, "cat sim.py", 0, 5);
        assert!(long(&quick).is_some(), "looking tries nothing");
        ran(&quick, "python3 -m unittest", 0, 1_200);
        assert_eq!(long(&quick), None);
        quick.changed("sim.py");
        let held = long(&quick).unwrap();
        assert!(held.contains("changed sim.py, nothing"), "{held}");
        let short = "The shortest you ran here was `python3 -m unittest`, 2 seconds. First";
        assert!(held.contains(short), "{held}");
    }

    /// What ended badly on the files as they are is named, and doesn't count.
    #[test]
    fn a_short_one_that_failed_holds_it_too() {
        let quick = Quick::new();
        quick.changed("sim.py");
        ran(&quick, "python3 -m unittest", 1, 900);
        let held = long(&quick).unwrap();
        let failed = "`python3 -m unittest` ended badly on them: look";
        assert!(held.contains(failed), "{held}");
        // A failure that a pipe hides is one all the same.
        quick.started("j-2", &argv("bash t.sh"));
        quick.saw(&ended("j-2", 0, 900, "FAILED (failures=1)"));
        assert!(long(&quick).unwrap().contains("`bash t.sh` ended badly"));
        // It was of the file as it was.
        quick.changed("sim.py");
        assert!(!long(&quick).unwrap().contains("badly"));
        ran(&quick, "python3 -m unittest", 1, 900);
        ran(&quick, "node a.test.js", 0, 900);
        assert_eq!(long(&quick), None);
        quick.changed("b.py");
        assert!(!long(&quick).unwrap().contains("badly"));
    }

    /// A program that was running as a file changed tried the file as it was,
    /// and says nothing of it, well or badly.
    #[test]
    fn what_started_before_a_change_did_not_try_it() {
        for exit in [0, 1] {
            let quick = Quick::new();
            quick.changed("a.py");
            quick.changed("b.py");
            quick.started("j-1", &argv("python3 t.py"));
            quick.changed("b.py");
            quick.saw(&ended("j-1", exit, 40, ""));
            let held = long(&quick).unwrap();
            let named = ["changed a.py, b.py, nothing", "changed b.py, nothing"];
            let named = named[usize::from(exit == 0)];
            assert!(held.contains(named), "{exit}: {held}");
            assert!(!held.contains("badly"), "{exit}: {held}");
        }
    }

    /// Saying why nothing short would help starts it, until the next change.
    #[test]
    fn a_reason_starts_it() {
        let quick = Quick::new();
        quick.changed("sim.py");
        let with = |why| quick.hold(&argv("python3 sim.py"), Some(300), Some(why));
        assert!(with("  ").is_some(), "no reason is given");
        assert_eq!(with("it has one step, and that takes minutes"), None);
        assert_eq!(long(&quick), None, "it's asked for once");
        quick.changed("sim.py");
        assert!(long(&quick).is_some());
    }

    /// A program that was stopped shows neither, one that's gone or unknown is
    /// left out, and a file taken away needs no try.
    #[test]
    fn only_an_end_of_its_own_counts() {
        let quick = Quick::new();
        quick.changed("sim.py");
        let mut stopped = ended("j-1", 1, 10, "");
        if let RoomResult::Ended { stopped, .. } = &mut stopped {
            *stopped = Some(RoomStopped::Limit);
        }
        quick.started("j-1", &argv("python3 sim.py"));
        quick.saw(&stopped);
        quick.saw(&ended("j-9", 0, 10, ""));
        quick.started("j-2", &argv("python3 sim.py"));
        quick.saw(&RoomResult::Running {
            job: String::from("j-2"),
            ran_ms: 10,
        });
        let held = long(&quick).unwrap();
        assert!(held.contains("of that time. First run"), "{held}");
        quick.started("j-3", &argv("rm sim.py"));
        assert_eq!(long(&quick), None);
    }

    /// The shortest that ended is the one named, never a long one.
    #[test]
    fn the_shortest_is_named() {
        let quick = Quick::new();
        let named = |quick: &Quick| {
            quick.changed("a.py");
            long(quick).unwrap()
        };
        ran(&quick, "python3 all.py", 0, 120_000);
        assert!(!named(&quick).contains("shortest"));
        ran(&quick, "python3 most.py", 0, 119_999);
        assert!(named(&quick).contains("`python3 most.py`, 120 seconds"));
        ran(&quick, "python3 b.py", 1, 2_000);
        ran(&quick, "python3 c.py", 0, 2_000);
        assert!(named(&quick).contains("`python3 b.py`, 2 seconds"));
        ran(&quick, "python3 d.py", 0, 1_999);
        assert!(named(&quick).contains("`python3 d.py`, 2 seconds"));
    }

    /// No more files are kept than are told apart.
    #[test]
    fn no_more_are_kept_than_are_told_apart() {
        let quick = Quick::new();
        for n in 0..=MAX_SCRIPTS {
            quick.changed(&format!("{n}.py"));
        }
        assert_eq!(quick.lock().changed.len(), MAX_SCRIPTS);
        assert!(long(&quick).unwrap().contains("4.py and 251 more, nothing"));
    }
}
