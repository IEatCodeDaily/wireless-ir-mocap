"""Tests for tcp_stream.py — the FTMCS1 + length-prefixed JPEG protocol parser.

Uses a fake asyncio stream reader to feed synthetic bytes and verify the
parser handles headers, frames, EOF, and edge cases correctly.
"""
import asyncio
import struct

import numpy as np
import pytest

from mocap_studio.tcp_stream import (
    _read_header, _read_frame, StreamError, Frame,
)


class FakeReader:
    """Minimal asyncio.StreamReader stub that yields canned bytes."""

    def __init__(self, data: bytes):
        self._data = bytearray(data)
        self._pos = 0

    async def readline(self) -> bytes:
        idx = self._data.find(b"\n", self._pos)
        if idx < 0:
            raise asyncio.IncompleteReadError(self._data[self._pos:], None)
        line = bytes(self._data[self._pos:idx + 1])
        self._pos = idx + 1
        return line

    async def readexactly(self, n: int) -> bytes:
        if self._pos + n > len(self._data):
            remaining = bytes(self._data[self._pos:])
            self._pos = len(self._data)
            raise asyncio.IncompleteReadError(remaining, n)
        chunk = bytes(self._data[self._pos:self._pos + n])
        self._pos += n
        return chunk


def _make_jpeg(width=4, height=3) -> bytes:
    """A minimal valid-ish JPEG (FFD8FF...FFD9) for decode-tolerance tests."""
    # Real JPEG decode isn't needed; we just need bytes that won't crash the
    # length-prefix path. Use a tiny synthetic JFIF.
    return (b"\xff\xd8\xff\xe0\x00\x02JF" + b"\x00" * 20 + b"\xff\xd9")


def _frame_bytes(jpeg: bytes) -> bytes:
    """Encode a frame as [4-byte BE length][jpeg]."""
    return struct.pack(">I", len(jpeg)) + jpeg


class TestReadHeader:
    def test_valid_header(self):
        reader = FakeReader(b"FTMCS1 640 480\n")
        w, h = asyncio.run(_read_header(reader))
        assert (w, h) == (640, 480)

    def test_sxga_header(self):
        reader = FakeReader(b"FTMCS1 1280 1024\n")
        w, h = asyncio.run(_read_header(reader))
        assert (w, h) == (1280, 1024)

    def test_bad_prefix_raises(self):
        reader = FakeReader(b"HELLO 640 480\n")
        with pytest.raises(StreamError):
            asyncio.run(_read_header(reader))

    def test_eof_raises(self):
        reader = FakeReader(b"")
        with pytest.raises(StreamError):
            asyncio.run(_read_header(reader))


class TestReadFrame:
    def test_valid_frame(self):
        jpeg = _make_jpeg()
        data = b"FTMCS1 4 3\n" + _frame_bytes(jpeg)
        reader = FakeReader(data)
        asyncio.run(_read_header(reader))
        frame = asyncio.run(_read_frame(reader, 4, 3))
        assert frame is not None
        assert frame.jpeg == jpeg
        assert frame.width == 4
        assert frame.height == 3

    def test_eof_returns_none(self):
        reader = FakeReader(b"FTMCS1 4 3\n")
        asyncio.run(_read_header(reader))
        frame = asyncio.run(_read_frame(reader, 4, 3))
        assert frame is None  # clean EOF

    def test_implausible_length_raises(self):
        # 4-byte length prefix claiming 10MB
        data = b"FTMCS1 4 3\n" + struct.pack(">I", 10_000_000)
        reader = FakeReader(data)
        asyncio.run(_read_header(reader))
        with pytest.raises(StreamError):
            asyncio.run(_read_frame(reader, 4, 3))

    def test_corrupt_jpeg_yields_none_gray(self):
        """A frame whose bytes aren't a valid JPEG should set gray=None, not raise."""
        junk = b"\x00\x01\x02\x03not-a-jpeg"
        data = b"FTMCS1 4 3\n" + _frame_bytes(junk)
        reader = FakeReader(data)
        asyncio.run(_read_header(reader))
        frame = asyncio.run(_read_frame(reader, 4, 3))
        assert frame is not None
        assert frame.jpeg == junk
        assert frame.gray is None  # decode failed gracefully
