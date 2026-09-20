"""Exercise Git's index-file protocol without implementing an index writer."""
import contextlib
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


class Transaction:
    def __init__(self, repo):
        self.repo = repo
        self.index = Path(repo.git('rev-parse', '--path-format=absolute', '--git-path', 'index').stdout.decode().strip())
        self.lock = self.index.with_name('index.lock')

    def __enter__(self):
        # Never remove a pre-existing lock, including a stale one.
        with self.lock.open('xb') as output:
            if self.index.exists():
                with self.index.open('rb') as source:
                    shutil.copyfileobj(source, output)
        self.env = {'GIT_INDEX_FILE': str(self.lock)}
        if not self.index.exists():
            self.repo.git('read-tree', '--empty', env=self.env)
        return self

    def git(self, *args, **kwargs):
        return self.repo.git(*args, env=self.env, **kwargs)

    def captured(self, path, data, mode="100644"):
        oid = self.git("hash-object", "-w", "--path=" + path, "--stdin", data=data).stdout.strip()
        self.git("update-index", "--add", "--replace", "-z", "--index-info",
                 data=mode.encode() + b" " + oid + b"\t" + path.encode() + b"\0")

    def publish(self):
        os.replace(self.lock, self.index)

    def __exit__(self, *_):
        with contextlib.suppress(FileNotFoundError):
            self.lock.unlink()


class Repo:
    def __init__(self, root, object_format='sha1'):
        self.root = root
        self.git('init', '-q', '--object-format=' + object_format)
        self.git('config', 'user.name', 'Index experiment')
        self.git('config', 'user.email', 'experiment@example.invalid')
        self.git('config', 'commit.gpgSign', 'false')
        self.git('config', 'core.hooksPath', str(root / '.git' / 'hooks'))

    def git(self, *args, env=None, data=None, check=True):
        clean = {key: value for key, value in os.environ.items() if not key.startswith('GIT_')}
        clean.update(GIT_CONFIG_NOSYSTEM='1', GIT_CONFIG_GLOBAL='/dev/null', GIT_TERMINAL_PROMPT='0')
        clean.update(env or {})
        result = subprocess.run(['git', '--no-optional-locks', '--literal-pathspecs', *args], cwd=self.root,
                                env=clean, input=data, capture_output=True)
        if check and result.returncode:
            raise AssertionError((args, result.stderr.decode(errors='replace')))
        return result

    def write(self, path, data):
        target = self.root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(data)

    def seed(self):
        self.write('file', b'base\n')
        self.git('add', 'file')
        self.git('commit', '-qm', 'base')


class Checks(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.repo = Repo(Path(self.temp.name))

    def test_existing_lock_is_never_removed(self):
        lock = self.repo.root / '.git/index.lock'
        lock.write_bytes(b'owned elsewhere')
        with self.assertRaises(FileExistsError):
            with Transaction(self.repo):
                pass
        self.assertEqual(lock.read_bytes(), b'owned elsewhere')

    def test_unborn_and_sha256(self):
        for fmt in ('sha1', 'sha256'):
            with self.subTest(fmt=fmt), tempfile.TemporaryDirectory() as folder:
                repo = Repo(Path(folder), fmt)
                repo.write('file', b'new\n')
                with Transaction(repo) as tx:
                    tx.git('add', 'file')
                    self.assertNotEqual(repo.git('add', 'file', check=False).returncode, 0)
                    tx.publish()
                self.assertEqual(repo.git('show', ':file').stdout, b'new\n')

    def test_atomic_publication_and_rollback(self):
        repo = self.repo
        repo.seed()
        before = (repo.root / '.git/index').read_bytes()
        repo.write('file', b'captured\n')
        with Transaction(repo) as tx:
            tx.git('add', 'file')
            self.assertEqual(repo.git('show', ':file').stdout, b'base\n')
        self.assertEqual((repo.root / '.git/index').read_bytes(), before)
        with Transaction(repo) as tx:
            tx.git('add', 'file')
            repo.write('file', b'later\n')
            self.assertNotEqual(repo.git('add', 'file', check=False).returncode, 0)
            tx.publish()
        self.assertEqual(repo.git('show', ':file').stdout, b'captured\n')
        self.assertEqual((repo.root / 'file').read_bytes(), b'later\n')

    def test_plumbing_preserves_filters_modes_links_and_deletion(self):
        repo = self.repo
        repo.seed()
        repo.write('.gitattributes', b'crlf text eol=crlf\nfiltered filter=upper\n')
        repo.git('config', 'filter.upper.clean', 'tr a-z A-Z')
        repo.write('file', b'partially staged\n')
        repo.git('add', 'file')
        with Transaction(repo) as tx:
            tx.captured('file', b'captured\n')
            tx.captured('crlf', b'one\r\ntwo\r\n')
            tx.captured('filtered', b'lower\n')
            tx.captured('executable', b'#!/bin/sh\n', '100755')
            tx.captured('link', b'file', '120000')
            tx.captured('renamed', b'captured\n')
            tx.git('update-index', '-z', '--index-info', data=b'0 ' + b'0' * 40 + b'\tfile\0')
            tx.publish()
        self.assertEqual(repo.git('show', ':crlf').stdout, b'one\ntwo\n')
        self.assertEqual(repo.git('show', ':filtered').stdout, b'LOWER\n')
        self.assertEqual(repo.git('show', ':link').stdout, b'file')
        self.assertTrue(repo.git('ls-files', '-s', 'link').stdout.startswith(b'120000'))
        self.assertTrue(repo.git('ls-files', '-s', 'executable').stdout.startswith(b'100755'))
        self.assertEqual(repo.git('ls-files', 'file').stdout, b'')
        self.assertEqual(repo.git('show', ':renamed').stdout, b'captured\n')

    def test_split_index(self):
        repo = self.repo
        repo.seed()
        repo.git('update-index', '--split-index')
        repo.write('file', b'split\n')
        with Transaction(repo) as tx:
            tx.git('add', 'file')
            tx.publish()
        self.assertEqual(repo.git('show', ':file').stdout, b'split\n')
        repo.git('fsck', '--no-dangling')

    def test_linked_worktree(self):
        repo = self.repo
        repo.seed()
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder) / 'linked'
            repo.git('worktree', 'add', '-qb', 'linked', str(root))
            linked = object.__new__(Repo)
            linked.root = root
            linked.write('file', b'linked\n')
            with Transaction(linked) as tx:
                tx.git('add', 'file')
                tx.publish()
            self.assertEqual(linked.git('show', ':file').stdout, b'linked\n')
            self.assertEqual(repo.git('show', ':file').stdout, b'base\n')

    def test_hooks_can_modify_the_transaction_index(self):
        repo = self.repo
        repo.seed()
        repo.write('file', b'reviewed\n')
        repo.git('add', 'file')
        repo.write('.git/hooks/pre-commit', b'#!/bin/sh\nprintf "hook\\n" > hook-file\ngit add hook-file\n')
        (repo.root / '.git/hooks/pre-commit').chmod(0o755)
        with Transaction(repo) as tx:
            self.assertNotEqual(repo.git('add', 'file', check=False).returncode, 0)
            tx.git('commit', '-qm', 'with hook')
            tx.publish()
        self.assertEqual(repo.git('show', 'HEAD:hook-file').stdout, b'hook\n')
        self.assertEqual(repo.git('diff', '--cached').stdout, b'')
        self.assertFalse((repo.root / '.git/index.lock.lock').exists())

    def test_refused_hook_does_not_move_head(self):
        repo = self.repo
        repo.seed()
        before = repo.git('rev-parse', 'HEAD').stdout
        repo.write('file', b'candidate\n')
        repo.git('add', 'file')
        repo.write('.git/hooks/pre-commit', b'#!/bin/sh\nexit 1\n')
        (repo.root / '.git/hooks/pre-commit').chmod(0o755)
        with Transaction(repo) as tx:
            self.assertNotEqual(tx.git('commit', '-qm', 'refused', check=False).returncode, 0)
        self.assertEqual(repo.git('rev-parse', 'HEAD').stdout, before)
        self.assertEqual(repo.git('show', ':file').stdout, b'candidate\n')


if __name__ == '__main__':
    print(subprocess.check_output(['git', '--version']).decode().strip(), flush=True)
    unittest.main(verbosity=2)
