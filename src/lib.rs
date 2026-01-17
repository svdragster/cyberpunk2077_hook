//! DXGI proxy DLL for Cyberpunk 2077 overlay injection.
//!
//! This DLL masquerades as dxgi.dll. When the game loads, it calls our exported
//! DXGI functions, which we forward to the real system DLL while also hooking
//! DX12's Present() to render an imgui overlay.

use hudhook::hooks::dx12::ImguiDx12Hooks;
use hudhook::{Hudhook, ImguiRenderLoop};
use imgui::{Condition, Ui};
use log::{error, info};
use simplelog::{Config, LevelFilter, WriteLogger};
use std::fs::File;
use std::panic;
use std::sync::OnceLock;
use windows::core::{s, PCSTR};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryA};

const LOG_PATH: &str = "cyberpunk2077_hook.log";

// =============================================================================
// DXGI PROXY
//
// We must export the DXGI functions the game expects. Without these, the game
// crashes immediately because it can't create a DXGI factory.
//
// The tricky part: the `windows` crate links against dxgi.lib, which contains
// import stubs for these same functions. This causes linker symbol conflicts.
//
// Solution:
// 1. Use #[export_name] to give our functions unique internal names (shim_*)
//    while exporting them with the real names
// 2. Use /FORCE:MULTIPLE linker flag (in .cargo/config.toml) to allow the
//    duplicate symbols - our exports override the import stubs
// =============================================================================

/// Wrapper to make HMODULE Send+Sync for use in OnceLock.
///
/// HMODULE is *mut c_void which Rust conservatively marks as !Send/!Sync.
/// This is safe because Windows module handles are process-global indices,
/// not pointers to thread-local data. Sharing them across threads is fine.
struct SendSyncHModule(HMODULE);
unsafe impl Send for SendSyncHModule {}
unsafe impl Sync for SendSyncHModule {}

/// Lazily loads the real system dxgi.dll exactly once.
static REAL_DXGI: OnceLock<SendSyncHModule> = OnceLock::new();

fn get_real_dxgi() -> HMODULE {
    REAL_DXGI
        .get_or_init(|| unsafe {
            // Must use absolute path to avoid loading ourselves recursively
            let module = LoadLibraryA(s!("C:\\Windows\\System32\\dxgi.dll"))
                .expect("Failed to load system dxgi.dll");
            SendSyncHModule(module)
        })
        .0
}

/// Generates a proxy function that forwards calls to the real dxgi.dll.
///
/// The macro creates a function with an internal name (`$shim_name`) but exports
/// it with the real DXGI function name (`$real_name`). This avoids linker conflicts
/// with the windows crate's import stubs while still providing the exports the
/// game expects.
///
/// All DXGI factory functions have compatible calling conventions (they return
/// HRESULT and take pointer arguments), so we use a generic 5-argument signature
/// and transmute to the correct function pointer type at runtime.
macro_rules! proxy_dxgi {
    ($real_name:literal, $shim_name:ident) => {
        #[unsafe(export_name = $real_name)]
        pub unsafe extern "system" fn $shim_name(
            a: *mut std::ffi::c_void,
            b: *mut std::ffi::c_void,
            c: *mut std::ffi::c_void,
            d: *mut std::ffi::c_void,
            e: *mut std::ffi::c_void,
        ) -> u32 {
            unsafe {
                let module = get_real_dxgi();
                // concat! produces a static string, so as_ptr() is valid for 'static
                let name = concat!($real_name, "\0");
                let name_pcstr = PCSTR::from_raw(name.as_ptr());

                let proc = GetProcAddress(module, name_pcstr)
                    .expect(concat!("Failed to find ", $real_name));

                let original_fn: unsafe extern "system" fn(
                    *mut std::ffi::c_void,
                    *mut std::ffi::c_void,
                    *mut std::ffi::c_void,
                    *mut std::ffi::c_void,
                    *mut std::ffi::c_void,
                ) -> u32 = std::mem::transmute(proc);

                original_fn(a, b, c, d, e)
            }
        }
    };
}

// Required DXGI exports for Cyberpunk 2077
proxy_dxgi!("CreateDXGIFactory", shim_CreateDXGIFactory);
proxy_dxgi!("CreateDXGIFactory1", shim_CreateDXGIFactory1);
proxy_dxgi!("CreateDXGIFactory2", shim_CreateDXGIFactory2);
proxy_dxgi!("DXGIDeclareAdapterRemovalSupport", shim_DXGIDeclareAdapterRemovalSupport);
proxy_dxgi!("DXGIGetDebugInterface1", shim_DXGIGetDebugInterface1);

// =============================================================================
// MOD LOGIC
// =============================================================================

fn init_logging() -> Result<(), Box<dyn std::error::Error>> {
    let file = File::create(LOG_PATH)?;
    WriteLogger::init(LevelFilter::Trace, Config::default(), file)?;
    Ok(())
}

/// Installs a panic hook that logs panics to the log file.
/// Without this, panics would be silent in a DLL context.
fn init_panic_hook() {
    panic::set_hook(Box::new(|info| {
        let payload = info
            .payload()
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| info.payload().downcast_ref::<String>().map(|s| s.as_str()))
            .unwrap_or("unknown panic");

        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown location".to_string());

        error!("PANIC at {}: {}", location, payload);
    }));
}

pub struct CyberpunkRenderLoop {
    frame_count: u64,
}

impl CyberpunkRenderLoop {
    fn new() -> Self {
        info!("CyberpunkRenderLoop created");
        Self { frame_count: 0 }
    }
}

impl ImguiRenderLoop for CyberpunkRenderLoop {
    fn render(&mut self, ui: &mut Ui) {
        self.frame_count += 1;
        if self.frame_count == 1 {
            info!("First frame rendered");
        }

        ui.window("Rust DX12 Hook")
            .size([300.0, 100.0], Condition::FirstUseEver)
            .build(|| {
                ui.text("Hello Night City!");
                ui.text("Injected via DXGI proxy");
                ui.text(format!("Frame: {}", self.frame_count));
            });
    }
}

/// DLL entry point.
///
/// We spawn a thread for initialization because DllMain runs inside the Windows
/// Loader Lock, which forbids many operations (creating threads, loading DLLs,
/// synchronization primitives). By spawning a thread, we escape the loader lock
/// and can safely initialize logging and hudhook.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllMain(
    _hmodule: usize,
    reason: u32,
    _reserved: *mut std::ffi::c_void,
) -> i32 {
    match reason {
        1 => {
            // DLL_PROCESS_ATTACH
            std::thread::spawn(|| {
                if let Err(e) = init_logging() {
                    eprintln!("Failed to init logging: {:?}", e);
                }
                init_panic_hook();

                info!("DLL attached via DXGI proxy, initializing hook...");

                // hudhook manages hook lifetime internally via global state,
                // so we don't need to store the result
                match Hudhook::builder()
                    .with::<ImguiDx12Hooks>(CyberpunkRenderLoop::new())
                    .build()
                    .apply()
                {
                    Ok(()) => info!("Hook applied successfully"),
                    Err(e) => error!("Hook failed: {:?}", e),
                }
            });
        }
        0 => {
            // DLL_PROCESS_DETACH
            info!("DLL detaching");
        }
        _ => {}
    }
    1
}
