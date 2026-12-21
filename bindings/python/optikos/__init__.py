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
    COMPACT_DSL = 0
    JSON = 1
    JSON_PRETTY = 2
    BINARY = 3


class EventSubscription:
    def __init__(
        self,
        lib: ctypes.CDLL,
        sub_ptr: ctypes._Pointer,
        callback_ref: OptikosEventCallback,
    ) -> None:
        self._lib = lib
        self._sub = sub_ptr
        self._callback_ref = callback_ref  # Keep alive for C thread lifetime

    def close(self) -> None:
        if self._sub:
            self._lib.optikos_unsubscribe_events(self._sub)
            self._sub = None

    def __enter__(self) -> EventSubscription:
        return self

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        self.close()

    def __del__(self) -> None:
        try:
            self.close()
        except Exception:
            pass


class Optikos:
    def __init__(
        self,
        config: dict[str, Any] | None = None,
        lib_path: str | os.PathLike[str] | None = None,
    ) -> None:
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
        raw = self._lib.optikos_version()
        return raw.decode("utf-8") if raw else ""

    @property
    def capabilities(self) -> int:
        return int(self._lib.optikos_capabilities_flags())

    def _check(self, status: int) -> None:
        if status != OptikosStatus.OK:
            err_slice = self._lib.optikos_last_error()
            msg = err_slice.to_str() or "unknown error"
            raise OptikosError(status, msg)

    def _read_and_free(self, buf: OptikosBuffer) -> bytes:
        try:
            return buf.to_bytes()
        finally:
            self._lib.optikos_buffer_free(ctypes.byref(buf))

    def _ensure_open(self) -> Any:
        if not self._engine:
            raise OptikosError(OptikosStatus.INVALID_ARGUMENT, "Optikos engine is closed")
        return self._engine

    def check_permissions(self) -> dict[str, Any]:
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
        engine = self._ensure_open()
        scope_str = json.dumps(scope) if isinstance(scope, dict) else scope
        s_slice, _s_keep = make_slice(scope_str)
        sel_slice, _sel_keep = make_slice(selector)
        buf = OptikosBuffer()
        status = self._lib.optikos_query_nodes(engine, s_slice, sel_slice, ctypes.byref(buf))
        self._check(status)
        return json.loads(self._read_and_free(buf).decode("utf-8"))

    def hit_test(self, x: int, y: int) -> dict[str, Any] | None:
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
        engine = self._ensure_open()
        status = self._lib.optikos_clear_cache(engine)
        self._check(status)

    def close(self) -> None:
        if self._engine:
            self._lib.optikos_engine_free(self._engine)
            self._engine = None

    def __enter__(self) -> Optikos:
        return self

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        self.close()

    def __del__(self) -> None:
        try:
            self.close()
        except Exception:
            pass