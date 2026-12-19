"""The Room's git keeps uncommitted changes a command throws away (#932)."""

import os
import pathlib
import shutil
import subprocess
import tempfile
import unittest

SCRIPT = pathlib.Path(__file__).with_name("room-image-git.sh")
# Not by name: in the Room that finds the script itself.
GIT = "/usr/bin/git" if os.path.exists("/usr/bin/git") else shutil.which("git")


class RoomGit(unittest.TestCase):
    def setUp(self):
        self.folder = tempfile.TemporaryDirectory()
        self.addCleanup(self.folder.cleanup)
        self.root = pathlib.Path(self.folder.name, "a project")
        self.root.mkdir()
        self.env = {
            "PATH": os.environ["PATH"],
            "HOME": self.folder.name,
            "GIT_CONFIG_GLOBAL": os.devnull,
            "GIT_CONFIG_SYSTEM": os.devnull,
            "GIT_CEILING_DIRECTORIES": self.folder.name,
            "HATCHLING_REAL_GIT": GIT,
        }
        self.real("init", "-q")
        self.write("a", "one\n")
        self.write("b", "two\n")
        self.write(".gitignore", "*.log\n")
        self.commit()

    def real(self, *args, cwd=None):
        done = subprocess.run([GIT, *args], cwd=cwd or self.root, env=self.env,
                              capture_output=True, text=True, timeout=60, check=True)
        return done.stdout

    def git(self, *args, cwd=None, **env):
        return subprocess.run(["bash", str(SCRIPT), *args], cwd=cwd or self.root,
                              env={**self.env, **env}, capture_output=True, text=True, timeout=60)

    def write(self, name, text):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(text.encode())

    def read(self, name):
        return (self.root / name).read_bytes().decode()

    def commit(self):
        self.real("add", "-A")
        self.real("-c", "user.name=a", "-c", "user.email=a@b", "commit", "-qm", "x")

    def kept(self):
        log = self.root / ".git" / "hatchling-kept"
        return [line.split("\t") for line in log.read_text().splitlines()] if log.exists() else []

    def held(self, name, parent=""):
        return self.real("show", f"{self.kept()[-1][1]}{parent}:{name}")

    def test_each_command_that_throws_a_change_away_leaves_a_copy(self):
        for args in (("checkout", "--", "a"), ("restore", "a"), ("reset", "-q", "--hard"),
                     ("checkout", "-f"), ("switch", "-q", "-f", "--detach", "HEAD"), ("rm", "-qf", "a"),
                     ("checkout-index", "-f", "a"), ("read-tree", "--reset", "-u", "HEAD")):
            with self.subTest(args=args):
                self.write("a", "edited\n")
                done = self.git(*args)
                self.assertEqual(done.returncode, 0, done.stderr)
                self.assertNotEqual(self.root.joinpath("a").exists() and self.read("a"), "edited\n")
                self.assertEqual(self.held("a"), "edited\n")
                self.assertIn("files with uncommitted changes: a.", done.stderr)
                self.assertEqual(self.kept()[-1][2], "git " + " ".join(args))
                self.real("reset", "-q", "--hard")

    def put_back(self, done, cwd=None, **env):
        """Runs the command the message gives, from outside the repository."""
        self.assertIn("To put one back: ", done.stderr)
        back = done.stderr.split("To put one back: ")[1].splitlines()[0]
        subprocess.run(["sh", "-c", back], cwd=cwd or self.folder.name, env={**self.env, **env}, check=True, timeout=60)

    def test_the_command_it_gives_puts_the_file_back(self):
        self.write("d/my [x] file", "kept\n")
        self.commit()
        self.write("d/my [x] file", "edited\n")
        self.write("d/my x file", "also edited\n")
        done = self.git("checkout", "--", ".")
        self.assertEqual(self.read("d/my [x] file"), "kept\n")
        self.write("d/my x file", "later\n")
        self.put_back(done)
        self.assertEqual(self.read("d/my [x] file"), "edited\n")
        # Its name isn't read as a pattern that takes others.
        self.assertEqual(self.read("d/my x file"), "later\n")

    def test_a_file_comes_back_with_its_folder_and_its_mode(self):
        self.write("new/run.sh", "mine\n")
        (self.root / "new" / "run.sh").chmod(0o755)
        done = self.git("clean", "-qfd")
        self.assertFalse((self.root / "new").exists())
        self.put_back(done)
        self.assertEqual(self.read("new/run.sh"), "mine\n")
        self.assertTrue(os.access(self.root / "new" / "run.sh", os.X_OK))

    def test_a_repository_named_apart_from_its_files(self):
        apart = pathlib.Path(self.folder.name, "kept apart")
        (self.root / ".git").rename(apart)
        for args, env in (((f"--git-dir={apart}", "--work-tree=."), {}), (("--git-dir", str(apart), "--work-tree", "."), {}),
                          ((), {"GIT_DIR": str(apart), "GIT_WORK_TREE": "."})):
            self.write("a", "edited\n")
            done = self.git(*args, "checkout", "--", "a", **env)
            self.assertEqual(self.read("a"), "one\n")
            # With the caller's variables still set, and without them.
            for later in (env, {}):
                self.write("a", "later\n")
                self.put_back(done, **later)
                self.assertEqual(self.read("a"), "edited\n")

    def test_a_repository_named_by_a_relative_path(self):
        env = {"GIT_DIR": "a project/.git", "GIT_WORK_TREE": "a project"}
        self.write("a", "edited\n")
        done = self.git("checkout", "--", "a", cwd=self.folder.name, **env)
        for later in (env, {}):
            self.write("a", "later\n")
            self.put_back(done, **later)
            self.assertEqual(self.read("a"), "edited\n")

    def test_an_edit_in_the_same_second_and_of_the_same_size(self):
        # Ten seconds ago, all in one second: the file, the index, the edit.
        self.real("config", "core.trustctime", "false")
        at = (self.root / "a").stat().st_mtime_ns - 10_000_000_000
        self.write("a", "two\n")
        os.utime(self.root / "a", ns=(at, at))
        self.commit()
        self.write("a", "six\n")
        for path in (self.root / "a", self.root / ".git" / "index"):
            os.utime(path, ns=(at, at))
        self.git("checkout", "--", "a")
        self.assertEqual(self.held("a"), "six\n")

    def test_settings_do_not_hide_new_files(self):
        self.real("config", "status.showUntrackedFiles", "no")
        self.write("new", "mine\n")
        self.put_back(self.git("clean", "-qfd"))
        self.assertEqual(self.read("new"), "mine\n")

    def test_a_repository_inside_is_not_said_to_be_kept(self):
        self.write("nested/f", "mine\n")
        self.real("init", "-q", cwd=self.root / "nested")
        self.write("a", "edited\n")
        self.write("new", "mine\n")
        # With no commit in it git can't add it, and the rest is kept.
        self.git("checkout", "--", "a")
        self.assertEqual((self.held("a"), self.held("new")), ("edited\n", "mine\n"))
        self.real("add", "-A", cwd=self.root / "nested")
        self.real("-c", "user.name=a", "-c", "user.email=a@b", "commit", "-qm", "x", cwd=self.root / "nested")
        done = self.git("clean", "-qffd")
        self.assertIn("uncommitted changes: new.", done.stderr)
        self.assertIn("no copy was kept of: nested/\n", done.stderr)

    def test_a_sparse_checkout(self):
        self.write("in/f", "kept\n")
        self.write("out/f", "kept\n")
        self.commit()
        self.real("sparse-checkout", "set", "in")
        self.write("in/f", "edited\n")
        self.write("out/new", "mine\n")
        self.git("checkout", "--", "in/f")
        self.assertEqual((self.held("in/f"), self.held("out/new"), self.held("out/f")), ("edited\n", "mine\n", "kept\n"))
        self.write("out/x.log", "log\n")
        self.git("clean", "-qfdx")
        self.assertEqual((self.held("out/x.log"), self.held("out/new")), ("log\n", "mine\n"))

    def test_a_half_done_merge_or_rebase_that_is_abandoned(self):
        who = ("-c", "user.name=a", "-c", "user.email=a@b")
        self.real("checkout", "-q", "-b", "other")
        self.write("a", "theirs\n")
        self.commit()
        self.real("checkout", "-q", "-")
        self.write("a", "ours\n")
        self.commit()
        for start in ("merge", "rebase", "cherry-pick"):
            with self.subTest(start):
                subprocess.run([GIT, *who, start, "other"], cwd=self.root, env=self.env, capture_output=True, timeout=60)
                self.write("a", "both, by hand\n")
                done = self.git(*who, start, "--abort")
                self.assertEqual(done.returncode, 0, done.stderr)
                self.assertEqual(self.read("a"), "ours\n")
                self.assertEqual(self.held("a"), "both, by hand\n")

    def test_a_linked_worktree_is_listed_with_the_repository(self):
        other = pathlib.Path(self.folder.name, "other")
        self.real("worktree", "add", "-q", "--detach", str(other))
        (other / "a").write_bytes(b"edited\n")
        done = self.git("checkout", "--", "a", cwd=other)
        self.assertEqual(self.held("a"), "edited\n")
        self.put_back(done)
        self.assertEqual((other / "a").read_bytes(), b"edited\n")

    def test_new_staged_and_ignored_files_are_kept(self):
        self.write("a", "staged\n")
        self.real("add", "a")
        self.write("a", "edited\n")
        self.git("reset", "-q", "--hard")
        self.assertEqual(self.held("a"), "edited\n")
        self.assertEqual(self.held("a", "^2"), "staged\n")
        self.write("new", "mine\n")
        self.write("x.log", "log\n")
        self.assertIn("changes: new.", self.git("clean", "-qfd").stderr)
        self.assertEqual(self.held("new"), "mine\n")
        self.assertNotIn("x.log", self.real("ls-tree", "--name-only", self.kept()[-1][1]))
        for flags in ("-qfdx", "-qfX"):
            self.write("x.log", "log\n")
            self.assertIn("changes: x.log.", self.git("clean", flags).stderr)
            self.assertEqual(self.held("x.log"), "log\n")

    def test_nothing_is_said_when_nothing_is_lost(self):
        self.real("branch", "other")
        for change in (None, "edited\n"):
            if change:
                self.write("a", change)
            self.real("reset", "-q")
            for args in (("checkout", "-q", "other"), ("reset", "-q"), ("switch", "-q", "-"),
                         ("clean", "-qfd"), ("rm", "-q", "--cached", "b")):
                done = self.git(*args)
                self.assertEqual((done.returncode, done.stdout, done.stderr), (0, "", ""), (change, args))
                if not change and "rm" not in args:
                    self.assertEqual(self.kept(), [], args)

    def test_it_changes_nothing_git_shows(self):
        self.write("a", "staged\n")
        self.real("add", "a")
        self.write("b", "edited\n")
        self.write("new", "mine\n")
        before = self.real("status", "--porcelain"), self.real("log", "--all", "--format=%H")
        self.git("reset", "-q", "--soft", "HEAD")
        self.assertEqual((self.real("status", "--porcelain"), self.real("log", "--all", "--format=%H")), before)
        self.assertEqual(len(self.kept()), 1)
        self.assertEqual([p.name for p in (self.root / ".git").glob("hatchling-*")], ["hatchling-kept"])

    def test_the_command_answers_as_git_does(self):
        self.write("a", "edited\n")
        for args in (("checkout", "--", "missing"), ("status", "--short"), ("rev-parse", "HEAD"),
                     ("reset", "--nonsense"), ("nonsense",), ()):
            real = subprocess.run([GIT, *args], cwd=self.root, env=self.env, capture_output=True, text=True, timeout=60)
            done = self.git(*args)
            self.assertEqual((done.returncode, done.stdout, done.stderr), (real.returncode, real.stdout, real.stderr), args)
        outside = [subprocess.run([*run, "checkout", "--", "a"], cwd=self.folder.name, env=self.env,
                                  capture_output=True, text=True, timeout=60) for run in ([GIT], ["bash", str(SCRIPT)])]
        self.assertEqual(outside[0].returncode, 128)
        self.assertEqual(outside[1].stderr, outside[0].stderr)
        self.assertEqual(outside[1].returncode, 128)

    def test_the_options_before_the_command_are_read(self):
        self.write("d/f", "kept\n")
        self.commit()
        for before, cwd in ((("-C", str(self.root)), self.folder.name), (("-c", "color.ui=false"), self.root / "d"),
                            (("--no-pager",), self.root)):
            self.write("d/f", "edited\n")
            self.git(*before, "checkout", "-f", cwd=cwd)
            self.assertEqual(self.read("d/f"), "kept\n")
            self.assertEqual(self.held("d/f"), "edited\n")

    def test_a_dropped_stash_can_be_applied(self):
        for args, count in ((("stash", "drop", "-q"), 1), (("stash", "clear"), 2)):
            for number in range(count):
                self.write("a", f"stashed {args[1]} {number}\n")
                self.real("stash", "-q")
            done = self.git("-C", str(self.root), *args, cwd=self.folder.name)
            self.assertEqual(self.real("stash", "list"), "")
            self.assertEqual(done.stderr.count("\n"), 1, done.stderr)
            back = done.stderr[done.stderr.index("git -C"):]
            subprocess.run(["sh", "-c", back], cwd=self.folder.name, env=self.env, check=True, timeout=60, capture_output=True)
            self.assertEqual(self.read("a"), f"stashed {args[1]} {count - 1}\n")
            self.real("reset", "-q", "--hard")
        self.assertEqual(len(self.kept()), 3)
        self.assertNotEqual(self.git("stash", "drop").returncode, 0)

    def test_a_repository_with_no_commit_yet(self):
        self.root = pathlib.Path(self.folder.name, "empty")
        self.root.mkdir()
        self.real("init", "-q")
        self.write("h", "mine\n")
        self.assertIn("changes: h.", self.git("clean", "-qf").stderr)
        self.assertEqual(self.held("h"), "mine\n")

    def test_big_files_are_said_only_when_they_go(self):
        self.write("a", "edited\n")
        self.write("big", "x" * 40_000)
        small = {"HATCHLING_KEEP_KIB": "20"}
        self.assertEqual(self.git("checkout", "-q", "-b", "more", **small).stderr, "")
        self.assertEqual(self.git("clean", "-qnd", **small).stderr, "")
        self.assertEqual(self.held("a"), "edited\n")
        self.assertNotIn("big", self.real("ls-tree", "--name-only", self.kept()[-1][1]))
        self.assertIn("no copy was kept of: big\n", self.git("clean", "-qfd", **small).stderr)
        self.write("big.log", "x" * 40_000)
        self.write("new", "mine\n")
        done = self.git("clean", "-qfdx", **small)
        self.assertIn("uncommitted changes: new.", done.stderr)
        self.assertIn("no copy was kept of: big.log\n", done.stderr)

    def test_a_big_file_written_over_is_said(self):
        self.write("big", "y" * 40_000)
        self.commit()
        self.real("reset", "-q", "HEAD~1")
        self.write("big", "x" * 40_000)
        done = self.git("reset", "-q", "--hard", "ORIG_HEAD", HATCHLING_KEEP_KIB="20")
        self.assertIn("wrote over files no copy was kept of: big\n", done.stderr)

    def test_a_file_named_like_an_option_is_no_option(self):
        self.write("-x", "mine\n")
        self.write("x.log", "log\n")
        self.git("clean", "-qf", "--", "-x")
        self.assertEqual(self.held("-x"), "mine\n")
        self.assertNotIn("x.log", self.real("ls-tree", "--name-only", self.kept()[-1][1]))

    def test_the_callers_own_index_is_the_one_read(self):
        self.write("a", "staged\n")
        mine = {"GIT_INDEX_FILE": "mine"}
        self.real("read-tree", "HEAD")
        (self.root / "mine").write_bytes((self.root / ".git" / "index").read_bytes())
        subprocess.run([GIT, "add", "a"], cwd=self.root, env={**self.env, **mine}, check=True, timeout=60)
        self.write("a", "edited\n")
        self.git("checkout", "-f", **mine)
        self.assertEqual((self.held("a"), self.held("a", "^2")), ("edited\n", "staged\n"))
        # A tree read into an index of one's own changes no file.
        before = len(self.kept())
        self.write("a", "edited\n")
        self.assertEqual(self.git("read-tree", "HEAD", **mine).stderr, "")
        self.assertEqual(len(self.kept()), before)

    def test_the_command_reads_what_it_is_given(self):
        self.write("a", "edited\n")
        self.write("b", "edited\n")
        done = subprocess.run(["bash", str(SCRIPT), "checkout", "--pathspec-from-file=-"], cwd=self.root,
                              env=self.env, input="a\n", capture_output=True, text=True, timeout=60)
        self.assertEqual((done.returncode, self.read("a"), self.read("b")), (0, "one\n", "edited\n"))
        done = subprocess.run(["bash", str(SCRIPT), "checkout", "-p"], cwd=self.root, env=self.env, input="y\n",
                              capture_output=True, text=True, timeout=60)
        self.assertEqual(self.read("b"), "two\n")
        self.assertIn("uncommitted changes: b.", done.stderr)

    def test_a_line_ending_warning_stops_no_copy(self):
        self.real("config", "core.autocrlf", "input")
        self.real("config", "core.safecrlf", "true")
        self.write("a", "edited\r\n")
        self.git("reset", "-q", "--hard")
        self.assertIn("edited", self.held("a"))

    def test_the_same_content_put_back_by_git_is_not_lost(self):
        self.write("a", "second\n")
        self.commit()
        self.real("reset", "-q", "HEAD~1")
        self.assertEqual(self.git("reset", "-q", "--hard", "ORIG_HEAD").stderr, "")

    def test_a_copy_that_fails_is_said_and_stops_nothing(self):
        self.write("a", "edited\n")
        # A git that can do all but make a commit.
        stand_in = pathlib.Path(self.folder.name, "git-stand-in")
        stand_in.write_text(f'#!/bin/bash\n[[ " $* " == *" commit-tree "* ]] && exit 1\nexec "{GIT}" "$@"\n')
        stand_in.chmod(0o755)
        done = self.git("checkout", "--", "a", HATCHLING_REAL_GIT=str(stand_in))
        self.assertEqual((done.returncode, self.read("a")), (0, "one\n"), done.stderr)
        self.assertIn("couldn't keep a copy", done.stderr)
        self.assertNotIn("is kept", done.stderr)

    def test_a_list_that_cannot_be_written_costs_no_copy(self):
        self.write("a", "edited\n")
        (self.root / ".git" / "hatchling-kept").mkdir()
        done = self.git("checkout", "--", "a")
        self.assertNotIn("couldn't", done.stderr)
        self.put_back(done)
        self.assertEqual(self.read("a"), "edited\n")


class InTheRoom(unittest.TestCase):
    def test_it_needs_nothing_the_room_lacks(self):
        # The Room's /dev holds null, zero and urandom: no fd, stdin or stderr.
        code = [line.split("# ")[0] for line in SCRIPT.read_text().splitlines()]
        for line in code:
            self.assertNotRegex(line, r"<\(|>\(|/dev/(?!null)")


if __name__ == "__main__":
    unittest.main()
