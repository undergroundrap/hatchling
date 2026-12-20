"""Fetch SHA-256-pinned, test-only llama.cpp and Qwen fixtures outside the clone."""

import argparse
import hashlib
import http.client
import json
from pathlib import Path
import re
import shutil
import sys
import tarfile
import time
import urllib.request


# A fixture that arrives short or garbled (a connection can end early with
# no error) is fetched again, from scratch, at most this many times (#624).
ATTEMPTS = 3
PAUSE_SECONDS = 5
# A host that says it's busy is waited for instead: as long as it asks, or
# half a minute and then twice as long each time. Never longer than this in
# all, which is past the five minutes Hugging Face counts its limit over.
BUSY = (429, 503)
BUSY_SECONDS = 30
BUSY_IN_ALL = 420


class Oversize(ValueError):
    """More bytes than the pin says: refused at once, never fetched again."""


class Mismatch(ValueError):
    """Not the pinned size and SHA-256: fetched again, then refused."""


def fetch_once(pin, destination, opener):
    digest = hashlib.sha256()
    count = 0
    with opener(pin['url'], timeout=120) as response, destination.open('xb') as output:
        while chunk := response.read(1024 * 1024):
            count += len(chunk)
            if count > pin['bytes']:
                raise Oversize('Fixture exceeds pinned size')
            digest.update(chunk)
            output.write(chunk)
    if count != pin['bytes'] or digest.hexdigest() != pin['sha256']:
        raise Mismatch('Fixture does not match its pinned size and SHA-256')


def busy_pause(error, otherwise):
    """The seconds a busy host asked for in `error`, or `otherwise`.

    In `Retry-After`, or in `RateLimit`, which Hugging Face sends instead:
    `"resolvers";r=0;t=108` is nothing left for 108 seconds. The longest, when
    it counts several things."""
    headers = error.headers or {}
    asked = (re.findall(r'^([0-9]{1,9})$', headers.get('Retry-After') or '')
             or re.findall(r';\s*t=([0-9]{1,9})(?![0-9])', headers.get('RateLimit') or ''))
    return max(PAUSE_SECONDS, *map(int, asked)) if asked else otherwise


def download(pin, destination, opener=urllib.request.urlopen, sleep=time.sleep):
    """Fetches `pin` to `destination`, a file that mustn't exist, checked
    against its pinned size and SHA-256. A short or garbled download, or a
    connection that fails, is fetched again from an empty file, and so is one
    from a busy host, after longer; one bigger than its pin is refused at
    once. Nothing is left behind on failure."""
    if destination.exists() or destination.is_symlink():
        raise FileExistsError(destination)
    attempt, otherwise, left = 1, BUSY_SECONDS, BUSY_IN_ALL
    while True:
        try:
            fetch_once(pin, destination, opener)
            return
        except FileExistsError:
            raise
        except Oversize:
            destination.unlink(missing_ok=True)
            raise
        except (Mismatch, OSError, http.client.HTTPException) as error:
            destination.unlink(missing_ok=True)
            if getattr(error, 'code', None) in BUSY:
                if not left:
                    raise
                pause = min(busy_pause(error, otherwise), left)
                otherwise, left = otherwise * 2, left - pause
                print(f'{pin["url"]}: the host is busy ({error}); fetching it again in {pause} s',
                      file=sys.stderr)
                sleep(pause)
                continue
            if attempt == ATTEMPTS:
                raise
            print(f'{pin["url"]}: attempt {attempt} of {ATTEMPTS} failed ({error}); fetching it again',
                  file=sys.stderr)
            attempt += 1
            sleep(PAUSE_SECONDS)


def put(pin, destination, kept=None, fetch=download):
    """Puts `pin` at `destination`: the copy an earlier run left in the
    directory `kept`, checked like any download, or else from its host, and
    then a copy is left there."""
    copy = kept / destination.name if kept else None
    if copy and copy.is_file() and not copy.is_symlink():
        try:
            fetch_once(dict(pin, url=copy.resolve().as_uri()), destination, urllib.request.urlopen)
            print(f'{destination.name}: the copy kept, checked')
            return
        except FileExistsError:
            raise
        except (Oversize, Mismatch, OSError) as error:
            destination.unlink(missing_ok=True)
            print(f'{destination.name}: the copy kept is no good ({error}); fetching it', file=sys.stderr)
    fetch(pin, destination)
    if copy:
        kept.mkdir(parents=True, exist_ok=True)
        copy.unlink(missing_ok=True)
        shutil.copyfile(destination, copy)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('destination', type=Path)
    parser.add_argument('--kept', type=Path, help='where an earlier run left its copies, and this one leaves its own')
    args = parser.parse_args()
    destination = args.destination.resolve()
    repo = Path(__file__).resolve().parents[1]
    if destination == repo or repo in destination.parents:
        parser.error('Fixtures belong outside the checkout')
    destination.mkdir(mode=0o700, parents=True, exist_ok=False)
    pins = json.loads(Path(__file__).with_name('hosted-model-pins.json').read_text(encoding='utf-8'))
    archive = destination / 'llama.tar.gz'
    put(pins['llama_cpp'], archive, args.kept)
    put(pins['model'], destination / 'model.gguf', args.kept)
    # Python 3.12+ data filter rejects traversal, device entries and unsafe links.
    with tarfile.open(archive) as package:
        package.extractall(destination / 'llama', filter='data')
    servers = list((destination / 'llama').rglob('llama-server'))
    if len(servers) != 1 or not servers[0].is_file():
        raise ValueError('Expected one pinned llama-server')
    (destination / 'paths.json').write_text(json.dumps({
        'server': str(servers[0]), 'model': str(destination / 'model.gguf')}, indent=2) + '\n', encoding='utf-8')
    print('Both test fixtures are in place and verified')


if __name__ == '__main__':
    main()
