# Security Policy

## Supported Versions

Security updates are provided for the latest `0.x` release line:

| Version | Supported          |
| ------- | ------------------ |
| 0.1.x   | :white_check_mark: |
| < 0.1.0 | :x:                |

## Reporting a Vulnerability

Please do **not** open a public GitHub issue for security vulnerabilities (especially issues involving FFI memory safety, OS accessibility permissions, or input parsing).

Instead, report vulnerabilities privately through GitHub's **Private Vulnerability Reporting** feature under the **Security** tab (`Security → Report a vulnerability`).

When submitting a report, please include:
- A clear description of the issue and potential impact
- Affected component (`optikos-core`, `optikos-ffi`, platform backend, or language binding) and version
- OS and environment details
- Steps to reproduce or a minimal proof of concept

You can typically expect an initial acknowledgment within a few days and status updates as the report is triaged and patched. Once a fix is released, credit will be given in the advisory if requested.
