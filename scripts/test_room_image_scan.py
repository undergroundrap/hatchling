import copy
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

scripts = Path(__file__).resolve().parent
judge = scripts / 'room-image-scan.py'

SBOM = {'components': [
    {'name': 'libxml2-16', 'version': '2.14.4+dfsg-1', 'purl': 'pkg:deb/debian/libxml2-16@2.14.4%2Bdfsg-1?arch=amd64'},
    {'name': 'pdfminer-six', 'version': '20260107', 'purl': 'pkg:pypi/pdfminer-six@20260107'},
    {'name': 'nodejs', 'version': '24.22.2', 'purl': 'pkg:generic/nodejs@24.22.2?arch=amd64'},
    {'name': 'hatchling-room', 'version': '0.10.0', 'purl': 'pkg:generic/hatchling-room@0.10.0?arch=amd64'},
]}

CATALOG = {'components': [
    {'name': 'debian', 'version': '13', 'type': 'operating-system'},
    {'name': 'libxml2-16', 'version': '2.14.4+dfsg-1', 'purl': 'pkg:deb/debian/libxml2-16@2.14.4%2Bdfsg-1?arch=amd64&distro=debian-13'},
    {'name': 'pdfminer.six', 'version': '20260107', 'purl': 'pkg:pypi/pdfminer.six@20260107'},
    {'name': 'node', 'version': '24.22.2', 'purl': 'pkg:generic/node@24.22.2'},
]}


def match(severity, state, name='libxml2-16', version='2.14.4+dfsg-1', ident='CVE-2026-0001',
          fixes=('2.14.4+dfsg-2',), kind='deb', nvd=None):
    found = {'vulnerability': {'id': ident, 'severity': severity,
                               'fix': {'state': state, 'versions': list(fixes) if state == 'fixed' else []}},
             'artifact': {'name': name, 'version': version, 'type': kind}}
    if nvd:
        found['relatedVulnerabilities'] = [{'id': ident, 'namespace': 'nvd:cpe', 'severity': nvd},
                                           {'id': 'GHSA-x', 'namespace': 'github:language:python', 'severity': 'Critical'}]
    return found


def scan(*matches, name='debian', version='13'):
    return {'distro': {'name': name, 'version': version}, 'matches': list(matches)}


class Judge(unittest.TestCase):
    def run_judge(self, scan_, catalog=CATALOG, sbom=SBOM):
        with tempfile.TemporaryDirectory() as tmp:
            paths = []
            for name, value in (('scan.json', scan_), ('scan.cdx.json', catalog), ('sbom.json', sbom)):
                path = Path(tmp) / name
                path.write_text(json.dumps(value), encoding='utf-8')
                paths.append(str(path))
            done = subprocess.run([sys.executable, '-I', str(judge), *paths],
                                  capture_output=True, text=True, check=False)
        self.assertEqual(done.stderr, '')
        return done.returncode, done.stdout

    def test_an_image_with_nothing_fixable_and_critical_passes(self):
        code, out = self.run_judge(scan(match('Critical', 'not-fixed'), match('High', 'fixed'),
                                        match('Low', 'wont-fix')))
        self.assertEqual(code, 0, out)
        self.assertIn("3 findings. The scan found each of the 3 packages the image's SBOM lists.", out)
        self.assertNotIn('Refused', out)

    def test_a_critical_with_a_fix_out_is_refused(self):
        code, out = self.run_judge(scan(match('Critical', 'fixed'), match('Critical', 'not-fixed', ident='CVE-2026-0002')))
        self.assertEqual(code, 1)
        self.assertIn('**Refused:** 1 critical with a fix out.', out)
        self.assertIn('| Critical | libxml2-16 | 2.14.4+dfsg-1 | CVE-2026-0001 | 2.14.4+dfsg-2 |', out)
        self.assertIn('| Critical | libxml2-16 | 2.14.4+dfsg-1 | CVE-2026-0002 | not-fixed |', out)

    def test_critical_and_high_are_listed_and_the_rest_counted(self):
        code, out = self.run_judge(scan(match('High', 'fixed', name='pdfminer.six', version='20260107', kind='python'),
                                        match('Medium', 'fixed', ident='CVE-2026-0003'),
                                        match('Medium', 'not-fixed', ident='CVE-2026-0004')))
        self.assertEqual(code, 0, out)
        self.assertIn('| High | pdfminer.six | 20260107 | CVE-2026-0001 | 2.14.4+dfsg-2 |', out)
        self.assertNotIn('CVE-2026-0003', out)
        self.assertIn('| Severity | fixed | not-fixed |', out)
        self.assertIn('| High | 1 | 0 |', out)
        self.assertIn('| Medium | 1 | 1 |', out)

    def test_nvds_rating_is_taken_when_it_is_higher(self):
        # Debian's tracker never says critical: by its rating alone, no
        # Debian package could stop a release.
        code, out = self.run_judge(scan(match('High', 'fixed', nvd='Critical')))
        self.assertEqual(code, 1, out)
        self.assertIn('| Critical (NVD) | libxml2-16 | 2.14.4+dfsg-1 | CVE-2026-0001 | 2.14.4+dfsg-2 |', out)
        self.assertIn('| Severity | fixed |', out)
        self.assertIn('| Critical | 1 |', out)

    def test_nvds_lower_rating_and_others_ratings_change_nothing(self):
        code, out = self.run_judge(scan(match('High', 'fixed', nvd='Medium')))
        self.assertEqual(code, 0, out)
        self.assertIn('| High | libxml2-16 |', out)
        self.assertNotIn('(NVD)', out)
        code, out = self.run_judge(scan(match('Unknown', 'fixed', nvd='High')))
        self.assertEqual(code, 0, out)
        self.assertIn('| High (NVD) | libxml2-16 |', out)
        code, out = self.run_judge(scan(match('Unknown', 'fixed')))
        self.assertEqual(code, 0, out)
        self.assertIn('| Unknown | 1 |', out)

    def test_debians_own_python_package_is_listed_not_refused(self):
        code, out = self.run_judge(scan(match('Critical', 'fixed', name='lxml', version='6.0.0', kind='python')))
        self.assertEqual(code, 0, out)
        self.assertIn("| Critical | lxml (Debian's, not in the SBOM) | 6.0.0 | CVE-2026-0001 |", out)

    def test_a_listed_wheel_or_node_with_a_fixed_critical_is_refused(self):
        for found in (match('Critical', 'fixed', name='pdfminer.six', version='20260107', kind='python'),
                      match('Critical', 'fixed', name='node', version='24.22.2', kind='binary')):
            code, out = self.run_judge(scan(found))
            self.assertEqual(code, 1, found)
            self.assertIn('**Refused:** 1 critical with a fix out.', out)

    def test_a_scan_that_missed_debian_is_refused(self):
        for name, version in (('ubuntu', '13'), ('debian', '12'), ('debian', '')):
            code, out = self.run_judge(scan(name=name, version=version))
            self.assertEqual(code, 1, (name, version))
            self.assertIn("Debian's advisories weren't read", out)
        code, out = self.run_judge({'matches': []})
        self.assertEqual(code, 1)
        self.assertIn('no distribution', out)

    def test_a_point_release_is_debian_13(self):
        code, out = self.run_judge(scan(version='13.4'))
        self.assertEqual(code, 0, out)

    def test_a_package_the_scan_never_found_is_refused(self):
        for kind, index, name in (('deb', 1, 'libxml2-16'), ('pypi', 2, 'pdfminer-six'), ('binary', 3, 'node')):
            catalog = copy.deepcopy(CATALOG)
            del catalog['components'][index]
            code, out = self.run_judge(scan(), catalog=catalog)
            self.assertEqual(code, 1, kind)
            self.assertIn(f'- {kind} `{name}`', out)

    def test_a_package_found_at_another_version_is_refused(self):
        catalog = copy.deepcopy(CATALOG)
        catalog['components'][1]['version'] = '2.14.4+dfsg-2'
        code, out = self.run_judge(scan(), catalog=catalog)
        self.assertEqual(code, 1)
        self.assertIn('- deb `libxml2-16` 2.14.4+dfsg-1', out)

    def test_a_wheels_name_is_matched_as_pip_matches_it(self):
        sbom = copy.deepcopy(SBOM)
        sbom['components'][1]['name'] = 'PDFMiner_Six'
        code, out = self.run_judge(scan(), sbom=sbom)
        self.assertEqual(code, 0, out)

    def test_the_supervisor_is_not_asked_of_the_scan(self):
        sbom = copy.deepcopy(SBOM)
        sbom['components'][3]['purl'] = 'pkg:generic/hatchling-room@0.10.0'
        code, out = self.run_judge(scan(), sbom=sbom)
        self.assertEqual(code, 0, out)
        self.assertNotIn('hatchling-room', out)


if __name__ == '__main__':
    unittest.main()
