# Security Policy

## Scope of Security Concerns

NVIctory executes user-supplied native x64 binaries in-process alongside a Rust HLE and Direct3D 12 translation layer. Security reports are relevant for:

- Memory corruption, out-of-bounds writes, or arbitrary host file access caused by malformed PE images, shader containers, or configuration files parsed by NVIctory tools (`inspect`, `translate`, `shader-info`, `selftest`, `launcher`).
- Path traversal or unintended writes outside configured `cache_dir` and `data_dir` boundaries.
- Information leakage in exported bug reports (such as local usernames, drive paths, or environment secrets not stripped by the sanitizer).
- Supply-chain or dependency vulnerabilities in `Cargo.lock`.

> [!NOTE]
> By design, `victory run --execute` runs native machine code from the user-supplied executable in the host process address space. It is a compatibility layer, not a security sandbox for untrusted binaries.

## Supported Versions

Security and stability fixes are applied directly to the `main` branch.

| Branch / Release | Status |
|---|---|
| `main` | Actively maintained |
| Older commits | Unsupported; update to `main` before reporting |

## Reporting a Vulnerability

If you discover a security issue in NVIctory's parser, shader translator, launcher, or file handling:

1. Do not open a public issue with an active exploit payload.
2. Use GitHub Private Vulnerability Reporting (Security tab -> Report a vulnerability) on the repository.
3. Include a minimal reproduction case, the commit hash (`git rev-parse --short HEAD`), and the sanitized log output.

> [!IMPORTANT]
> Never attach proprietary game binaries, shader archives, or memory dumps to a security report. Reproductions must use synthetic inputs or sanitized logs only.

## Legal and Asset Boundary

NVIctory contains no copyrighted game files, decryption keys, or proprietary assets. Any report or submission containing prohibited materials will be rejected and removed in accordance with [docs/asset-policy.md](docs/asset-policy.md).
