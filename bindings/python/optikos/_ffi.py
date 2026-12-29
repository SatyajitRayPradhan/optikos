"""Low-level `ctypes` bindings for the Optikos C ABI shared library (`optikos-ffi`).

Defines ABI version and capability constants, status codes, exception wrapping,
C-compatible structs (`OptikosSlice`, `OptikosBuffer`, opaque engine and event
subscription handles), shared-library discovery/loading, and UTF-8/byte slice
marshaling helpers.
"""

from __future__ import annotations

import ctypes
import os
import sys
from enum import IntEnum
from pathlib import Path


# Expected Optikos C ABI version reported by `optikos_abi_version()`.
OPTIKOS_ABI_VERSION = 1

# Bitflags returned by `optikos_capabilities_flags()`.
OPTIKOS_CAP_PERCEPTION = 1 << 0
OPTIKOS_CAP_ACTUATION = 1 << 1
OPTIKOS_CAP_HIT_TEST = 1 << 2
OPTIKOS_CAP_EVENTS = 1 << 3
OPTIKOS_CAP_CONFIG_JSON = 1 << 4
OPTIKOS_CAP_BINARY_OPTK = 1 << 5


class OptikosStatus(IntEnum):
    """C ABI integer status codes returned by Optikos FFI functions."""
    OK = 0
    INVALID_ARGUMENT = 2
    TARGET_NOT_FOUND_OR_AMBIGUOUS = 3
    INVALID_CONTROL_STATE_OR_OCCLUDED = 4
    POLICY_OR_PERMISSION_DENIED = 5
    TIMEOUT = 6
    UNSUPPORTED_ON_PLATFORM = 7
    INTERNAL_ERROR = 10
    INTERNAL_PANIC = 11


class OptikosError(RuntimeError):
    """Exception raised when an Optikos FFI call returns a non-OK status code.

        Attributes:
            status: Mapped `OptikosStatus` enum member if recognized, otherwise the raw
                integer status code.
    """

    def __init__(self, status: int, message: str) -> None:
        self.status = OptikosStatus(status) if status in OptikosStatus._value2member_map_ else status
        super().__init__(f"[{self.status!s}] {message}")


class OptikosSlice(ctypes.Structure):
    """Borrowed read-only byte slice (`ptr`, `len`) passed across the C ABI."""

    _fields_ = [
        ("ptr", ctypes.POINTER(ctypes.c_uint8)),
        ("len", ctypes.c_size_t),
    ]

    def to_bytes(self) -> bytes:
        """Copy the slice contents into a Python `bytes` object.

                Returns `b""` if `ptr` is null or `len` is zero.
        """
        if not self.ptr or self.len == 0:
            return b""
        return ctypes.string_at(self.ptr, self.len)

    def to_str(self) -> str:
        """Decode the slice contents as UTF-8 with replacement characters for invalid bytes."""
        return self.to_bytes().decode("utf-8", errors="replace")


class OptikosBuffer(ctypes.Structure):
    """Heap-allocated output buffer (`ptr`, `len`, `cap`, `format`) owned by Rust.

        Callers should copy out the data and release the buffer with
        `optikos_buffer_free`.
    """

    _fields_ = [
        ("ptr", ctypes.POINTER(ctypes.c_uint8)),
        ("len", ctypes.c_size_t),
        ("cap", ctypes.c_size_t),
        ("format", ctypes.c_uint32),
    ]

    def to_bytes(self) -> bytes:
        """Copy the initialized bytes (`ptr[..len]`) into a Python `bytes` object.

                Returns `b""` if `ptr` is null or `len` is zero.
        """
        if not self.ptr or self.len == 0:
            return b""
        return ctypes.string_at(self.ptr, self.len)

    def to_str(self) -> str:
        """Decode the buffer contents as UTF-8 with replacement characters for invalid bytes."""
        return self.to_bytes().decode("utf-8", errors="replace")


class OptikosEngine(ctypes.Structure):
    """Opaque handle wrapping a Rust `OptikosEngine` instance."""

    _fields_ = [("inner", ctypes.c_void_p)]


class OptikosEventSubscription(ctypes.Structure):
    """Opaque handle wrapping an active UI event subscription."""

    _fields_ = [("inner", ctypes.c_void_p)]


# C callback signature: `void callback(void *user_data, OptikosSlice event_json)`.
OptikosEventCallback = ctypes.CFUNCTYPE(None, ctypes.c_void_p, OptikosSlice)


def _lib_filenames() -> list[str]:
    """Return expected shared-library filenames for the current platform."""
    if sys.platform == "win32":
        return ["optikos.dll"]
    if sys.platform == "darwin":
        return ["liboptikos.dylib"]
    return ["liboptikos.so"]


def find_library(explicit_path: str | os.PathLike[str] | None = None) -> Path:
    """Locate the compiled Optikos shared library on disk.

        Search order:
        1. `explicit_path` if provided.
        2. `OPTIKOS_LIB_PATH` environment variable if set.
        3. Workspace `target/release` and `target/debug` directories.

        Raises:
            FileNotFoundError: If an explicit/env path does not exist or no built
                library can be found.
    """
    if explicit_path is not None:
        p = Path(explicit_path)
        if p.is_file():
            return p
        raise FileNotFoundError(f"Optikos shared library not found at: {p}")

    env_path = os.environ.get("OPTIKOS_LIB_PATH")
    if env_path:
        p = Path(env_path)
        if p.is_file():
            return p
        raise FileNotFoundError(f"OPTIKOS_LIB_PATH does not point to a file: {p}")

    repo_root = Path(__file__).resolve().parents[3]
    names = _lib_filenames()
    candidates = [
        repo_root / "target" / profile / name
        for profile in ("release", "debug")
        for name in names
    ]
    for candidate in candidates:
        if candidate.is_file():
            return candidate

    raise FileNotFoundError(
        "Could not locate Optikos shared library. Build it with "
        "`cargo build -p optikos-ffi` or set OPTIKOS_LIB_PATH."
    )


def load_library(explicit_path: str | os.PathLike[str] | None = None) -> ctypes.CDLL:
    """Load the Optikos shared library via `ctypes.CDLL` and bind C ABI signatures.

        Args:
            explicit_path: Optional path to the shared library forwarded to `find_library`.

        Returns:
            Configured `ctypes.CDLL` instance with `argtypes` and `restype` set for all
            exported Optikos C ABI functions.
    """
    lib_path = find_library(explicit_path)
    lib = ctypes.CDLL(str(lib_path))

    engine_ptr = ctypes.POINTER(OptikosEngine)
    sub_ptr = ctypes.POINTER(OptikosEventSubscription)
    buf_ptr = ctypes.POINTER(OptikosBuffer)

    lib.optikos_version.argtypes = []
    lib.optikos_version.restype = ctypes.c_char_p

    lib.optikos_abi_version.argtypes = []
    lib.optikos_abi_version.restype = ctypes.c_uint32

    lib.optikos_capabilities_flags.argtypes = []
    lib.optikos_capabilities_flags.restype = ctypes.c_uint64

    lib.optikos_last_error.argtypes = []
    lib.optikos_last_error.restype = OptikosSlice

    lib.optikos_buffer_free.argtypes = [buf_ptr]
    lib.optikos_buffer_free.restype = None

    lib.optikos_engine_new.argtypes = [OptikosSlice, ctypes.POINTER(engine_ptr)]
    lib.optikos_engine_new.restype = ctypes.c_int32

    lib.optikos_engine_free.argtypes = [engine_ptr]
    lib.optikos_engine_free.restype = None

    lib.optikos_check_permissions.argtypes = [engine_ptr, buf_ptr]
    lib.optikos_check_permissions.restype = ctypes.c_int32

    lib.optikos_capture_snapshot.argtypes = [
        engine_ptr,
        OptikosSlice,
        OptikosSlice,
        ctypes.c_uint32,
        buf_ptr,
    ]
    lib.optikos_capture_snapshot.restype = ctypes.c_int32

    lib.optikos_capture_delta.argtypes = [
        engine_ptr,
        OptikosSlice,
        OptikosSlice,
        ctypes.c_uint32,
        buf_ptr,
    ]
    lib.optikos_capture_delta.restype = ctypes.c_int32

    lib.optikos_query_nodes.argtypes = [engine_ptr, OptikosSlice, OptikosSlice, buf_ptr]
    lib.optikos_query_nodes.restype = ctypes.c_int32

    lib.optikos_hit_test.argtypes = [engine_ptr, ctypes.c_int32, ctypes.c_int32, buf_ptr]
    lib.optikos_hit_test.restype = ctypes.c_int32

    lib.optikos_subscribe_events.argtypes = [
        engine_ptr,
        OptikosSlice,
        OptikosEventCallback,
        ctypes.c_void_p,
        ctypes.POINTER(sub_ptr),
    ]
    lib.optikos_subscribe_events.restype = ctypes.c_int32

    lib.optikos_unsubscribe_events.argtypes = [sub_ptr]
    lib.optikos_unsubscribe_events.restype = None

    lib.optikos_execute_action.argtypes = [engine_ptr, OptikosSlice, OptikosSlice, buf_ptr]
    lib.optikos_execute_action.restype = ctypes.c_int32

    lib.optikos_clear_cache.argtypes = [engine_ptr]
    lib.optikos_clear_cache.restype = ctypes.c_int32

    return lib


def make_slice(data: bytes | str | None) -> tuple[OptikosSlice, ctypes.Array[ctypes.c_char] | None]:
    """Build a borrowed `OptikosSlice` backed by a keep-alive ctypes buffer.

        Strings are encoded as UTF-8. Empty or `None` inputs return a null slice and
        `None` backing buffer.

        Args:
            data: Bytes, UTF-8 string, or `None` to expose to the C ABI.

        Returns:
            A `(slice, keep_alive_buffer)` tuple. Callers must keep the second element
            alive for the duration of the FFI call.
    """
    if not data:
        return OptikosSlice(ptr=None, len=0), None
    raw = data.encode("utf-8") if isinstance(data, str) else data
    buf = ctypes.create_string_buffer(raw, len(raw))
    ptr = ctypes.cast(buf, ctypes.POINTER(ctypes.c_uint8))
    return OptikosSlice(ptr=ptr, len=len(raw)), buf