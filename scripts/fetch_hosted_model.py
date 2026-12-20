"""Fetch SHA-256-pinned, test-only llama.cpp and Qwen fixtures outside the clone."""

import argparse
import hashlib
import json
from pathlib import Path
import sys
import tarfile
import time
import urllib.request


# A fixture that arrives short or garbled (a connection can end early with
# no error) is fetched again, from scratch, at most this many times (#624).
ATTEMPTS = 3
PAUSE_SECONDS = 5
# A host that says it's busy is waited for instead, as long as it asks and
# never longer than the last of these, which are for one that doesn't say.
BUSY = (429, 503)
BUSY_SECONDS = (30, 60, 120)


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
    """The seconds a busy host asked for in `error`, or `otherwise`."""
    asked = (error.headers or {}).get('Retry-After') or ''
    if not (asked.isascii() and asked.isdigit()):
        return otherwise
    return min(max(int(asked), PAUSE_SECONDS), BUSY_SECONDS[-1])


def download(pin, destination, opener=urllib.request.urlopen, sleep=time.sleep):
    """Fetches `pin` to `destination`, a file that mustn't exist, checked
    against its pinned size and SHA-256. A short or garbled download, or a
    connection that fails, is fetched again from an empty file, and so is one
    from a busy host, after longer; one bigger than its pin is refused at
    once. Nothing is left behind on failure."""
    if destination.exists() or destination.is_symlink():
        raise FileExistsError(destination)
    attempt, waits = 1, list(BUSY_SECONDS)
    while True:
        try:
            fetch_once(pin, destination, opener)
            return
        except FileExistsError:
            raise
        except Oversize:
            destination.unlink(missing_ok=True)
            raise
        except (Mismatch, OSError) as error:
            destination.unlink(missing_ok=True)
            if getattr(error, 'code', None) in BUSY:
                if not waits:
                    raise
                pause = busy_pause(error, waits.pop(0))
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


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('destination', type=Path)
    args = parser.parse_args()
    destination = args.destination.resolve()
    repo = Path(__file__).resolve().parents[1]
    if destination == repo or repo in destination.parents:
        parser.error('Fixtures belong outside the checkout')
    destination.mkdir(mode=0o700, parents=True, exist_ok=False)
    pins = json.loads(Path(__file__).with_name('hosted-model-pins.json').read_text(encoding='utf-8'))
    archive = destination / 'llama.tar.gz'
    download(pins['llama_cpp'], archive)
    download(pins['model'], destination / 'model.gguf')
    # Python 3.12+ data filter rejects traversal, device entries and unsafe links.
    with tarfile.open(archive) as package:
        package.extractall(destination / 'llama', filter='data')
    servers = list((destination / 'llama').rglob('llama-server'))
    if len(servers) != 1 or not servers[0].is_file():
        raise ValueError('Expected one pinned llama-server')
    (destination / 'paths.json').write_text(json.dumps({
        'server': str(servers[0]), 'model': str(destination / 'model.gguf')}, indent=2) + '\n', encoding='utf-8')
    print('Downloaded and verified both test fixtures')


if __name__ == '__main__':
    main()
