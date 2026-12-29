# Golden Test Fixtures

This directory contains static fixture files used to verify `optikos`'s tree pruning, deterministic `@ref_id` numbering, `stable_hash` assignment, and snapshot serialization (both DSL and JSON formats).

> **Do not add comments to the fixture files themselves.** `expected_pruned.dsl` is compared verbatim against formatter output, and the `.json` files must remain strict JSON for deserialization and diff checks.

## Files

| File | Role | Description |
|---|---|---|
| `raw_dialog.json` | Input | Unpruned UI tree representing a "Sign In" dialog. All nodes start with `ref_id = 0` and `stable_hash = 0`. Contains one redundant unnamed `Group` wrapper (no name, no bounds, empty capabilities) expected to be dropped during pruning. |
| `expected_pruned.dsl` | Expected output | Golden compact DSL output produced from `raw_dialog.json` after pruning, numbering (`@1`–`@5`), and hashing. |
| `expected_pruned.json` | Expected output | Golden structured JSON snapshot corresponding to `expected_pruned.dsl` (`snapshot_id = 1`, `os = "golden"`, `scope = "ActiveWindow"`). |

## Fixture Tree Structure

### Input (`raw_dialog.json`)

- `Window` `"Sign In"` — `(100, 100, 480x320)`, `scale_factor = 1.0`, `center = (340, 260)`
  - `Group` *(unnamed, no bounds, no capabilities — pruned)*
    - `Group` `"Credentials"` — `(120, 140, 440x180)`, `center = (340, 230)`
      - `TextField` `"Username"` — `capabilities = "EDITABLE"`, `value.Text = { text: "anon_user", caret_offset: 9 }`, `(140, 160, 400x32)`, `center = (340, 176)`
      - `Button` `"Cancel"` — `(230, 260, 100x36)`, `center = (280, 278)`
      - `Button` `"Continue"` — `(340, 260, 100x36)`, `center = (390, 278)`

### Expected Output (`expected_pruned.dsl` & `expected_pruned.json`)

After pruning (`pruned_nodes_dropped = 1`, `total_nodes_emitted = 5`), the unnamed wrapper is removed and nodes are assigned sequential `@ref_id` values and deterministic 64-bit hashes:

| `ref_id` | Role | Name | Capabilities | Bounds `(x, y, w, h)` | `stable_hash` (hex / dec) |
|---:|---|---|---|---|---|
| `@1` | `Window` | `Sign In` | *(none)* | `(100, 100, 480, 320)` | `#440d277916ba5f53` / `4903618970302177107` |
| `@2` | `Group` | `Credentials` | *(none)* | `(120, 140, 440, 180)` | `#ad066747275a8654` / `12467766173722379860` |
| `@3` | `TextField` | `Username` | `EDITABLE` | `(140, 160, 400, 32)` | `#14a58b1cbfdc8e53` / `1487748207510064723` |
| `@4` | `Button` | `Cancel` | *(none)* | `(230, 260, 100, 36)` | `#18cb475229f17b84` / `1786600095399115652` |
| `@5` | `Button` | `Continue` | *(none)* | `(340, 260, 100, 36)` | `#2525bfdb8adafeb8` / `2676756503189978808` |

## Snapshot Metadata & Stats (`expected_pruned.json`)

- **Metadata:** `snapshot_id = 1`, `timestamp_ms = 0`, `os = "golden"`, `scope = "ActiveWindow"`
- **Stats:** `raw_nodes_visited = 0`, `pruned_nodes_dropped = 1`, `total_nodes_emitted = 5`, `capture_duration_ms = 0`, `truncated_by_depth_or_budget = false`