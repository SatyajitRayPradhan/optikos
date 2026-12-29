package com.baremetalsystems.optikos;

import java.lang.foreign.*;
import java.lang.invoke.MethodHandle;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;

/**
 * Java 22 Foreign Function & Memory (FFM) bindings for the native {@code optikos-ffi} C ABI.
 *
 * <p>Manages a confined native {@link Arena}, downcall {@link MethodHandle}s, and an opaque
 * native engine pointer. Always close instances via {@link #close()} or try-with-resources.
 */
public final class Optikos implements AutoCloseable {
    /** Expected C ABI version reported by {@code optikos_abi_version()}. */
    public static final int ABI_VERSION = 1;

    /** Output format codes accepted by snapshot and delta capture methods. */
    public static final int FORMAT_COMPACT_DSL = 0;
    public static final int FORMAT_JSON = 1;
    public static final int FORMAT_JSON_PRETTY = 2;
    public static final int FORMAT_BINARY = 3;

    /** Capability bitflags returned by {@code optikos_capabilities_flags()}. */
    public static final long CAP_PERCEPTION = 1L << 0;
    public static final long CAP_ACTUATION = 1L << 1;
    public static final long CAP_HIT_TEST = 1L << 2;
    public static final long CAP_EVENTS = 1L << 3;
    public static final long CAP_CONFIG_JSON = 1L << 4;
    public static final long CAP_BINARY_OPTK = 1L << 5;

    /** C ABI layout matching {@code OptikosSlice { const uint8_t* ptr; size_t len; }}. */
    private static final StructLayout SLICE_LAYOUT = MemoryLayout.structLayout(
        ValueLayout.ADDRESS.withName("ptr"),
        ValueLayout.JAVA_LONG.withName("len")
    );

    /** C ABI layout matching {@code OptikosBuffer { uint8_t* ptr; size_t len; size_t cap; uint32_t format; }}. */
    private static final StructLayout BUFFER_LAYOUT = MemoryLayout.structLayout(
        ValueLayout.ADDRESS.withName("ptr"),
        ValueLayout.JAVA_LONG.withName("len"),
        ValueLayout.JAVA_LONG.withName("cap"),
        ValueLayout.JAVA_INT.withName("format"),
        MemoryLayout.paddingLayout(4)
    );

    private final Arena arena;
    private final SymbolLookup lookup;
    private final Linker linker;

    private final MethodHandle fnVersion;
    private final MethodHandle fnAbiVersion;
    private final MethodHandle fnCapabilities;
    private final MethodHandle fnLastError;
    private final MethodHandle fnBufferFree;
    private final MethodHandle fnEngineNew;
    private final MethodHandle fnEngineFree;
    private final MethodHandle fnCheckPermissions;
    private final MethodHandle fnCaptureSnapshot;
    private final MethodHandle fnCaptureDelta;
    private final MethodHandle fnQueryNodes;
    private final MethodHandle fnHitTest;
    private final MethodHandle fnExecuteAction;
    private final MethodHandle fnClearCache;

    private MemorySegment enginePtr;

    /**
     * Creates an Optikos engine using default configuration and automatic shared-library discovery.
     */
    public Optikos() {
        this(null, null);
    }

    /**
     * Loads the native {@code optikos-ffi} shared library, verifies the ABI version,
     * and initializes a new engine instance.
     *
     * @param configJson      optional JSON configuration string, or {@code null} for defaults
     * @param explicitLibPath optional path to the shared library, or {@code null} to auto-locate
     * @throws OptikosException if the ABI version mismatches or native engine creation fails
     */
    public Optikos(String configJson, Path explicitLibPath) {
        this.arena = Arena.ofConfined();
        this.linker = Linker.nativeLinker();
        Path libPath = findLibrary(explicitLibPath);
        this.lookup = SymbolLookup.libraryLookup(libPath, arena);

        this.fnVersion = linker.downcallHandle(
            lookup.find("optikos_version").orElseThrow(),
            FunctionDescriptor.of(ValueLayout.ADDRESS)
        );
        this.fnAbiVersion = linker.downcallHandle(
            lookup.find("optikos_abi_version").orElseThrow(),
            FunctionDescriptor.of(ValueLayout.JAVA_INT)
        );
        this.fnCapabilities = linker.downcallHandle(
            lookup.find("optikos_capabilities_flags").orElseThrow(),
            FunctionDescriptor.of(ValueLayout.JAVA_LONG)
        );
        this.fnLastError = linker.downcallHandle(
            lookup.find("optikos_last_error").orElseThrow(),
            FunctionDescriptor.of(SLICE_LAYOUT)
        );
        this.fnBufferFree = linker.downcallHandle(
            lookup.find("optikos_buffer_free").orElseThrow(),
            FunctionDescriptor.ofVoid(ValueLayout.ADDRESS)
        );
        this.fnEngineNew = linker.downcallHandle(
            lookup.find("optikos_engine_new").orElseThrow(),
            FunctionDescriptor.of(ValueLayout.JAVA_INT, SLICE_LAYOUT, ValueLayout.ADDRESS)
        );
        this.fnEngineFree = linker.downcallHandle(
            lookup.find("optikos_engine_free").orElseThrow(),
            FunctionDescriptor.ofVoid(ValueLayout.ADDRESS)
        );
        this.fnCheckPermissions = linker.downcallHandle(
            lookup.find("optikos_check_permissions").orElseThrow(),
            FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS)
        );
        this.fnCaptureSnapshot = linker.downcallHandle(
            lookup.find("optikos_capture_snapshot").orElseThrow(),
            FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, SLICE_LAYOUT, SLICE_LAYOUT, ValueLayout.JAVA_INT, ValueLayout.ADDRESS)
        );
        this.fnCaptureDelta = linker.downcallHandle(
            lookup.find("optikos_capture_delta").orElseThrow(),
            FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, SLICE_LAYOUT, SLICE_LAYOUT, ValueLayout.JAVA_INT, ValueLayout.ADDRESS)
        );
        this.fnQueryNodes = linker.downcallHandle(
            lookup.find("optikos_query_nodes").orElseThrow(),
            FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, SLICE_LAYOUT, SLICE_LAYOUT, ValueLayout.ADDRESS)
        );
        this.fnHitTest = linker.downcallHandle(
            lookup.find("optikos_hit_test").orElseThrow(),
            FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.JAVA_INT, ValueLayout.JAVA_INT, ValueLayout.ADDRESS)
        );
        this.fnExecuteAction = linker.downcallHandle(
            lookup.find("optikos_execute_action").orElseThrow(),
            FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, SLICE_LAYOUT, SLICE_LAYOUT, ValueLayout.ADDRESS)
        );
        this.fnClearCache = linker.downcallHandle(
            lookup.find("optikos_clear_cache").orElseThrow(),
            FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS)
        );

        int abi = abiVersion();
        if (abi != ABI_VERSION) {
            throw new OptikosException(
                OptikosStatus.INTERNAL_ERROR,
                "ABI version mismatch: expected " + ABI_VERSION + ", got " + abi
            );
        }

        try (Arena callArena = Arena.ofConfined()) {
            MemorySegment cfgSlice = makeSlice(callArena, configJson);
            MemorySegment outPtr = callArena.allocate(ValueLayout.ADDRESS);
            int status = (int) fnEngineNew.invokeExact(cfgSlice, outPtr);
            checkStatus(status);
            this.enginePtr = outPtr.get(ValueLayout.ADDRESS, 0);
        } catch (OptikosException e) {
            close();
            throw e;
        } catch (Throwable t) {
            close();
            throw new RuntimeException("Failed to initialize Optikos engine", t);
        }
    }

    /**
     * Locates the compiled Optikos shared library from an explicit path,
     * {@code OPTIKOS_LIB_PATH}, or the workspace {@code target/{release,debug}} directories.
     */
    private static Path findLibrary(Path explicitPath) {
        if (explicitPath != null) {
            if (Files.isRegularFile(explicitPath)) return explicitPath;
            throw new IllegalArgumentException("Optikos library not found at: " + explicitPath);
        }
        String envPath = System.getenv("OPTIKOS_LIB_PATH");
        if (envPath != null && !envPath.isBlank()) {
            Path p = Path.of(envPath);
            if (Files.isRegularFile(p)) return p;
            throw new IllegalArgumentException("OPTIKOS_LIB_PATH does not point to a file: " + p);
        }

        String os = System.getProperty("os.name", "").toLowerCase();
        String libName = os.contains("win") ? "optikos.dll" : os.contains("mac") ? "liboptikos.dylib" : "liboptikos.so";

        Path cwd = Path.of("").toAbsolutePath();
        List<Path> roots = List.of(cwd, cwd.resolve("../..").normalize());
        for (Path root : roots) {
            for (String profile : List.of("release", "debug")) {
                Path candidate = root.resolve("target").resolve(profile).resolve(libName);
                if (Files.isRegularFile(candidate)) return candidate;
            }
        }

        throw new IllegalStateException(
            "Could not locate " + libName + ". Build with `cargo build -p optikos-ffi` or set OPTIKOS_LIB_PATH."
        );
    }

    /** Allocates an {@code OptikosSlice} in {@code arena} backed by the UTF-8 bytes of {@code value}. */
    private static MemorySegment makeSlice(Arena arena, String value) {
        MemorySegment slice = arena.allocate(SLICE_LAYOUT);
        if (value == null || value.isEmpty()) {
            slice.set(ValueLayout.ADDRESS, 0, MemorySegment.NULL);
            slice.set(ValueLayout.JAVA_LONG, 8, 0L);
            return slice;
        }
        byte[] bytes = value.getBytes(StandardCharsets.UTF_8);
        MemorySegment data = arena.allocateFrom(ValueLayout.JAVA_BYTE, bytes);
        slice.set(ValueLayout.ADDRESS, 0, data);
        slice.set(ValueLayout.JAVA_LONG, 8, bytes.length);
        return slice;
    }

    /** Queries {@code optikos_last_error()} and throws {@link OptikosException} if {@code code != OK}. */
    private void checkStatus(int code) {
        if (code == OptikosStatus.OK.code()) return;
        String msg = "unknown error";
        try (Arena errArena = Arena.ofConfined()) {
            MemorySegment errSlice = (MemorySegment) fnLastError.invokeExact((SegmentAllocator) errArena);
            MemorySegment ptr = errSlice.get(ValueLayout.ADDRESS, 0);
            long len = errSlice.get(ValueLayout.JAVA_LONG, 8);
            if (!ptr.equals(MemorySegment.NULL) && len > 0) {
                byte[] bytes = ptr.reinterpret(len).toArray(ValueLayout.JAVA_BYTE);
                msg = new String(bytes, StandardCharsets.UTF_8);
            }
        } catch (Throwable ignored) {
        }
        throw new OptikosException(OptikosStatus.fromCode(code), msg);
    }

    /** Copies bytes out of a native {@code OptikosBuffer} and unconditionally frees it via Rust. */
    private byte[] readAndFree(MemorySegment buf) throws Throwable {
        try {
            MemorySegment ptr = buf.get(ValueLayout.ADDRESS, 0);
            long len = buf.get(ValueLayout.JAVA_LONG, 8);
            if (ptr.equals(MemorySegment.NULL) || len <= 0) {
                return new byte[0];
            }
            return ptr.reinterpret(len).toArray(ValueLayout.JAVA_BYTE);
        } finally {
            fnBufferFree.invokeExact(buf);
        }
    }

    /** Throws {@link OptikosException} if the underlying native engine handle has already been closed. */
    private void ensureOpen() {
        if (enginePtr == null || enginePtr.equals(MemorySegment.NULL)) {
            throw new OptikosException(OptikosStatus.INVALID_ARGUMENT, "Optikos engine is closed");
        }
    }

    /** Returns the version string reported by the native Optikos library. */
    public String version() {
        try {
            MemorySegment ptr = (MemorySegment) fnVersion.invokeExact();
            return ptr.reinterpret(64).getString(0, StandardCharsets.UTF_8);
        } catch (Throwable t) {
            throw new RuntimeException(t);
        }
    }

    /** Returns the C ABI version number reported by {@code optikos_abi_version()}. */
    public int abiVersion() {
        try {
            return (int) fnAbiVersion.invokeExact();
        } catch (Throwable t) {
            throw new RuntimeException(t);
        }
    }

    /** Returns the capability bitflags reported by {@code optikos_capabilities_flags()}. */
    public long capabilities() {
        try {
            return (long) fnCapabilities.invokeExact();
        } catch (Throwable t) {
            throw new RuntimeException(t);
        }
    }

    /** Queries platform accessibility and input permission status as a JSON string. */
    public String checkPermissions() {
        ensureOpen();
        try (Arena callArena = Arena.ofConfined()) {
            MemorySegment buf = callArena.allocate(BUFFER_LAYOUT);
            int status = (int) fnCheckPermissions.invokeExact(enginePtr, buf);
            checkStatus(status);
            return new String(readAndFree(buf), StandardCharsets.UTF_8);
        } catch (OptikosException e) {
            throw e;
        } catch (Throwable t) {
            throw new RuntimeException(t);
        }
    }

    /**
     * Captures a full UI snapshot and returns the raw payload bytes.
     *
     * @param scopeJson   optional scope JSON string, or {@code null}
     * @param optionsJson optional options JSON string, or {@code null}
     * @param formatCode  output format constant ({@code FORMAT_*})
     * @return raw serialized snapshot bytes
     */
    public byte[] captureSnapshotRaw(String scopeJson, String optionsJson, int formatCode) {
        ensureOpen();
        try (Arena callArena = Arena.ofConfined()) {
            MemorySegment buf = callArena.allocate(BUFFER_LAYOUT);
            int status = (int) fnCaptureSnapshot.invokeExact(
                enginePtr,
                makeSlice(callArena, scopeJson),
                makeSlice(callArena, optionsJson),
                formatCode,
                buf
            );
            checkStatus(status);
            return readAndFree(buf);
        } catch (OptikosException e) {
            throw e;
        } catch (Throwable t) {
            throw new RuntimeException(t);
        }
    }

    /**
     * Captures a full UI snapshot decoded as a UTF-8 string.
     *
     * @param scopeJson   optional scope JSON string, or {@code null}
     * @param optionsJson optional options JSON string, or {@code null}
     * @param formatCode  output format constant ({@code FORMAT_*})
     * @return UTF-8 serialized snapshot
     */
    public String captureSnapshot(String scopeJson, String optionsJson, int formatCode) {
        return new String(captureSnapshotRaw(scopeJson, optionsJson, formatCode), StandardCharsets.UTF_8);
    }

    /**
     * Captures an incremental UI delta relative to the prior capture as a UTF-8 string.
     *
     * @param scopeJson   optional scope JSON string, or {@code null}
     * @param optionsJson optional options JSON string, or {@code null}
     * @param formatCode  output format constant ({@code FORMAT_*})
     * @return UTF-8 serialized delta snapshot
     */
    public String captureDelta(String scopeJson, String optionsJson, int formatCode) {
        ensureOpen();
        try (Arena callArena = Arena.ofConfined()) {
            MemorySegment buf = callArena.allocate(BUFFER_LAYOUT);
            int status = (int) fnCaptureDelta.invokeExact(
                enginePtr,
                makeSlice(callArena, scopeJson),
                makeSlice(callArena, optionsJson),
                formatCode,
                buf
            );
            checkStatus(status);
            return new String(readAndFree(buf), StandardCharsets.UTF_8);
        } catch (OptikosException e) {
            throw e;
        } catch (Throwable t) {
            throw new RuntimeException(t);
        }
    }

    /**
     * Queries UI nodes matching {@code selector} within {@code scopeJson}.
     *
     * @param scopeJson optional scope JSON string, or {@code null}
     * @param selector  node selector query string
     * @return JSON string describing matching nodes
     */
    public String queryNodes(String scopeJson, String selector) {
        ensureOpen();
        try (Arena callArena = Arena.ofConfined()) {
            MemorySegment buf = callArena.allocate(BUFFER_LAYOUT);
            int status = (int) fnQueryNodes.invokeExact(
                enginePtr,
                makeSlice(callArena, scopeJson),
                makeSlice(callArena, selector),
                buf
            );
            checkStatus(status);
            return new String(readAndFree(buf), StandardCharsets.UTF_8);
        } catch (OptikosException e) {
            throw e;
        } catch (Throwable t) {
            throw new RuntimeException(t);
        }
    }

    /**
     * Performs a screen-space hit test at {@code (x, y)}.
     *
     * @param x horizontal screen coordinate
     * @param y vertical screen coordinate
     * @return JSON string describing the matched node, or {@code null} if none was hit
     */
    public String hitTest(int x, int y) {
        ensureOpen();
        try (Arena callArena = Arena.ofConfined()) {
            MemorySegment buf = callArena.allocate(BUFFER_LAYOUT);
            int status = (int) fnHitTest.invokeExact(enginePtr, x, y, buf);
            checkStatus(status);
            byte[] data = readAndFree(buf);
            return data.length == 0 ? null : new String(data, StandardCharsets.UTF_8);
        } catch (OptikosException e) {
            throw e;
        } catch (Throwable t) {
            throw new RuntimeException(t);
        }
    }

    /**
     * Executes a UI actuation command described by {@code actionJson}.
     *
     * @param actionJson  JSON action payload
     * @param optionsJson optional execution options JSON string, or {@code null}
     * @return JSON string containing the execution result
     */
    public String executeAction(String actionJson, String optionsJson) {
        ensureOpen();
        try (Arena callArena = Arena.ofConfined()) {
            MemorySegment buf = callArena.allocate(BUFFER_LAYOUT);
            int status = (int) fnExecuteAction.invokeExact(
                enginePtr,
                makeSlice(callArena, actionJson),
                makeSlice(callArena, optionsJson),
                buf
            );
            checkStatus(status);
            return new String(readAndFree(buf), StandardCharsets.UTF_8);
        } catch (OptikosException e) {
            throw e;
        } catch (Throwable t) {
            throw new RuntimeException(t);
        }
    }

    /** Clears the native engine's internal snapshot and element caches. */
    public void clearCache() {
        ensureOpen();
        try {
            int status = (int) fnClearCache.invokeExact(enginePtr);
            checkStatus(status);
        } catch (OptikosException e) {
            throw e;
        } catch (Throwable t) {
            throw new RuntimeException(t);
        }
    }

    /** Frees the native engine handle if still open and closes the confined FFM {@link Arena}. */
    @Override
    public void close() {
        if (enginePtr != null && !enginePtr.equals(MemorySegment.NULL)) {
            try {
                fnEngineFree.invokeExact(enginePtr);
            } catch (Throwable ignored) {
            }
            enginePtr = MemorySegment.NULL;
        }
        arena.close();
    }
}