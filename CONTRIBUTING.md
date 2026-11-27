# Contributing to NVIctory

NVIctory is an open-source Windows x64 and Direct3D 12 compatibility layer licensed under GPL-3.0-or-later. Contributions that improve Wave32 shader lowering correctness, D3D12 runtime throughput, memory remapping stability, diagnostic tooling, or documentation are welcome.

> [!IMPORTANT]
> Never commit game binaries, shaders, textures, audio, save files, encryption keys, crash dumps, or paths pointing to local user directories. Every pull request must pass `cargo xtask policy` before review.

## Scope and Clean-Room Rules

NVIctory implements Xbox Series platform interfaces, D3D12.X command translation, and RDNA2-to-DXIL shader lowering using clean-room engineering and public documentation.

| Allowed | Prohibited |
|---|---|
| Clean-room Rust implementations of console APIs and D3D12 translation | Proprietary title assets, extracted shaders, or decompiled title code |
| Synthetic unit tests and GPU hardware oracles (such as Wave32 warp tests) | Captured frame buffers, raw title shader blobs, or memory dumps |
| Sanitized performance summaries, frame timings, and hardware telemetry | Hardcoded local drive paths, usernames, or private machine directories |
| GPL-3.0-compatible patches with clear attribution | Unattributed third-party code or GPL-incompatible binary blobs |

See [docs/asset-policy.md](docs/asset-policy.md) for the exact automated rules enforced by `xtask`.

## Development Environment

Requirements for building and verifying changes locally:

- Windows 11 x64 (or Windows 10 x64 with D3D12 Agility SDK supporting Shader Model 6.6)
- Rust toolchain pinned in `rust-toolchain.toml` (`x86_64-pc-windows-msvc`)
- Visual Studio Build Tools with Desktop development with C++ and the Windows SDK
- An NVIDIA GeForce RTX GPU (Turing, Ampere, Ada Lovelace, or Blackwell) for live hardware shader tests and runtime verification
- Python 3.11 or newer for `scripts/shader_audit.py` and `scripts/verify_render.py`

Create a git-ignored `victory.toml` from `victory.example.toml` pointing outside the repository before running live title benchmarks.

## Mandatory Verification Gates

Every change must pass the static, unit, and policy checks before opening a pull request. Performance or shader changes must also include before/after evidence.

| Gate | Command | Required Outcome |
|---|---|---|
| Asset policy | `cargo xtask policy` | Zero violations across all tracked files |
| Workspace lint | `cargo clippy --workspace --all-targets -- -D warnings` | Zero warnings |
| Diagnostics lint | `cargo clippy --workspace --all-targets --features diagnostics -- -D warnings` | Zero warnings |
| Unit tests | `cargo test --workspace --locked -- --test-threads=1` | All tests passing |
| Wave32 GPU oracle | `cargo test -p victory-shader --lib --locked emit::wave64_tests` | All hardware warp tests passing (`64/64` lanes) |
| Release build | `cargo build --profile perf --locked -p victory` | Clean link with `-C target-cpu=x86-64-v3` |

> [!TIP]
> For visual or performance changes, run `scripts/ab_compare.ps1` with a warm pipeline cache to generate an objective metric delta table and side-by-side screenshot slider before submitting.

## Code Standards

- **Unsafe code:** Keep `unsafe` blocks narrow and document every invariant with a `// SAFETY:` comment. The workspace denies `unsafe_op_in_unsafe_fn` and `unused_must_use`.
- **File size limits:** `xtask` enforces a 512 KiB maximum size per tracked source file. Extract new test suites or subsystems into dedicated modules rather than growing monolithic files.
- **Shader lowering:** Any modification to `crates/victory-shader/src/emit/lower.rs` must be accompanied by a focused unit test or hardware D3D12 compute oracle test verifying Wave32 execution semantics.
- **No external runtime dependencies:** Keep the native Win32 launcher (`apps/victory/src/launcher.rs`) and CLI free of heavy GUI frameworks or external runtime downloads.
- **Platform naming:** User-facing windows, logs, adapter descriptions, and CLI help text must use the NVIctory brand consistently while preserving internal `victory-*` crate names and `VICTORY_*` environment variables for compatibility.

## Commit and Pull Request Guidelines

Use clear, atomic commits following Conventional Commits format:

- `fix(shader): ...` for Wave32 lowering, DXIL validation, or rendering correctness fixes
- `perf(gpu): ...` or `perf(hle): ...` for measured throughput and latency improvements
- `feat(cli): ...`, `feat(launcher): ...`, or `feat(scripts): ...` for user-facing tools
- `test(shader): ...` or `test(gpu): ...` for unit tests and hardware oracles
- `docs: ...` for documentation updates

Pull request descriptions should state:

1. The root cause or bottleneck addressed.
2. Verification commands executed and their exact results.
3. For performance changes: hardware specification, resolution, warm-cache status, and before/after steady-state frame time metrics.

## Licensing and Attribution

By contributing to NVIctory, you agree that your contributions will be licensed under the GNU General Public License v3.0 or later ([LICENSE](LICENSE)). When porting or adapting fixes from other GPL-3.0 repositories, preserve original attribution in commit messages and source comments.
