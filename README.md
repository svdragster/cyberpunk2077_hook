# Cyberpunk 2077 Hook

A DX12 overlay hook for Cyberpunk 2077 using [hudhook](https://github.com/veeenu/hudhook) and imgui. Works via Proton/Wine on Linux.

![Screenshot_20260117_202614](https://github.com/user-attachments/assets/ceb24574-bad7-4fcf-9a6f-3a82667cff2b)


## How It Works

This DLL acts as a **DXGI proxy**. When placed in the game directory as `dxgi.dll`, Windows loads it instead of the system DXGI. The DLL:

1. Exports the required DXGI functions (`CreateDXGIFactory`, `CreateDXGIFactory1`, etc.)
2. Forwards those calls to the real `C:\Windows\System32\dxgi.dll`
3. Uses hudhook to intercept DX12's `Present()` and render an imgui overlay

## Build Requirements

- Rust toolchain (edition 2024)
- cargo-xwin: `cargo install cargo-xwin`
- Windows target: `rustup target add x86_64-pc-windows-msvc`

## Project Setup

Ensure `.cargo/config.toml` contains the following flags. This enables the static CRT (preventing dependency issues in Proton) and resolves linker symbol conflicts:

```toml
[target.x86_64-pc-windows-msvc]
rustflags = [
    "-C", "target-feature=+crt-static",
    "-C", "link-arg=/FORCE:MULTIPLE"
]
```

## Building

```bash
cargo xwin build --release --target x86_64-pc-windows-msvc
```

Output: `target/x86_64-pc-windows-msvc/release/cyberpunk2077_hook.dll`

## Installation

1. Copy `cyberpunk2077_hook.dll` to `Cyberpunk 2077/bin/x64/dxgi.dll`

2. Add Steam launch option:
   ```
   WINEDLLOVERRIDES="dxgi=n,b" %command% --launcher-skip -skipStartScreen
   ```

   `--launcher-skip` is required. Without it, the mod may inject into REDLauncher instead of the game, causing crashes or the DLL override not propagating to the game process.

3. Check `Cyberpunk 2077/bin/x64/cyberpunk2077_hook.log` for debug output

## Troubleshooting

**Game crashes on startup?**
Check `steam-1091500.log` for "Import not found" errors. This usually means `crt-static` is missing from `.cargo/config.toml`.

**Log file not appearing?**
Check both the game root folder (`Cyberpunk 2077/`) and `bin/x64/`. The working directory depends on how the game is launched.

**"builtin" in Proton logs?**
If you see `Loaded ... dxgi.dll : builtin`, the DLL override isn't working. Ensure your launch option includes `n` (native) before `b` (builtin), and verify you renamed the DLL to exactly `dxgi.dll`.

## Technical Notes

### Linker Symbol Conflict

The `windows` crate (used by hudhook) links against `dxgi.lib`, which contains import stubs for functions like `CreateDXGIFactory2`. When we also export functions with these names, the linker sees duplicate symbols.

**Solution 1 - `#[export_name]`**: Define internal functions with unique names (`shim_CreateDXGIFactory`) but export them with the real names. This avoids *some* conflicts.

**Solution 2 - `/FORCE:MULTIPLE`**: Required in `.cargo/config.toml` because `export_name` still creates symbols that collide with the import stubs. This flag tells the linker to allow duplicates and pick one.

⚠️ `/FORCE:MULTIPLE` is a sledgehammer. If you add dependencies that define common symbols (`malloc`, `memset`), the linker might silently pick the wrong one. Keep this in mind when debugging mysterious crashes.

### SendSyncHModule Wrapper

`HMODULE` is `*mut c_void` which isn't `Send`/`Sync` by default. The wrapper marks it safe for use in `OnceLock`. This is valid because Windows module handles are process-global—sharing them across threads is fine.

### Thread Spawn in DllMain

Complex initialization (logging, hudhook) happens in a spawned thread, not directly in `DllMain`. This avoids blocking the Windows Loader Lock, which has strict constraints on what operations are allowed.

### Rust 2024 Edition

Unsafe attributes require explicit `#[unsafe(...)]` syntax:
- `#[unsafe(no_mangle)]` instead of `#[no_mangle]`
- `#[unsafe(export_name = "...")]` instead of `#[export_name = "..."]`

Unsafe function bodies also require explicit `unsafe {}` blocks for operations like `transmute` and FFI calls.
