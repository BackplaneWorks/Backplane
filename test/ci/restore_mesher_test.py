"""Offline trust-boundary tests for the STEP helper."""
import hashlib
import io
import json
import os
from pathlib import Path
import runpy
import subprocess
import tempfile
import unittest
from unittest.mock import patch
import zipfile

ROOT = Path(__file__).resolve().parents[2]
module = runpy.run_path(str(ROOT / 'scripts/restore-mesher.py'))
restore = module['main']
REPO = module['REPO']
SHA = 'a' * 40


class Restore(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.dest = self.root / 'dist' / 'backplane-step2glb'
        self.output = self.root / 'out'
        self.env = dict(GITHUB_REPOSITORY_ID='42', GITHUB_REPOSITORY=REPO, ImageOS='ubuntu22',
                        GITHUB_RUN_ID='7', GITHUB_SHA=SHA, GITHUB_OUTPUT=str(self.output))
        env = patch.dict(os.environ, self.env)
        env.start()
        self.addCleanup(env.stop)
        self.files = {module['WORKFLOW']: ['100644', 'b' * 40]}
        self.key = module['key']('linux-x64', self.files)
        self.item = dict(id=1, name=self.key, expired=False,
                         workflow_run=dict(id=7, head_branch='main', head_sha=SHA,
                                           head_repository_id=42, repository_id=42))
        self.cert = dict(runInvocationURI=f'https://github.com/{REPO}/actions/runs/7/attempts/1',
                         sourceRepositoryIdentifier='42', buildTrigger='schedule')
        self.run_info = dict(id=7, run_attempt=1, event='schedule', conclusion='success', path=module['WORKFLOW'],
                             head_branch='main', head_sha=SHA, head_repository={'full_name': REPO},
                             repository={'full_name': REPO})
        self.tree = dict(truncated=False, tree=[dict(type='blob', path=module['WORKFLOW'],
                                                   mode='100644', sha='b' * 40)])
        self.payload = module['manifest'](self.key, 7, SHA, b'helper')
        self.archive()

    def archive(self, name=None, data=b'helper', extra=False):
        buf = io.BytesIO()
        with zipfile.ZipFile(buf, 'w') as z:
            z.writestr(name or self.dest.name, data)
            z.writestr(module['MANIFEST'], self.payload)
            if extra:
                z.writestr('other', b'other')
        self.zip = buf.getvalue()
        self.item['digest'] = 'sha256:' + hashlib.sha256(self.zip).hexdigest()

    def api(self, path):
        if path == 'actions/artifacts?name=' + self.key + '&per_page=100':
            return json.dumps(dict(artifacts=[self.item]))
        if path == 'actions/runs/7':
            return json.dumps(self.run_info)
        if path == f'git/trees/{SHA}?recursive=1':
            return json.dumps(self.tree)
        self.assertEqual(path, 'actions/artifacts/1/zip')
        return self.zip

    def attempt(self, accept=False, error=None, wrong_cert=False):
        with patch.dict(restore.__globals__, api=self.api, inputs=lambda: self.files), \
                patch('subprocess.run', side_effect=error) as verify:
            verify.return_value.stdout = json.dumps([dict(verificationResult=dict(
                signature=dict(certificate=self.cert)))])
            restore('restore', 'linux-x64', self.dest)
        self.assertEqual(self.dest.exists(), accept)
        self.assertEqual(self.output.exists(), accept)
        if not accept and not error and not wrong_cert:
            verify.assert_not_called()
        else:
            verify.assert_called_once()
            args = verify.call_args.args[0]
            self.assertTrue(verify.call_args.kwargs['check'])
            self.assertEqual(args[:3], ['gh', 'attestation', 'verify'])
            for flag, value in [('--repo', REPO), ('--signer-workflow', REPO + '/' + module['WORKFLOW']),
                                ('--source-ref', 'refs/heads/main'), ('--source-digest', SHA),
                                ('--signer-digest', SHA), ('--predicate-type', 'https://slsa.dev/provenance/v1')]:
                self.assertEqual(args[args.index(flag) + 1], value)
            self.assertIn('--deny-self-hosted-runners', args)

    def test_verified(self):
        self.attempt(accept=True)
        self.assertEqual(self.dest.read_bytes(), b'helper')
        self.assertEqual(self.output.read_text(), 'restored=true\n')

    def test_missing_or_invalid_attestation(self):
        for error in (subprocess.CalledProcessError(1, 'gh'), FileNotFoundError(),
                      subprocess.TimeoutExpired('gh', 60)):
            self.attempt(error=error)

    def test_wrong_certificate(self):
        for field, value in dict(runInvocationURI='other', sourceRepositoryIdentifier='999',
                                 buildTrigger='pull_request').items():
            with patch.dict(self.cert, {field: value}):
                self.attempt(wrong_cert=True)
        with patch.dict(self.run_info, run_attempt=2):
            self.attempt(wrong_cert=True)

    def test_provenance(self):
        for field, value in dict(id=8, event='pull_request', conclusion='failure', path='other.yml',
                                 head_branch='topic', head_sha='c' * 40,
                                 head_repository={'full_name': 'fork/repo'}).items():
            with patch.dict(self.run_info, {field: value}):
                self.attempt()
        for field, value in dict(expired=True, name='other', digest='sha256:bad').items():
            with patch.dict(self.item, {field: value}):
                self.attempt()
        with patch.dict(self.item['workflow_run'], head_repository_id=999):
            self.attempt()
        with patch.dict(self.tree, truncated=True):
            self.attempt()
        with patch.dict(self.tree['tree'][0], sha='d' * 40):
            self.attempt()

    def test_archive_and_manifest(self):
        self.zip += b'changed'
        self.attempt()
        self.archive('../helper')
        self.attempt()
        self.archive(extra=True)
        self.attempt()
        self.archive(data=b'altered after attestation')
        self.attempt()
        for key, run, sha in [('other-target', 7, SHA), (self.key, 8, SHA), (self.key, 7, 'd' * 40)]:
            self.payload = module['manifest'](key, run, sha, b'helper')
            self.archive()
            self.attempt()

    def test_signing_boundary(self):
        producer = (ROOT / module['WORKFLOW']).read_text()
        release = (ROOT / '.github/workflows/release.yml').read_text()
        for forbidden in ('secrets.', 'secrets:', 'pull_request', 'actions/cache@', 'self-hosted'):
            self.assertNotIn(forbidden, producer)
        self.assertLess(producer.index('actions/attest@'), producer.index('actions/upload-artifact@'))
        self.assertNotIn('attestations: write', release)
        self.assertLess(release.index('restore-mesher.py restore'), release.index('macOS Developer ID keychain'))
        self.assertLess(release.index('restore-mesher.py restore'), release.index('sign Windows binaries'))


if __name__ == '__main__':
    unittest.main()
