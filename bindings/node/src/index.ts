/**
 * Node.js/TypeScript MCP client bindings for the Optikos CLI (`optikos mcp`).
 *
 * Spawns the `optikos` binary over stdio and speaks newline-delimited JSON-RPC 2.0
 * to expose MCP lifecycle, tool discovery, and tool execution methods.
 */

import { spawn, type ChildProcessWithoutNullStreams } from "node:child_process";
import { existsSync } from "node:fs";
import path from "node:path";
import readline from "node:readline";
import { fileURLToPath } from "node:url";

/** Numeric output format code matching the Optikos C ABI (`0` = compact DSL, `1` = JSON, `2` = pretty JSON, `3` = binary). */
export type FormatCode = 0 | 1 | 2 | 3;

/** Configuration options for spawning the `optikos mcp` subprocess. */
export interface OptikosMcpOptions {
    /** Path to the `optikos` CLI binary. Defaults to `OPTIKOS_BIN` or `target/{release,debug}/optikos(.exe)`. */
    binaryPath?: string;
    /** Extra CLI arguments passed instead of `["mcp"]`. */
    args?: string[];
    /** Environment variables forwarded to the subprocess. */
    env?: NodeJS.ProcessEnv;
}

/** Minimal JSON-RPC 2.0 response envelope returned over stdout by `optikos mcp`. */
interface JsonRpcResponse {
    jsonrpc: "2.0";
    id: number;
    result?: unknown;
    error?: { code: number; message: string; data?: unknown };
}

/**
 * Locate the compiled `optikos` CLI binary on disk.
 *
 * Search order:
 * 1. `explicitPath` if provided.
 * 2. `OPTIKOS_BIN` environment variable if set.
 * 3. Workspace `target/release` and `target/debug` directories.
 *
 * @throws If an explicit/environment path does not exist or no binary is found.
 */
export function findOptikosBinary(explicitPath?: string): string {
    if (explicitPath) {
        if (existsSync(explicitPath)) return explicitPath;
        throw new Error(`Optikos binary not found at: ${explicitPath}`);
    }

    const envPath = process.env.OPTIKOS_BIN;
    if (envPath) {
        if (existsSync(envPath)) return envPath;
        throw new Error(`OPTIKOS_BIN does not point to a file: ${envPath}`);
    }

    const here = path.dirname(fileURLToPath(import.meta.url));
    const repoRoot = path.resolve(here, "..", "..", "..");
    const exe = process.platform === "win32" ? "optikos.exe" : "optikos";

    for (const profile of ["release", "debug"]) {
        const candidate = path.join(repoRoot, "target", profile, exe);
        if (existsSync(candidate)) return candidate;
    }

    throw new Error(
        "Could not locate the `optikos` binary. Build it with `cargo build -p optikos-cli` or set OPTIKOS_BIN."
    );
}

/**
 * Stdio JSON-RPC 2.0 client managing an `optikos mcp` child process.
 *
 * Correlates concurrent requests by monotonically increasing `id` and rejects all
 * in-flight promises if the subprocess exits unexpectedly.
 */
export class OptikosMcpClient {
    private proc: ChildProcessWithoutNullStreams;
    private rl: readline.Interface;
    private nextId = 1;
    private pending = new Map<
        number,
        { resolve: (value: unknown) => void; reject: (reason: Error) => void }
    >();

    /**
     * Spawn the `optikos` subprocess and attach the stdout line reader and exit handler.
     *
     * @param options - Optional binary path, CLI argument overrides, and environment variables.
     */
    constructor(options: OptikosMcpOptions = {}) {
        const bin = findOptikosBinary(options.binaryPath);
        const args = options.args ?? ["mcp"];

        this.proc = spawn(bin, args, {
            stdio: ["pipe", "pipe", "pipe"],
            env: { ...process.env, ...options.env },
        });

        this.rl = readline.createInterface({ input: this.proc.stdout });
        this.rl.on("line", (line) => this.handleLine(line));

        this.proc.on("exit", (code) => {
            const err = new Error(`optikos mcp exited with code ${code ?? "null"}`);
            for (const p of this.pending.values()) p.reject(err);
            this.pending.clear();
        });
    }

    /** Parse a single newline-delimited JSON-RPC response from stdout and settle its pending promise. */
    private handleLine(line: string): void {
        const trimmed = line.trim();
        if (!trimmed) return;
        let msg: JsonRpcResponse;
        try {
            msg = JSON.parse(trimmed) as JsonRpcResponse;
        } catch {
            return;
        }
        const entry = this.pending.get(msg.id);
        if (!entry) return;
        this.pending.delete(msg.id);
        if (msg.error) {
            entry.reject(new Error(`[${msg.error.code}] ${msg.error.message}`));
        } else {
            entry.resolve(msg.result);
        }
    }

    /**
     * Send a JSON-RPC 2.0 request over stdin and await the matching response.
     *
     * @param method - JSON-RPC method name.
     * @param params - Optional request parameter object.
     */
    async request(method: string, params: Record<string, unknown> = {}): Promise<unknown> {
        const id = this.nextId++;
        const payload = JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n";

        return new Promise((resolve, reject) => {
            this.pending.set(id, { resolve, reject });
            this.proc.stdin.write(payload, (err) => {
                if (err) {
                    this.pending.delete(id);
                    reject(err);
                }
            });
        });
    }

    /** Perform the MCP `initialize` handshake with the `optikos` server. */
    async initialize(): Promise<unknown> {
        return this.request("initialize", {
            protocolVersion: "2024-11-05",
            capabilities: {},
            clientInfo: { name: "@baremetalsystems/optikos", version: "0.1.0" },
        });
    }

    /** List available MCP tools exposed by the `optikos` server (`tools/list`). */
    async listTools(): Promise<unknown> {
        return this.request("tools/list");
    }

    /**
     * Invoke an MCP tool on the `optikos` server (`tools/call`).
     *
     * @param name - Registered tool name.
     * @param args - Optional tool argument object.
     */
    async callTool(name: string, args: Record<string, unknown> = {}): Promise<unknown> {
        return this.request("tools/call", { name, arguments: args });
    }

    /** Close the stdout readline interface and terminate the child process if still running. */
    close(): void {
        this.rl.close();
        if (!this.proc.killed) {
            this.proc.kill();
        }
    }
}