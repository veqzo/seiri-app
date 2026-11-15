#!/usr/bin/env python3
"""Supplementary offline Codex prompt equivalence probe; no token counts or model calls."""
import copy
import errno
import json
import os
from pathlib import Path
import pty
import select
import shutil
import subprocess
import sys
import tempfile
import time

APP = Path(__file__).resolve().parent.parent
INSTRUCTION = 'SEIRI_SYNTHETIC_INSTRUCTION_8f2a'
SKILL = 'SEIRI_SYNTHETIC_SKILL_4b7c'


def normalize(items):
    """Remove only per-run transport identifiers and timestamps, not prompt content."""
    if not isinstance(items, list) or not items or not all(isinstance(x, dict) for x in items):
        raise ValueError('unexpected prompt format')
    result = copy.deepcopy(items)
    for item in result:
        item.pop('id', None)
        metadata = item.get('internal_chat_message_metadata_passthrough')
        if isinstance(metadata, dict):
            metadata.pop('create_time', None)
    return result


def run_pty(argv, cwd, env, timeout=30):
    master, slave = pty.openpty()
    try:
        process = subprocess.Popen(argv, cwd=cwd, env=env, stdin=slave, stdout=slave, stderr=slave, close_fds=True)
    finally:
        os.close(slave)
    chunks = []
    deadline = time.monotonic() + timeout
    try:
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError('Codex probe timed out')
            ready, _, _ = select.select([master], [], [], remaining)
            if not ready:
                raise TimeoutError('Codex probe timed out')
            try:
                data = os.read(master, 65536)
            except OSError as exc:
                if exc.errno == errno.EIO:
                    break
                raise
            if not data:
                break
            chunks.append(data)
        if process.wait(timeout=max(0.1, deadline - time.monotonic())) != 0:
            raise RuntimeError('Codex probe failed')
        return b''.join(chunks)
    finally:
        if process.poll() is None:
            process.kill()
            process.wait()
        os.close(master)


def main():
    binary = shutil.which('codex')
    if binary is None:
        raise RuntimeError('official Codex CLI not found on PATH')
    with tempfile.TemporaryDirectory(prefix='seiri-codex-bench-') as temp:
        root = Path(temp).resolve()
        home, project = root / 'home', root / 'project'
        codex, agents = home / '.codex', home / '.agents'
        for folder in (codex, agents / 'skills', project, root / 'seiri', root / 'claude', root / 'fixture'):
            folder.mkdir(parents=True, exist_ok=True)
        env = {'HOME': str(home), 'CODEX_HOME': str(codex), 'PATH': '/usr/bin:/bin:/opt/homebrew/bin', 'TERM': 'dumb'}
        instruction = INSTRUCTION + '\n'
        skill = '---\nname: fixture\ndescription: ' + SKILL + '\n---\nSynthetic fixture body.\n'
        (root / 'fixture/AGENTS.md').write_text(instruction)
        (root / 'fixture/SKILL.md').write_text(skill)
        (codex / 'AGENTS.md').write_text(instruction)
        (agents / 'skills/fixture').mkdir()
        (agents / 'skills/fixture/SKILL.md').write_text(skill)
        version = run_pty([binary, '--version'], project, env).decode().strip()
        direct = normalize(json.loads(run_pty([binary, 'debug', 'prompt-input', 'synthetic prompt'], project, env)))
        (codex / 'AGENTS.md').unlink()
        shutil.rmtree(agents / 'skills/fixture')
        result = subprocess.run(['cargo', 'run', '--quiet', '--locked', '-p', 'seiri-core', '--example', 'place_codex_bench_fixture', '--', str(root)], cwd=APP, capture_output=True)
        if result.returncode:
            raise RuntimeError('synthetic fixture activation failed')
        placed = normalize(json.loads(run_pty([binary, 'debug', 'prompt-input', 'synthetic prompt'], project, env)))
        encoded = json.dumps(direct)
        if INSTRUCTION not in encoded or SKILL not in encoded:
            raise RuntimeError('Codex did not load both synthetic markers')
        if direct != placed:
            raise RuntimeError('Codex model-visible prompts differ')
        print(f'{version}: synthetic Codex prompt equivalence passed; no token count measured')


if __name__ == '__main__':
    try:
        main()
    except (OSError, ValueError, RuntimeError, TimeoutError, subprocess.SubprocessError) as exc:
        print(f'Codex prompt equivalence failed: {type(exc).__name__}', file=sys.stderr)
        sys.exit(1)
