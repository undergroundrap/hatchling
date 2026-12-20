import email.message
import hashlib
import http.client
import io
from pathlib import Path
import tempfile
import unittest
from unittest import mock
import urllib.error

import fetch_hosted_model
from fetch_hosted_model import ATTEMPTS, PAUSE_SECONDS, download, put


class DownloadTests(unittest.TestCase):
    def test_checks_every_downloaded_byte_and_refuses_existing_output(self):
        with tempfile.TemporaryDirectory() as temporary:
            source = Path(temporary, 'source')
            source.write_bytes(b'pinned test fixture')
            pin = {'url': source.as_uri(), 'bytes': source.stat().st_size,
                   'sha256': hashlib.sha256(source.read_bytes()).hexdigest()}
            target = Path(temporary, 'download')
            download(pin, target)
            self.assertEqual(target.read_bytes(), source.read_bytes())
            with self.assertRaises(FileExistsError):
                download(pin, target)
            for field, value in [('bytes', pin['bytes'] - 1), ('bytes', pin['bytes'] + 1),
                                 ('sha256', '0' * 64)]:
                target.unlink(missing_ok=True)
                with self.subTest(field=field, value=value), self.assertRaises(ValueError):
                    download(dict(pin, **{field: value}), target, sleep=lambda seconds: None)
                # A refused download leaves nothing behind.
                self.assertFalse(target.exists())


WHOLE = b'pinned test fixture'
PIN = {'url': 'https://fixtures.invalid/model.gguf', 'bytes': len(WHOLE),
       'sha256': hashlib.sha256(WHOLE).hexdigest()}


class Served:
    """An opener that serves each scripted reply in turn: bytes as the
    response's body, or an exception raised as the connection's failure."""

    def __init__(self, *replies):
        self.replies = list(replies)
        self.opened = 0

    def __call__(self, url, timeout):
        self.opened += 1
        reply = self.replies.pop(0)
        if isinstance(reply, Exception):
            raise reply
        return io.BytesIO(reply)


class RetryTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.target = Path(self.temporary.name, 'download')
        self.paused = []

    def tearDown(self):
        self.temporary.cleanup()

    def fetch(self, served):
        download(PIN, self.target, opener=served, sleep=self.paused.append)

    def test_a_short_download_is_fetched_again_from_an_empty_file(self):
        served = Served(WHOLE[:5], WHOLE)
        self.fetch(served)
        self.assertEqual(self.target.read_bytes(), WHOLE)
        self.assertEqual((served.opened, self.paused), (2, [PAUSE_SECONDS]))

    def test_a_garbled_download_or_a_failed_connection_is_fetched_again(self):
        garbled = b'X' + WHOLE[1:]
        served = Served(garbled, urllib.error.URLError('connection reset'), WHOLE)
        self.fetch(served)
        self.assertEqual(self.target.read_bytes(), WHOLE)
        self.assertEqual(served.opened, 3)

    def test_one_the_host_stopped_sending_is_fetched_again(self):
        class Stopped(io.BytesIO):
            def read(self, size=-1):
                raise http.client.IncompleteRead(b'')

        self.fetch(lambda url, timeout: Stopped() if not self.paused else io.BytesIO(WHOLE))
        self.assertEqual((self.target.read_bytes(), self.paused), (WHOLE, [PAUSE_SECONDS]))

    def test_a_busy_host_is_waited_for_as_long_as_it_asks(self):
        def busy(code, asked=None, limit=None):
            headers = email.message.Message()
            for name, value in [('Retry-After', asked), ('RateLimit', limit)]:
                if value is not None:
                    headers[name] = value
            return urllib.error.HTTPError(PIN['url'], code, 'busy', headers, None)

        for replies, paused in [
            ([busy(429), busy(503), busy(429), busy(429)], [30, 60, 120, 210]),
            ([busy(429, '17'), busy(429, '0'), busy(429, '250')], [17, 5, 250]),
            ([busy(429, '300'), busy(429, '300')], [300, 120]),
            # As Hugging Face says it.
            ([busy(429, limit='"resolvers";r=0;t=108')], [108]),
            ([busy(429, '9', '"resolvers";r=0;t=108')], [9]),
            ([busy(429, limit='"api";r=900;t=3, "resolvers";r=0;t=250, "pages";r=9;t=40')], [250]),
            ([busy(429, 'Wed, 21 Oct 2026 07:28:00 GMT'), busy(429, '-3'), busy(429, '9' * 5000)], [30, 60, 120]),
            ([busy(429, limit='"resolvers";r=0'), busy(429, limit='t'), busy(429, limit=';t=' + '9' * 5000)], [30, 60, 120]),
            # It isn't one of the tries a broken download has.
            ([WHOLE[:5], busy(429, '9'), WHOLE[:5]], [5, 9, 5]),
        ]:
            with self.subTest(paused=paused):
                self.target.unlink(missing_ok=True)
                self.paused.clear()
                self.fetch(Served(*replies, WHOLE))
                self.assertEqual(self.target.read_bytes(), WHOLE)
                self.assertEqual(self.paused, paused)

        # Seven minutes in all, then it's refused.
        for asked, paused in [(None, [30, 60, 120, 210]), ('200', [200, 200, 20])]:
            with self.subTest(asked=asked):
                self.target.unlink(missing_ok=True)
                self.paused.clear()
                served = Served(*[busy(429, asked) for _ in range(9)])
                with self.assertRaises(urllib.error.HTTPError):
                    self.fetch(served)
                self.assertEqual((served.opened, self.paused), (len(paused) + 1, paused))
                self.assertFalse(self.target.exists())

    def test_another_refusal_is_not_waited_for(self):
        gone = [urllib.error.HTTPError(PIN['url'], 404, 'gone', None, None) for _ in range(ATTEMPTS)]
        with self.assertRaises(urllib.error.HTTPError):
            self.fetch(Served(*gone))
        self.assertEqual(self.paused, [5] * (ATTEMPTS - 1))

    def test_one_never_right_is_refused_as_before_and_nothing_is_left(self):
        served = Served(*[WHOLE[:5]] * ATTEMPTS)
        with self.assertRaisesRegex(ValueError, 'does not match its pinned size and SHA-256'):
            self.fetch(served)
        self.assertEqual((served.opened, len(self.paused)), (ATTEMPTS, ATTEMPTS - 1))
        self.assertFalse(self.target.exists())

    def test_one_bigger_than_its_pin_is_refused_at_once(self):
        served = Served(WHOLE + b'more', WHOLE)
        with self.assertRaisesRegex(ValueError, 'exceeds pinned size'):
            self.fetch(served)
        self.assertEqual((served.opened, self.paused), (1, []))
        self.assertFalse(self.target.exists())

    def test_an_existing_output_is_refused_and_left_as_it_was(self):
        self.target.write_bytes(b'already here')
        served = Served(WHOLE)
        with self.assertRaises(FileExistsError):
            self.fetch(served)
        self.assertEqual((served.opened, self.target.read_bytes()), (0, b'already here'))


class KeptTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.kept = Path(self.temporary.name, 'deep', 'kept')
        self.target = Path(self.temporary.name, 'model.gguf')
        self.fetched = 0

    def tearDown(self):
        self.temporary.cleanup()

    def put(self, kept=None):
        def fetch(pin, destination):
            self.fetched += 1
            destination.write_bytes(WHOLE)

        self.target.unlink(missing_ok=True)
        put(PIN, self.target, kept, fetch)
        self.assertEqual(self.target.read_bytes(), WHOLE)

    def test_the_host_is_asked_once_and_never_for_what_is_kept(self):
        self.put(self.kept)
        self.put(self.kept)
        self.assertEqual(self.fetched, 1)
        self.put()
        self.assertEqual(self.fetched, 2, 'with nowhere to keep it, each run asks')

    def test_a_kept_copy_that_is_not_the_pinned_one_is_never_used(self):
        for number, wrong in enumerate([b'X' + WHOLE[1:], WHOLE[:-1], WHOLE + b'!', b''], 1):
            with self.subTest(wrong=wrong):
                self.kept.mkdir(parents=True, exist_ok=True)
                Path(self.kept, 'model.gguf').write_bytes(wrong)
                self.put(self.kept)
                self.assertEqual(self.fetched, number)
                self.assertEqual(Path(self.kept, 'model.gguf').read_bytes(), WHOLE)

    def test_a_wrong_copy_is_let_go_of_before_the_real_one_is_fetched(self):
        source = Path(self.temporary.name, 'source')
        source.write_bytes(WHOLE)
        self.kept.mkdir(parents=True)
        Path(self.kept, 'model.gguf').write_bytes(WHOLE[:-1])
        put(dict(PIN, url=source.as_uri()), self.target, self.kept)
        self.assertEqual(self.target.read_bytes(), WHOLE)

    def test_the_command_passes_on_where_copies_are_kept(self):
        class Enough(Exception):
            pass

        with (mock.patch.object(fetch_hosted_model, 'put', side_effect=[None, Enough]) as puts,
              mock.patch('sys.argv', ['fetch', str(Path(self.temporary.name, 'to')), '--kept', str(self.kept)]),
              self.assertRaises(Enough)):
            fetch_hosted_model.main()
        self.assertEqual([call.args[2] for call in puts.call_args_list], [self.kept, self.kept])

    def test_an_existing_output_is_refused_with_a_copy_kept_too(self):
        self.put(self.kept)
        self.target.write_bytes(b'already here')
        with self.assertRaises(FileExistsError):
            put(PIN, self.target, self.kept)
        self.assertEqual(self.target.read_bytes(), b'already here')


if __name__ == '__main__':
    unittest.main()
