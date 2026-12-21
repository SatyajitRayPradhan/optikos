import { spawn, type ChildProcessWithoutNullStreams } from "node:child_process";
import { existsSync } from "node:fs";
import path from "node:path";
import readline from "node:readline";
import { fileURLToPath } from "node:url";

export type FormatCode = 0 | 1 | 2 | 3;

export interface OptikosMcpOptions {
    /** Path to the `optikos` CLI binary. Defaults to `OPTIKOS_BIN` or `target/{release,debug}/optikos(.exe)`. */
    binaryPath?: string;
    /** Extra CLI arguments passed instead of `["mcp"]`. */
    args?: string[];
    /** Environment variables forwarded to the subprocess. */
    env?: NodeJS.ProcessEnv;
}

interface JsonRpcResponse {
    jsonrpc: "2.0";
    id: number;
    result?: unknown;
    error?: { code: number; message: string; data?: unknown };
}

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

export class OptikosMcpClient {
    private proc: ChildProcessWithoutNullStreams;
    private rl: readline.Interface;
    private nextId = 1;
    private pending = new Map<
        number,
        { resolve: (value: unknown) => void; reject: (reason: Error) => void }
    >();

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

    async initialize(): Promise<unknown> {
        return this.request("initialize", {
            protocolVersion: "2024-11-05",
            capabilities: {},
            clientInfo: { name: "@baremetalsystems/optikos", version: "0.1.0" },
        });
    }

    async listTools(): Promise<unknown> {
        return this.request("tools/list");
    }

    async callTool(name: string, args: Record<string, unknown> = {}): Promise<unknown> {
        return this.request("tools/call", { name, arguments: args });
    }

    close(): void {
        this.rl.close();
        if (!this.proc.killed) {
            this.proc.kill();
        }
    }
}