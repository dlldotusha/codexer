"""Exercise the demo panel in a terminal. Run on a POSIX host."""
import fcntl
import os
import pty
import re
import select
import signal
import struct
import subprocess
import sys
import termios
import time

master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 18, 100, 0, 0))
env = os.environ | {"TERM": "xterm-256color", "LC_ALL": "ru_RU.UTF-8"}
process = subprocess.Popen([sys.argv[1], "--demo"], stdin=slave, stdout=slave, stderr=slave, env=env)
os.close(slave)


def read_until(needle, timeout=5):
    result = b""
    end = time.monotonic() + timeout
    while needle not in result and time.monotonic() < end:
        readable, _, _ = select.select([master], [], [], min(.2, end - time.monotonic()))
        if readable:
            try:
                result += os.read(master, 65536)
            except OSError:
                break
    assert needle in result, (needle, result[-2000:])
    return result


def read_page_number(row, column, number, timeout=5):
    result = b""
    pattern = (rb"\x1b\[" + str(row).encode() + b";" + str(column).encode()
               + rb"H(?:\x1b\[[0-9;]*m)*" + str(number).encode())
    end = time.monotonic() + timeout
    while not re.search(pattern, result) and time.monotonic() < end:
        readable, _, _ = select.select([master], [], [], min(.2, end - time.monotonic()))
        if readable:
            result += os.read(master, 65536)
    assert re.search(pattern, result), result[-2000:]


try:
    initial = read_until(b"maria.volkova@example.com")
    if b"dlldotusha/codexer" not in initial:
        initial += read_until(b"dlldotusha/codexer")
    assert "Страница 1/".encode() in initial
    assert b"dlldotusha/codexer" in initial
    pos = initial.index("Страница 1/".encode())
    cursor = list(re.finditer(rb"\x1b\[(\d+);(\d+)H", initial[:pos]))[-1]
    row, column = int(cursor.group(1)), int(cursor.group(2)) + len("Страница ")
    os.write(master, b"\x1b[C")
    read_page_number(row, column, 2)
    os.write(master, b"\x1b[D")
    read_page_number(row, column, 1)
    # Moving down through the list must cross the page boundary as well.
    os.write(master, b"\x1b[B" * 20)
    read_page_number(row, column, 2)
    os.write(master, b"\x03")
    # Keep consuming redraws for the remaining queued keys. A full PTY output
    # buffer on macOS otherwise blocks the program before it can read Ctrl+C.
    deadline = time.monotonic() + 10
    while process.poll() is None and time.monotonic() < deadline:
        if select.select([master], [], [], .1)[0]:
            try:
                if not os.read(master, 65536):
                    break
            except OSError:
                break
    assert process.wait(timeout=5) == 0
    print("PASS: demo panel opens on active account, paginates, and exits by keyboard.")
finally:
    if process.poll() is None:
        process.send_signal(signal.SIGTERM)
        process.wait(timeout=5)
    os.close(master)
