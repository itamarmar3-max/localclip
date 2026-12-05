//! Self-diagnostics: a symbolized call stack of another thread of this process,
//! captured by the watchdog when the UI thread stops responding. Uses dbghelp
//! (built into Windows) and LocalClip.pdb next to the exe for function names.

use std::sync::atomic::{AtomicU32, Ordering};

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Diagnostics::Debug::*;
use windows::Win32::System::SystemInformation::IMAGE_FILE_MACHINE_AMD64;
use windows::Win32::System::Threading::*;

/// Thread id of the UI thread (set at startup).
pub static MAIN_TID: AtomicU32 = AtomicU32::new(0);

unsafe extern "system" fn fta(h: HANDLE, a: u64) -> *mut core::ffi::c_void {
    unsafe { SymFunctionTableAccess64(h, a) }
}

unsafe extern "system" fn gmb(h: HANDLE, a: u64) -> u64 {
    unsafe { SymGetModuleBase64(h, a) }
}

/// Returns "module!function+0xoff < caller < ..." for the given thread (max 24 frames).
pub fn thread_stack(tid: u32) -> String {
    if tid == 0 || tid == unsafe { GetCurrentThreadId() } {
        return "n/a".into();
    }
    unsafe {
        let hproc = GetCurrentProcess();
        SymSetOptions(SYMOPT_UNDNAME | SYMOPT_DEFERRED_LOADS | SYMOPT_LOAD_LINES);
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_string_lossy().to_string()))
            .unwrap_or_default();
        let search = crate::util::WStr::new(&exe_dir);
        let _ = SymInitializeW(hproc, search.pcwstr(), true);
        let Ok(ht) = OpenThread(THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION, false, tid) else {
            return "cannot open thread".into();
        };
        SuspendThread(ht);
        let mut frames = Vec::new();
        let mut ctx: CONTEXT = std::mem::zeroed();
        ctx.ContextFlags = CONTEXT_FULL_AMD64;
        if GetThreadContext(ht, &mut ctx).is_ok() {
            let mut frame: STACKFRAME64 = std::mem::zeroed();
            frame.AddrPC.Offset = ctx.Rip;
            frame.AddrPC.Mode = AddrModeFlat;
            frame.AddrFrame.Offset = ctx.Rbp;
            frame.AddrFrame.Mode = AddrModeFlat;
            frame.AddrStack.Offset = ctx.Rsp;
            frame.AddrStack.Mode = AddrModeFlat;
            for _ in 0..24 {
                let ok = StackWalk64(
                    IMAGE_FILE_MACHINE_AMD64.0 as u32,
                    hproc,
                    ht,
                    &mut frame,
                    &mut ctx as *mut _ as *mut _,
                    None,
                    Some(fta),
                    Some(gmb),
                    None,
                )
                .as_bool();
                let pc = frame.AddrPC.Offset;
                if !ok || pc == 0 {
                    break;
                }
                frames.push(describe(hproc, pc));
            }
        }
        ResumeThread(ht);
        let _ = CloseHandle(ht);
        let _ = SymCleanup(hproc);
        if frames.is_empty() { "no frames".into() } else { frames.join(" < ") }
    }
}

unsafe fn describe(hproc: HANDLE, pc: u64) -> String {
    unsafe {
        let mut module = IMAGEHLP_MODULEW64 { SizeOfStruct: std::mem::size_of::<IMAGEHLP_MODULEW64>() as u32, ..Default::default() };
        let mname = if SymGetModuleInfoW64(hproc, pc, &mut module).is_ok() {
            String::from_utf16_lossy(&module.ModuleName).trim_end_matches('\0').to_string()
        } else {
            "?".into()
        };
        let mut buf = vec![0u8; std::mem::size_of::<SYMBOL_INFOW>() + 512 * 2];
        let sym = buf.as_mut_ptr() as *mut SYMBOL_INFOW;
        (*sym).SizeOfStruct = std::mem::size_of::<SYMBOL_INFOW>() as u32;
        (*sym).MaxNameLen = 512;
        let mut disp = 0u64;
        if SymFromAddrW(hproc, pc, Some(&mut disp), sym).is_ok() {
            let n = (*sym).NameLen as usize;
            let p = std::ptr::addr_of!((*sym).Name) as *const u16;
            format!("{mname}!{}+0x{disp:x}", String::from_utf16_lossy(std::slice::from_raw_parts(p, n)))
        } else {
            format!("{mname}+0x{:x}", pc.wrapping_sub(module.BaseOfImage))
        }
    }
}

pub fn set_main_thread() {
    MAIN_TID.store(unsafe { GetCurrentThreadId() }, Ordering::SeqCst);
}
