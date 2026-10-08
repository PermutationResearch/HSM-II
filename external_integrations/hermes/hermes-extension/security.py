"""Credential and filesystem boundaries independent of the optional Hermes runtime."""
import hmac
import os
import re
from pathlib import Path


def authorized(authorization: str, token: str) -> bool:
    if not token:
        return False
    return hmac.compare_digest(authorization.encode('utf-8'), f'Bearer {token}'.encode('utf-8'))


def write_skill(root: Path, name: str, content: str) -> None:
    if not re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9_-]{0,127}', name):
        raise ValueError('skill name must be a bounded alphanumeric slug')
    if root.is_symlink():
        raise ValueError('skills directory must not be a symlink')
    root.mkdir(parents=True, exist_ok=True, mode=0o700)
    directory = os.open(root, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        descriptor = os.open(f'hsmii_{name}.md', os.O_WRONLY | os.O_CREAT | os.O_TRUNC | os.O_NOFOLLOW, 0o600, dir_fd=directory)
        with os.fdopen(descriptor, 'w', encoding='utf-8') as output:
            output.write(content)
            output.flush()
            os.fsync(output.fileno())
    finally:
        os.close(directory)
