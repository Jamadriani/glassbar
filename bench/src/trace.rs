//! Minimal debugger: logs every SetWindowCompositionAttribute call the target makes.
use std::mem::{size_of, zeroed};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Diagnostics::Debug::*;
use windows_sys::Win32::System::LibraryLoader::*;
use windows_sys::Win32::System::Threading::*;

#[derive(Clone, Copy, Debug)]
pub struct Call {
    pub at: Instant,
    pub hwnd: usize,
    pub policy: [u32; 4],
}
pub type Log = Arc<Mutex<Vec<Call>>>;

#[repr(align(16))]
struct Ctx(CONTEXT);

unsafe fn poke(p: HANDLE, addr: usize, b: u8) {
    let mut n = 0;
    assert!(WriteProcessMemory(p, addr as _, &b as *const u8 as _, 1, &mut n) != 0);
    FlushInstructionCache(p, addr as _, 1);
}
unsafe fn peek<T>(p: HANDLE, addr: usize) -> T {
    let mut v: T = zeroed();
    let mut n = 0;
    ReadProcessMemory(p, addr as _, &mut v as *mut T as _, size_of::<T>(), &mut n);
    v
}

/// Must run on the thread that created the process with DEBUG_ONLY_THIS_PROCESS.
pub fn pump(pi: PROCESS_INFORMATION, log: Log) {
    unsafe {
        let addr = GetProcAddress(
            GetModuleHandleA(c"user32.dll".as_ptr() as _),
            c"SetWindowCompositionAttribute".as_ptr() as _,
        )
        .unwrap() as usize;
        let orig: u8 = *(addr as *const u8);
        let (mut armed, mut first) = (false, true);
        let mut ev: DEBUG_EVENT = zeroed();
        while WaitForDebugEvent(&mut ev, INFINITE) != 0 {
            let mut status = DBG_CONTINUE;
            match ev.dwDebugEventCode {
                EXCEPTION_DEBUG_EVENT => {
                    let rec = ev.u.Exception.ExceptionRecord;
                    let at = rec.ExceptionAddress as usize;
                    if rec.ExceptionCode == EXCEPTION_BREAKPOINT && armed && at == addr {
                        let now = Instant::now();
                        let th = OpenThread(THREAD_ALL_ACCESS, 0, ev.dwThreadId);
                        let mut c = Ctx(zeroed());
                        c.0.ContextFlags = 0x10_0003 | 0x10_0001;
                        GetThreadContext(th, &mut c.0);
                        let data: [u64; 3] = peek(pi.hProcess, c.0.Rdx as usize);
                        if data[0] as u32 == 19 {
                            log.lock().unwrap().push(Call {
                                at: now,
                                hwnd: c.0.Rcx as usize,
                                policy: peek(pi.hProcess, data[1] as usize),
                            });
                        }
                        c.0.Rip = addr as u64;
                        c.0.EFlags |= 0x100;
                        SetThreadContext(th, &c.0);
                        CloseHandle(th);
                        poke(pi.hProcess, addr, orig);
                    } else if rec.ExceptionCode == EXCEPTION_SINGLE_STEP {
                        poke(pi.hProcess, addr, 0xCC);
                    } else if rec.ExceptionCode == EXCEPTION_BREAKPOINT && first {
                        first = false; // loader breakpoint: user32 is mapped now
                        poke(pi.hProcess, addr, 0xCC);
                        armed = true;
                    } else {
                        status = DBG_EXCEPTION_NOT_HANDLED;
                    }
                }
                EXIT_PROCESS_DEBUG_EVENT => {
                    ContinueDebugEvent(ev.dwProcessId, ev.dwThreadId, status);
                    return;
                }
                CREATE_PROCESS_DEBUG_EVENT => {
                    CloseHandle(ev.u.CreateProcessInfo.hFile);
                }
                LOAD_DLL_DEBUG_EVENT => {
                    CloseHandle(ev.u.LoadDll.hFile);
                }
                _ => {}
            }
            ContinueDebugEvent(ev.dwProcessId, ev.dwThreadId, status);
        }
    }
}
