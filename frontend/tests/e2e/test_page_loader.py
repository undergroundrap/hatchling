"""The page's own loader (#527), in a real browser over HTTP.

The built app is served from dist/ on loopback, as the host serves it. A module
the app imports is made to fail: the page reloads once on its own, then says
Hatchling couldn't load and offers Reload; with the module back, Reload starts
the app and the reload is forgotten. A script that fails once the app is
running reloads nothing. The Machine view is watched the same way.
"""
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import json
import os
import shutil
import sys
import threading
import time
import unittest
from playwright.sync_api import sync_playwright, expect

ROOT = Path(__file__).resolve().parents[2]
DIST = ROOT / 'dist'
OUT = ROOT / 'artifacts' / 'page-loader'
RELOADED = 'hatchling-reloaded-after-a-failed-load'


class Quiet(SimpleHTTPRequestHandler):
    """Serves dist/ and counts each page asked for."""
    pages = []

    def log_message(self, *args):
        pass

    def do_GET(self):
        if self.path.split('?')[0].endswith('.html'):
            Quiet.pages.append(self.path)
        super().do_GET()


class PageLoaderTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        OUT.mkdir(parents=True, exist_ok=True)
        cls.server = ThreadingHTTPServer(('127.0.0.1', 0), partial(Quiet, directory=str(DIST)))
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()
        cls.base = f'http://127.0.0.1:{cls.server.server_address[1]}'
        cls.driver = sync_playwright().start()
        cls.browser = cls.driver.chromium.launch(executable_path=os.environ.get('CHROMIUM_PATH') or shutil.which('chromium'), headless=True, args=['--no-sandbox'])

    @classmethod
    def tearDownClass(cls):
        cls.browser.close()
        cls.driver.stop()
        cls.server.shutdown()

    def setUp(self):
        Quiet.pages.clear()
        self.context = self.browser.new_context(viewport={'width': 1280, 'height': 800}, color_scheme='dark')
        self.page = self.context.new_page()
        self.page.set_default_timeout(10000)

    def tearDown(self):
        self.context.close()

    def remembered(self):
        return self.page.evaluate('(key) => sessionStorage.getItem(key)', RELOADED)

    def test_01_a_module_that_fails_reloads_once_then_says_so_and_reload_recovers(self):
        self.page.route('**/app/automation/bridge.js', lambda route: route.abort())
        self.page.goto(f'{self.base}/index.html')
        alert = self.page.get_by_role('alert')
        expect(alert).to_contain_text('Hatchling couldn’t load')
        self.assertEqual(Quiet.pages, ['/index.html', '/index.html'], 'one reload on its own, no more')
        self.assertEqual(self.remembered(), '1')
        reload = self.page.get_by_role('button', name='Reload')
        expect(reload).to_be_focused()
        expect(self.page.locator('main#main.preview-startup')).to_have_count(1)
        self.page.screenshot(path=str(OUT / 'failed.png'))
        self.page.unroute('**/app/automation/bridge.js')
        reload.click()
        expect(self.page.locator('#message-input')).to_be_visible()
        expect(self.page.get_by_role('alert').filter(has_text='Hatchling couldn’t load')).to_have_count(0)
        self.assertIsNone(self.remembered(), 'a start that completes forgets the reload')

    def test_02_a_script_that_fails_once_the_app_runs_reloads_nothing(self):
        self.page.goto(f'{self.base}/index.html')
        expect(self.page.locator('#message-input')).to_be_visible()
        self.page.evaluate("""() => new Promise(resolve => {
            const script = document.createElement('script');
            script.src = './no-such-file.js';
            script.addEventListener('error', () => resolve());
            document.head.append(script);
        })""")
        self.page.wait_for_timeout(300)
        self.assertEqual(Quiet.pages, ['/index.html'])
        expect(self.page.locator('#message-input')).to_be_visible()

    def test_03_the_machine_view_is_watched_and_styled_the_same_way(self):
        self.page.route('**/app/machine/view.js', lambda route: route.abort())
        self.page.goto(f'{self.base}/machine.html')
        expect(self.page.get_by_role('alert')).to_contain_text('Hatchling couldn’t load')
        self.assertEqual(Quiet.pages, ['/machine.html', '/machine.html'])
        width = self.page.locator('main#main').evaluate('(node) => getComputedStyle(node).maxWidth')
        self.assertEqual(width, '520px', 'the startup styles are on the Machine page too')
        self.page.screenshot(path=str(OUT / 'machine-failed.png'))


if __name__ == '__main__':
    started = time.monotonic()
    suite = unittest.defaultTestLoader.loadTestsFromNames(sys.argv[1:], sys.modules[__name__]) if len(sys.argv) > 1 else unittest.defaultTestLoader.loadTestsFromTestCase(PageLoaderTests)
    result = unittest.TextTestRunner(verbosity=2).run(suite)
    (OUT / 'page-loader-browser-results.json').write_text(json.dumps({'tests': result.testsRun, 'failures': len(result.failures), 'errors': len(result.errors), 'success': result.wasSuccessful(), 'duration_seconds': round(time.monotonic() - started, 2), 'mode': 'Built dist/ over loopback HTTP; one module aborted by the browser'}, indent=2) + '\n')
    raise SystemExit(0 if result.wasSuccessful() else 1)
