#!/usr/bin/env python3
"""Benchmark the host's encoded synthetic timeline with system libzstd level 1."""
from ctypes import CDLL, c_int, c_size_t, c_void_p, create_string_buffer
from ctypes.util import find_library
from pathlib import Path
from statistics import median
import sys
import time

lib = CDLL(find_library("zstd"))
lib.ZSTD_compressBound.argtypes = [c_size_t]
lib.ZSTD_compressBound.restype = c_size_t
pair = [c_void_p, c_size_t, c_void_p, c_size_t]
lib.ZSTD_compress.argtypes = [*pair, c_int]
lib.ZSTD_compress.restype = c_size_t
lib.ZSTD_decompress.argtypes = pair
lib.ZSTD_decompress.restype = c_size_t

raw = Path(sys.argv[1]).read_bytes()
out = create_string_buffer(lib.ZSTD_compressBound(len(raw)))
restored = create_string_buffer(len(raw))
compress, decompress = [], []
for _ in range(31):
    start = time.perf_counter_ns()
    size = lib.ZSTD_compress(out, len(out), raw, len(raw), 1)
    compress.append(time.perf_counter_ns() - start)
    if size > len(out):
        raise ValueError("zstd compression failed")
    start = time.perf_counter_ns()
    n = lib.ZSTD_decompress(restored, len(restored), out, size)
    decompress.append(time.perf_counter_ns() - start)
    if n != len(raw) or restored.raw != raw:
        raise ValueError("zstd round trip failed")
print(f"CODEC zstd1_only bytes={size} encode_ns={median(compress)} decode_ns={median(decompress)}")
