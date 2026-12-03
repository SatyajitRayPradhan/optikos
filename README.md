# Optikos

**Optikos** is a deterministic, cross-platform UI perception and actuation engine built in pure Rust for AI agents.

Instead of relying on slow screenshots and vision-token guesswork, Optikos taps directly into native operating system accessibility trees to deliver sub-10ms, normalized UI snapshots and deterministic execution through a unified C-ABI, CLI, and MCP server.

## Architecture

* **`optikos-core`**: OS-agnostic normalized WAI-ARIA role schema, `u32` capability bitmasks, deterministic `stable_hash` generation, compact LLM token serializer, and JSON serializer.
* **`optikos-win`**: Native Windows UI Automation (COM `IUIAutomation`) perception and actuation driver.
* **`optikos-linux`**: Linux AT-SPI2 (D-Bus) driver.
* **`optikos-mac`**: macOS `AXUIElement` / `NSAccessibility` driver.
* **`optikos-ffi`**: C-ABI shared library (`optikos.dll`, `liboptikos.so`, `liboptikos.dylib`) with auto-generated `include/optikos.h` header via `cbindgen`.
* **`optikos-cli`**: Standalone CLI binary and stdio MCP server (`optikos mcp`).

## License

Licensed under the [Apache License, Version 2.0](LICENSE). See [NOTICE](NOTICE) and [CLA.md](CLA.md) for attribution and contribution terms.