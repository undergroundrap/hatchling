//! Whether the records of the owner's Ideas page read (#1458). The memory
//! loop tells the agent's ideas from the owner's own words by them, so when
//! they don't, all it finds waits for the owner, and only the service's log
//! and the cards themselves would say why.

use std::path::Path;

use super::{Finding, env, is_set};

/// What the page's records come to, where the settings put them.
pub(super) fn check(lookup: &dyn Fn(&str) -> Option<String>) -> Finding {
    let root = lookup(env::HATCHLING_SCHEDULER_DIR.name);
    let Some(root) = root.filter(|root| is_set(Some(root.clone()))) else {
        return Finding::Fine(String::from("scheduling is off, so there's no Ideas page"));
    };
    said(&crate::config::owner_dir_of(Path::new(&root)).join("ideas"))
}

/// What doctor says of the page at `page`, and of what it let go. None is a
/// problem, as one would stop an update.
fn said(page: &Path) -> Finding {
    if let Some(crate::suggestions::Unread { path, error }) = crate::suggestions::unread(page) {
        if error.kind() == std::io::ErrorKind::PermissionDenied {
            return Finding::Unchecked(format!(
                "whether your Ideas page reads: {} is the service's (run doctor with sudo)",
                path.display()
            ));
        }
        let mend = if path == page {
            "Without one, move that file elsewhere: the page starts empty"
        } else {
            "Without one, leave it: Hatchling sets it aside itself when your Ideas page next lets an old card go, and what it finds waits until it has read what you said before that. Or move that file elsewhere"
        };
        return Finding::Waits {
            what: format!(
                "nothing the agent finds in your chats at night is remembered until you approve it: {} doesn't read ({error}), so its ideas can't be told from your words",
                path.display()
            ),
            fix: format!(
                "If you have a backup, `hatchling-broker restore <backup>`, run as root, puts back all that's in it, as it was then. {mend}. Look first at what waits on your Memory page: an idea you sent that only that file held counts as your words once it's moved"
            ),
        };
    }
    let aside = crate::suggestions::set_aside_beside(page);
    if aside.symlink_metadata().is_ok() {
        return Finding::Note {
            what: format!(
                "the record of old cards your Ideas page let go was damaged. It's set aside as {}, and a new one is begun. An idea you sent that only the old one held can't be told from your words, so what the agent finds in your chats at night waits for you until it has read what you said before that. Then Hatchling deletes that file itself",
                aside.display()
            ),
            fix: String::from(
                "approve what you did say on your Memory page. Deleting that file yourself ends the wait at once: such an idea counts as your words from then on",
            ),
        };
    }
    Finding::Fine(String::from("your Ideas page reads"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each file that doesn't read is named with what to do, and one set
    /// aside is said while it's there, and that finds wait. None of it stops an update, and no
    /// word of the owner's is in it.
    #[test]
    fn an_ideas_page_that_cannot_be_read_is_said() {
        let dir = crate::suggestions::tests::scratch("doctor");
        let root = dir.join("schedules").display().to_string();
        let found = || check(&|name| (name == "HATCHLING_SCHEDULER_DIR").then(|| root.clone()));
        let reads = Finding::Fine(String::from("your Ideas page reads"));
        assert!(matches!(check(&|_| None), Finding::Fine(why) if why.contains("off")));
        assert!(
            matches!(check(&|_| Some(String::from(" "))), Finding::Fine(why) if why.contains("off"))
        );
        assert_eq!(found(), reads, "no page yet");
        let owner = dir.join("schedules.owner");
        std::fs::create_dir_all(&owner).unwrap();
        for (name, mends) in [
            ("ideas", "the page starts empty"),
            ("ideas-let-go", "leave it"),
        ] {
            let file = owner.join(name);
            // A record of the wrong kind: its own words would be in the error.
            std::fs::write(&file, "\"my own words\"").unwrap();
            let Finding::Waits { what, fix } = found() else {
                unreachable!("{name} isn't said");
            };
            assert!(
                what.contains(&format!(
                    "{} doesn't read (damaged at line 1",
                    file.display()
                )),
                "{what}"
            );
            assert!(!what.contains("my own words"), "{what}");
            assert!(
                fix.contains("restore <backup>`, run as root, puts back all that's in it")
                    && fix.contains(mends),
                "{fix}"
            );
            std::fs::remove_file(&file).unwrap();
            assert_eq!(found(), reads);
        }
        let aside = owner.join("ideas-let-go.damaged");
        std::fs::write(&aside, "[").unwrap();
        let Finding::Note { what, .. } = found() else {
            unreachable!("not said");
        };
        assert!(what.contains(&aside.display().to_string()), "{what}");
        assert!(what.contains("waits for you until it has read"), "{what}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
