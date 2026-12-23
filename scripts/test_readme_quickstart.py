"""Check extraction, actual shell execution and the answer failure guard."""

from pathlib import Path
import subprocess
import tempfile
import unittest

from readme_quickstart import (APP_ADDRESS, MACHINE_ADDRESS, SECTIONS, app_address, expected_answer,
                               extract, require_answer, require_runner, script_for, served_port)


class QuickstartTests(unittest.TestCase):
    def test_commands_change_with_the_readme_and_share_shell_state(self):
        text = """## Quickstart
```bash
export ANSWER='first version'
```
```text
agent: not executable
```
```bash
printf '%s\\n' "$ANSWER"
```
### Running without root
```bash
exit 99
```
"""
        with tempfile.TemporaryDirectory() as task_temp:
            artifacts = Path(task_temp) / "a space's logs"
            artifacts.mkdir()
            for answer in ("first version", "edited README"):
                script = script_for(extract(text.replace("first version", answer)), artifacts)
                subprocess.run(["bash", "-c", script], check=True)
                self.assertEqual((artifacts / "block-2.stdout").read_text(), answer + "\n")
                self.assertEqual((artifacts / "block-1.stdout").read_text(), "")

    def test_headings_inside_fences_do_not_change_the_section(self):
        text = """```text
## Quickstart
```bash
````
## Quickstart
~~~bash
## shell comment
echo expected
~~~~
## Next section
```bash
exit 99
```
"""
        blocks = extract(text)
        self.assertEqual([block.commands for block in blocks], ["## shell comment\necho expected\n"])

    def test_the_app_section_runs_after_the_quickstart_and_nothing_else_does(self):
        text = """## Quickstart
```bash
echo start
```
### Running without root
```bash
exit 99
```
### Using the app
```bash
echo app
```
## Contributing
```bash
exit 97
```
"""
        self.assertEqual([block.commands for block in extract(text)], ["echo start\n", "echo app\n"])
        # A section named twice is ambiguous, wherever the other one is.
        with self.assertRaises(ValueError):
            extract("### Using the app\n```bash\nexit 98\n```\n" + text)

    def test_without_root_its_own_section_runs_then_the_apps_wherever_they_are(self):
        text = """## Quickstart
```bash
exit 99
```
### Using the app
```bash
echo app
```
### Quickstart without root
```bash
echo rootless
```
```bash
echo second
```
### Cell limits
```bash
exit 98
```
"""
        rootless = extract(text, SECTIONS["rootless"])
        self.assertEqual([block.commands for block in rootless],
                         ["echo rootless\n", "echo second\n", "echo app\n"])
        self.assertEqual([block.line for block in rootless], [11, 14, 7])
        self.assertEqual([block.commands for block in extract(text)], ["exit 99\n", "echo app\n"])
        for broken in (text.replace("### Quickstart without root", "### Without root"),
                       text + "### Quickstart without root\n```bash\necho again\n```\n"):
            with self.subTest(broken=broken[-40:]), self.assertRaises(ValueError):
                extract(broken, SECTIONS["rootless"])

    def test_each_mode_runs_as_its_user_and_as_pid_1(self):
        require_runner("root", 0, 1)
        require_runner("rootless", 1001, 1)
        for mode, euid, pid in (("root", 1001, 1), ("rootless", 0, 1),
                                ("root", 0, 2), ("rootless", 1001, 7)):
            with self.subTest(mode=mode, euid=euid, pid=pid), self.assertRaises(ValueError):
                require_runner(mode, euid, pid)

    def test_the_host_is_waited_for_and_says_its_port_without_its_address(self):
        said = "Hatchling's UI is served on port 7400. To print its address: hatchling-host url\n"
        reads = iter([["", ""], ["", said]])
        self.assertEqual(served_port(lambda: next(reads), wait=5), "7400")
        for output in ("", "log: " + said, "Hatchling's UI is served on port x. ",
                       said + "Hatchling's UI: open http://127.0.0.1:7400/#hatchling-ui=0a\n",
                       said + "http://127.0.0.1:7400/machine.html#hatchling-operator=0a\n"):
            with self.subTest(output=output), self.assertRaises(ValueError):
                served_port(lambda: [output], wait=0)

    def test_each_address_is_its_commands_and_must_be_loopback(self):
        token = "0123456789abcdef" * 4
        address = "http://127.0.0.1:7340/#hatchling-ui=" + token
        machine = "http://127.0.0.1:7340/machine.html#hatchling-operator=" + token
        asked = []

        def printing(text):
            def run(command, env, **_):
                asked.append((command, env))
                return subprocess.CompletedProcess(command, 0, stdout=text)
            return run

        settings = {"HATCHLING_HOST_PORT": "7340"}
        self.assertEqual(app_address(APP_ADDRESS, settings, printing(address + "\n")), address)
        self.assertEqual(app_address(MACHINE_ADDRESS, settings, printing(machine + "\n")), machine)
        self.assertEqual(asked, [(["hatchling-host", "url"], settings),
                                 (["hatchling-host", "url", "machine"], settings)])
        for which, printed in ((APP_ADDRESS, machine), (MACHINE_ADDRESS, address), (APP_ADDRESS, ""),
                               (APP_ADDRESS, address.replace("127.0.0.1", "0.0.0.0")),
                               (APP_ADDRESS, "http://127.0.0.1:7340/"),
                               (APP_ADDRESS, address + "\n" + address)):
            with self.subTest(printed=printed), self.assertRaises(ValueError) as refused:
                app_address(which, settings, printing(printed))
            self.assertNotIn(token, str(refused.exception))

    def test_the_sockets_the_readme_names_are_kept_for_the_address(self):
        text = """## Quickstart
```bash
export HATCHLING_UI_SOCKET="/a b/ui.sock"
```
```bash
export HATCHLING_OPERATOR_SOCKET=/run/operator.sock
```
"""
        with tempfile.TemporaryDirectory() as task_temp:
            sockets = Path(task_temp) / "the sockets"
            script = script_for(extract(text), Path(task_temp), sockets)
            subprocess.run(["bash", "-c", script], check=True)
            self.assertEqual(sockets.read_text(), "/a b/ui.sock\n/run/operator.sock\n")
            # A README that names one no more fails here, not in a browser.
            script = script_for(extract(text.replace("OPERATOR", "OTHER")), Path(task_temp), sockets)
            self.assertNotEqual(subprocess.run(["bash", "-c", script], stderr=subprocess.DEVNULL).returncode, 0)

    def test_refuses_missing_empty_and_unclosed_input(self):
        inputs = ["# Other\n", "## Quickstart\ntext only\n",
                  "## Quickstart\n```bash\n \n```\n",
                  "## Quickstart\n```bash\necho partial\n"]
        for text in inputs:
            with self.subTest(text=text), self.assertRaises(ValueError):
                extract(text)

    def test_schedule_acknowledgment_and_near_matches_cannot_pass(self):
        answer = "A real answer."
        for output in ("", "scheduled for 14:07 UTC\n", "agent: A different answer.\n",
                       "log: agent: A real answer.\n", "agent: A real answer. extra\n"):
            with self.subTest(output=output), self.assertRaises(ValueError):
                require_answer([output], answer)
        require_answer(["scheduled for 14:07 UTC\n", "agent: A real answer.\n"], answer)

    def test_reads_the_constant_without_importing_the_model_server(self):
        with tempfile.TemporaryDirectory() as task_temp:
            path = Path(task_temp) / "stand-in.py"
            path.write_text('ANSWER = ("Hello " "cell.")\nraise RuntimeError("must not import")\n')
            self.assertEqual(expected_answer(path), "Hello cell.")
            path.write_text('ANSWER = str("dynamic")\n')
            with self.assertRaises(ValueError):
                expected_answer(path)


if __name__ == "__main__":
    unittest.main()
