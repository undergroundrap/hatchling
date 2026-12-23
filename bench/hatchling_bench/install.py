"""A throwaway install: made from a release the way a person makes one,
run, and removed with everything it kept.

Only on a machine that is itself throwaway (a CI runner, a scratch VM or
WSL distro): the harness refuses to start where any part of Hatchling is
already installed, and removing its own install deletes the data that
install kept. It never installs over, or removes, an install it didn't
make. (`--state` points it at one it didn't make, to drive as it is; see
docs/bench.md.)
"""
import os
import pwd
import re
import shutil
import subprocess
import tarfile
import tempfile
import time

ENV = "/etc/hatchling/hatchling.env"
STATE = "/var/lib/hatchling"
# What scripts/install.sh installs and makes (its header lists them), and
# where a broker keeps its data (packaging/hatchling.env).
INSTALLED = [
    "/usr/local/bin/hatchling-broker", "/usr/local/bin/hatchling-agent", "/usr/local/bin/hatchling-host",
    "/usr/local/bin/hatchling-browser", "/usr/local/bin/hatchling-speech", "/usr/local/share/hatchling",
    "/etc/systemd/system/hatchling.service", "/etc/systemd/system/hatchling.service.d",
    "/etc/systemd/system/hatchling-host@.service", "/etc/sysusers.d/hatchling.conf",
    "/etc/tmpfiles.d/hatchling.conf", "/etc/systemd/system/ollama.service.d/zz-hatchling-context.conf",
    "/etc/hatchling", STATE,
]
USERS = ["hatchling-cell", "hatchling-broker", "hatchling-keeper", "hatchling-egress", "hatchling-fetch", "hatchling-room"]


class InstallError(Exception):
    pass


def present():
    """What of a Hatchling install is on this machine already: anything
    `Install.remove` would delete, its service users included."""
    found = [path for path in INSTALLED if os.path.lexists(path)]
    for user in USERS:
        try:
            pwd.getpwnam(user)
        except KeyError:
            continue
        found.append(f"the user {user}")
    return found


def run(argv, **kw):
    return subprocess.run(argv, check=False, **kw)


def owner():
    """The person the install is for: who ran the harness under sudo."""
    name = os.environ.get("SUDO_USER")
    if not name or name == "root":
        raise InstallError("run the harness with sudo from the account the install is for")
    return pwd.getpwnam(name)


class Install:
    """Hatchling installed by the harness, from `release` (a folder laid out
    as a release is: the programs, the app, the installer, the Room image
    and SHA256SUMS)."""

    # Settings it runs under throughout, whatever a fixture's own are.
    always = {}

    def __init__(self, release, model_endpoint=None, model=None, hosted=None, verified=False,
                 ollama_context=None, log=None):
        if os.geteuid() != 0:
            raise InstallError("installing takes root: run the harness with sudo")
        found = present()
        if found:
            raise InstallError("this machine has Hatchling installed already (" + ", ".join(found[:3])
                               + "): the harness installs only where there is none, and removes what it "
                               "made. Use a throwaway machine.")
        self.owner = owner()
        self.release = os.path.abspath(release)
        self.log = log
        self.state_dir = STATE
        installer = os.path.join(self.release, "hatchling-installer.tar.gz")
        if not os.path.exists(installer):
            raise InstallError(f"{installer} isn't there: lay the release out as a release is")
        self.unpacked = tempfile.mkdtemp(prefix="hatchling-bench-installer-")
        self.installed_settings = None  # the settings file as install.sh wrote it
        # Nothing was here (checked above), so whatever a failed install
        # leaves is the harness's own, and goes.
        try:
            self._install(installer, model_endpoint, model, hosted, verified, ollama_context)
        except BaseException as error:
            try:
                self.remove()
            except InstallError as left:
                raise InstallError(f"{error}; and removing it: {left}") from error
            raise

    def _install(self, installer, model_endpoint, model, hosted, verified, ollama_context):
        log = self.log
        with tarfile.open(installer) as tar:
            tar.extractall(self.unpacked, filter="data")
        argv = ["sh", os.path.join(self.unpacked, "scripts", "install.sh"), "--from", self.release]
        if not verified:
            argv.append("--unverified")
        if hosted:
            argv += ["--hosted", hosted] + (["--model", model] if model else [])
        else:
            argv += ["--model-endpoint", model_endpoint, "--model", model]
        if ollama_context is not None:
            argv += ["--ollama-context", str(ollama_context)]
        # A hosted model's key is typed into the installer's own prompt, by
        # the person at the terminal, and goes into this install's vault.
        # The prompt and its echo are on stderr, so that stays the terminal's.
        done = run(argv, stdout=log, stderr=None if hosted or not log else subprocess.STDOUT)
        if done.returncode != 0:
            raise InstallError(f"install.sh exited {done.returncode}" + (f": see {log.name}" if log else ""))
        self.wait_ready()

    def wait_ready(self, wait=180):
        token = os.path.join(self.state_dir, "ui.sock.token")
        deadline = time.monotonic() + wait
        while time.monotonic() < deadline:
            if os.path.exists(token) and run(["systemctl", "is-active", "--quiet", "hatchling.service"]).returncode == 0:
                return
            time.sleep(1)
        raise InstallError("the broker didn't come up: see journalctl -u hatchling")

    def version(self):
        """What the installed broker says it is: its release and commit."""
        done = run(["/usr/local/bin/hatchling-broker", "--version"], capture_output=True, text=True)
        return done.stdout.strip()

    def restart(self):
        token = os.path.join(self.state_dir, "ui.sock.token")
        before = os.stat(token).st_mtime_ns if os.path.exists(token) else None
        if run(["systemctl", "restart", "hatchling.service"]).returncode != 0:
            raise InstallError("the broker didn't restart: see journalctl -u hatchling")
        # A new start mints a new token.
        deadline = time.monotonic() + 180
        while time.monotonic() < deadline:
            if os.path.exists(token) and os.stat(token).st_mtime_ns != before:
                break
            time.sleep(0.5)
        self.wait_ready()

    def configure(self, settings):
        """Runs the install under `settings` (names and values for its
        settings file, after what install.sh wrote, so they win), or with
        none as it was installed, and restarts the broker so they hold.
        Those in `always` hold either way."""
        settings = {**self.always, **settings}
        for key, value in settings.items():
            if not re.fullmatch(r"HATCHLING_[A-Z_]+", key) or not re.fullmatch(r"[\w.,:-]*", value):
                raise InstallError(f"not a setting the harness writes: {key}={value!r}")
        if self.installed_settings is None:
            with open(ENV, "rb") as file:
                self.installed_settings = file.read()
        body = self.installed_settings
        if body and not body.endswith(b"\n"):
            body += b"\n"
        body += "".join(f"{key}={value}\n" for key, value in sorted(settings.items())).encode()
        # In place, so the file keeps its owner and mode.
        with open(ENV, "r+b") as file:
            file.write(body)
            file.truncate()
        self.restart()

    def remove(self):
        """Stops the services and deletes everything the install made,
        its data with it (docs/install.md and docs/storage.md, Uninstall)."""
        run(["systemctl", "disable", "--now", "hatchling.service"], stdout=self.log, stderr=self.log)
        run(["systemctl", "disable", "--now", f"hatchling-host@{self.owner.pw_name}.service"],
            stdout=self.log, stderr=self.log)
        if os.path.exists(ENV):
            run(["sh", "-c", f"set -a; . {ENV}; exec /usr/local/bin/hatchling-broker clean"],
                stdout=self.log, stderr=self.log)
        for path in INSTALLED:
            if os.path.isdir(path) and not os.path.islink(path):
                shutil.rmtree(path, ignore_errors=True)
            elif os.path.lexists(path):
                os.unlink(path)
        for user in USERS:
            run(["userdel", user], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        run(["systemctl", "daemon-reload"])
        shutil.rmtree(self.unpacked, ignore_errors=True)
        left = present()
        if left:
            raise InstallError("removing the install left " + ", ".join(left))


class Existing:
    """An install the harness was pointed at and doesn't control: a side
    install's state folder. Fixtures that restart the broker are skipped;
    nothing is removed."""

    def __init__(self, state_dir):
        self.state_dir = state_dir

    def version(self):
        return None
