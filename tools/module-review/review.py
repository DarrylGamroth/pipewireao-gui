"""Helpers for testing the local module host."""

import select
import time
from pathlib import Path


def line(process, timeout=15):
    ready, _, _ = select.select([process.stdout], [], [], timeout)
    if not ready:
        raise TimeoutError("module host did not finish its command")
    result = process.stdout.readline().strip()
    if not result:
        raise RuntimeError(f"module host exited: {process.poll()}")
    return result


def command(process, text, timeout=15):
    process.stdin.write(text + "\n")
    process.stdin.flush()
    return line(process, timeout)


def wait_for_thread_count(process, expected, timeout=1):
    """Allow /proc task removal to follow an already completed native join.

    This does not extend the unload deadline or replace the module's joins.
    Linux can still expose a task entry after pthread_join has returned.
    """
    started = time.monotonic()
    while True:
        assert process.poll() is None, 'module host exited during task retirement'
        count = len(list(Path(f'/proc/{process.pid}/task').iterdir()))
        if count == expected:
            return time.monotonic() - started
        assert time.monotonic() - started < timeout, f'Expected {expected} host tasks, found {count}'
        time.sleep(.01)
