"""High-level Python bindings for the Optikos cross-OS UI perception and actuation engine.

Wraps the low-level `ctypes` C ABI layer (`_ffi`) in idiomatic Python classes:
`Optikos` for engine lifecycle, snapshot/delta capture, querying, hit-testing,
action execution, and event subscriptions; `EventSubscription` as a context-managed
subscription handle; and `FormatCode` for snapshot output serialization formats.
"""

from __future__ import annotations

import ctypes
import json
import os
from enum import IntEnum
from typing import Any, Callable

from ._ffi import (
    OPTIKOS_ABI_VERSION,
    OPTIKOS_CAP_ACTUATION,
    OPTIKOS_CAP_BINARY_OPTK,
    OPTIKOS_CAP_CONFIG_JSON,
    OPTIKOS_CAP_EVENTS,
    OPTIKOS_CAP_HIT_TEST,
    OPTIKOS_CAP_PERCEPTION,
    OptikosBuffer,
    OptikosEngine,
    OptikosError,
    OptikosEventCallback,
    OptikosEventSubscription,
    OptikosStatus,
    load_library,
    make_slice,
)

__all__ = [
    "FormatCode",
    "Optikos",
    "OptikosError",
    "OptikosStatus",
    "EventSubscription",
    "OPTIKOS_ABI_VERSION",
    "OPTIKOS_CAP_PERCEPTION",
    "OPTIKOS_CAP_ACTUATION",
    "OPTIKOS_CAP_HIT_TEST",
    "OPTIKOS_CAP_EVENTS",
    "OPTIKOS_CAP_CONFIG_JSON",
    "OPTIKOS_CAP_BINARY_OPTK",
]


class FormatCode(IntEnum):
    """Output serialization format codes accepted by `capture_snapshot` and `capture_delta`."""

    COMPACT_DSL = 0
    JSON = 1
    JSON_PRETTY = 2
    BINARY = 3


class EventSubscription:
    """Context-managed handle for an active UI event subscription.

        Holds a strong reference to the underlying `ctypes` callback trampoline so it
        remains valid for the lifetime of the native worker thread.
    """

    def __init__(
        self,
        lib: ctypes.CDLL,
        sub_ptr: ctypes._Pointer,
        callback_ref: OptikosEventCallback,
    ) -> None:
        """Store the C library reference, native subscription pointer, and callback trampoline."""
        self._lib = lib
        self._sub = sub_ptr
        self._callback_ref = callback_ref  # Keep alive for C thread lifetime

    def close(self) -> None:
        """Unsubscribe from native events and release the subscription handle."""
        if self._sub:
            self._lib.optikos_unsubscribe_events(self._sub)
            self._sub = None

    def __enter__(self) -> EventSubscription:
        """Enter the context manager and return `self`."""
        return self

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        """Exit the context manager and close the subscription."""
        self.close()

    def __del__(self) -> None:
        """Best-effort cleanup to release the subscription handle on garbage collection."""
        try:
            self.close()
        except Exception:
            pass


class Optikos:
    """High-level client wrapping a native `OptikosEngine` instance via the C ABI.

        Supports deterministic cleanup via `close()` or use as a context manager (`with`).
    """

    def __init__(
        self,
        config: dict[str, Any] | None = None,
        lib_path: str | os.PathLike[str] | None = None,
    ) -> None:
        """Load the Optikos shared library, verify the ABI version, and create an engine.

                Args:
                    config: Optional configuration dictionary serialized as JSON for the engine.
                    lib_path: Optional explicit path to the compiled `optikos-ffi` shared library.

                Raises:
                    OptikosError: If the loaded library ABI version mismatches `OPTIKOS_ABI_VERSION`
                        or `optikos_engine_new` fails.
        """
        self._lib = load_library(lib_path)
        abi = self._lib.optikos_abi_version()
        if abi != OPTIKOS_ABI_VERSION:
            raise OptikosError(
                OptikosStatus.INTERNAL_ERROR,
                f"ABI version mismatch: expected {OPTIKOS_ABI_VERSION}, got {abi}",
            )

        cfg_slice, _cfg_keep = make_slice(json.dumps(config) if config is not None else None)
        engine_ptr = ctypes.POINTER(OptikosEngine)()
        status = self._lib.optikos_engine_new(cfg_slice, ctypes.byref(engine_ptr))
        self._check(status)
        self._engine = engine_ptr

    @property
    def version(self) -> str:
        """Return the version string reported by the native Optikos library."""
        raw = self._lib.optikos_version()
        return raw.decode("utf-8") if raw else ""

    @property
    def capabilities(self) -> int:
        """Return the capability bitflags reported by `optikos_capabilities_flags()`."""
        return int(self._lib.optikos_capabilities_flags())

    def _check(self, status: int) -> None:
        """Raise `OptikosError` with the thread-local error message if `status != OK`."""
        if status != OptikosStatus.OK:
            err_slice = self._lib.optikos_last_error()
            msg = err_slice.to_str() or "unknown error"
            raise OptikosError(status, msg)

    def _read_and_free(self, buf: OptikosBuffer) -> bytes:
        """Copy bytes out of an `OptikosBuffer` and unconditionally free it in Rust."""
        try:
            return buf.to_bytes()
        finally:
            self._lib.optikos_buffer_free(ctypes.byref(buf))

    def _ensure_open(self) -> Any:
        """Return the live engine pointer or raise `OptikosError` if already closed."""
        if not self._engine:
            raise OptikosError(OptikosStatus.INVALID_ARGUMENT, "Optikos engine is closed")
        return self._engine

    def check_permissions(self) -> dict[str, Any]:
        """Query platform accessibility/input permission status as a JSON dictionary."""
        engine = self._ensure_open()
        buf = OptikosBuffer()
        status = self._lib.optikos_check_permissions(engine, ctypes.byref(buf))
        self._check(status)
        return json.loads(self._read_and_free(buf).decode("utf-8"))

    def capture_snapshot(
        self,
        scope: dict[str, Any] | str | None = None,
        options: dict[str, Any] | None = None,
        format_code: FormatCode = FormatCode.COMPACT_DSL,
    ) -> str | bytes:
        """Capture a full UI snapshot for the given scope and options.

                Args:
                    scope: Optional target scope dictionary or pre-serialized JSON string.
                    options: Optional snapshot options dictionary serialized as JSON.
                    format_code: Desired output format (`FormatCode`).

                Returns:
                    Raw `bytes` when `format_code == FormatCode.BINARY`, otherwise a UTF-8 `str`.
        """
        engine = self._ensure_open()
        scope_str = json.dumps(scope) if isinstance(scope, dict) else scope
        opts_str = json.dumps(options) if options is not None else None
        s_slice, _s_keep = make_slice(scope_str)
        o_slice, _o_keep = make_slice(opts_str)
        buf = OptikosBuffer()
        status = self._lib.optikos_capture_snapshot(
            engine, s_slice, o_slice, int(format_code), ctypes.byref(buf)
        )
        self._check(status)
        raw = self._read_and_free(buf)
        return raw if format_code == FormatCode.BINARY else raw.decode("utf-8")

    def capture_delta(
        self,
        scope: dict[str, Any] | str | None = None,
        options: dict[str, Any] | None = None,
        format_code: FormatCode = FormatCode.COMPACT_DSL,
    ) -> str | bytes:
        """Capture an incremental UI delta snapshot relative to the prior capture.

                Args:
                    scope: Optional target scope dictionary or pre-serialized JSON string.
                    options: Optional snapshot options dictionary serialized as JSON.
                    format_code: Desired output format (`FormatCode`).

                Returns:
                    Raw `bytes` when `format_code == FormatCode.BINARY`, otherwise a UTF-8 `str`.
        """
        engine = self._ensure_open()
        scope_str = json.dumps(scope) if isinstance(scope, dict) else scope
        opts_str = json.dumps(options) if options is not None else None
        s_slice, _s_keep = make_slice(scope_str)
        o_slice, _o_keep = make_slice(opts_str)
        buf = OptikosBuffer()
        status = self._lib.optikos_capture_delta(
            engine, s_slice, o_slice, int(format_code), ctypes.byref(buf)
        )
        self._check(status)
        raw = self._read_and_free(buf)
        return raw if format_code == FormatCode.BINARY else raw.decode("utf-8")

    def query_nodes(
        self,
        selector: str,
        scope: dict[str, Any] | str | None = None,
    ) -> list[dict[str, Any]]:
        """Query nodes matching `selector` within `scope` and return them as a list of dicts."""
        engine = self._ensure_open()
        scope_str = json.dumps(scope) if isinstance(scope, dict) else scope
        s_slice, _s_keep = make_slice(scope_str)
        sel_slice, _sel_keep = make_slice(selector)
        buf = OptikosBuffer()
        status = self._lib.optikos_query_nodes(engine, s_slice, sel_slice, ctypes.byref(buf))
        self._check(status)
        return json.loads(self._read_and_free(buf).decode("utf-8"))

    def hit_test(self, x: int, y: int) -> dict[str, Any] | None:
        """Perform a screen-space hit test at `(x, y)` and return the matched node dict or `None`."""
        engine = self._ensure_open()
        buf = OptikosBuffer()
        status = self._lib.optikos_hit_test(engine, int(x), int(y), ctypes.byref(buf))
        self._check(status)
        raw = self._read_and_free(buf)
        if not raw:
            return None
        return json.loads(raw.decode("utf-8"))

    def execute_action(
        self,
        action: dict[str, Any],
        options: dict[str, Any] | None = None,
    ) -> dict[str, Any]:
        """Execute a UI actuation command described by `action` and return the result dict.

                Args:
                    action: Action payload dictionary serialized as JSON.
                    options: Optional execution options dictionary serialized as JSON.
        """
        engine = self._ensure_open()
        a_slice, _a_keep = make_slice(json.dumps(action))
        o_slice, _o_keep = make_slice(json.dumps(options) if options is not None else None)
        buf = OptikosBuffer()
        status = self._lib.optikos_execute_action(engine, a_slice, o_slice, ctypes.byref(buf))
        self._check(status)
        return json.loads(self._read_and_free(buf).decode("utf-8"))

    def subscribe_events(
        self,
        callback: Callable[[dict[str, Any]], None],
        event_filter: dict[str, Any] | None = None,
    ) -> EventSubscription:
        """Subscribe to native UI events matching an optional filter dictionary.

                Args:
                    callback: Callable invoked with each decoded JSON event payload dict.
                    event_filter: Optional event filter dictionary serialized as JSON.

                Returns:
                    An `EventSubscription` that keeps the callback trampoline alive until closed.
        """
        engine = self._ensure_open()
        f_slice, _f_keep = make_slice(
            json.dumps(event_filter) if event_filter is not None else None
        )

        @OptikosEventCallback
        def _trampoline(_ctx: int, ev_slice: Any) -> None:
            payload = json.loads(ev_slice.to_str())
            callback(payload)

        sub_ptr = ctypes.POINTER(OptikosEventSubscription)()
        status = self._lib.optikos_subscribe_events(
            engine, f_slice, _trampoline, None, ctypes.byref(sub_ptr)
        )
        self._check(status)
        return EventSubscription(self._lib, sub_ptr, _trampoline)

    def clear_cache(self) -> None:
        """Clear the engine's internal snapshot and element caches."""
        engine = self._ensure_open()
        status = self._lib.optikos_clear_cache(engine)
        self._check(status)

    def close(self) -> None:
        """Release the native `OptikosEngine` handle if still open."""
        if self._engine:
            self._lib.optikos_engine_free(self._engine)
            self._engine = None

    def __enter__(self) -> Optikos:
        """Enter the context manager and return `self`."""
        return self

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        """Exit the context manager and close the engine."""
        self.close()

    def __del__(self) -> None:
        """Best-effort cleanup to release the native engine handle on garbage collection."""
        try:
            self.close()
        except Exception:
            pass