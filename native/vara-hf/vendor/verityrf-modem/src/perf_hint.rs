//! Performance hints for the receive threads. On Android the threads that hear and decode are
//! put in one hint session of the platform's performance hint API (Android 13 and later): each
//! stretch of the hearing's work between two input waits is reported against [`TARGET`], and
//! the start of a frame's decodes is announced as a workload increase (where the platform has
//! it), so the system runs those threads on its faster cores at higher clocks while there is
//! work and lets them slow down while there is none. Without the hints a phone with its screen
//! off runs them on its slowest cores at low clocks and the hearing falls behind its input.
//! The same threads are kept off the slowest cores where the cores differ in capacity
//! (`cpu_capacity`), as on phones whose small cores have a fraction of the others' speed.
//! Elsewhere every call does nothing.

use std::time::Duration;

/// The work a stretch of the hearing (between two input waits, one 10 ms input block apart
/// while it keeps up) is aimed to take at the most: half a block.
pub const TARGET: Duration = Duration::from_millis(5);

/// Least time between two workload increase notes.
pub const INCREASE_GAP: Duration = Duration::from_millis(200);

/// Put the calling thread in the receive threads' hint session and on the faster cores (once
/// per thread).
pub fn register_thread() {
    imp::register_thread();
}

/// Report a stretch of the hearing's work that took `d`, from a thread of the session.
pub fn report_work(d: Duration) {
    imp::report_work(d);
}

/// A burst of decoding starts on the calling thread (put in the session) and the decode pool.
pub fn work_coming() {
    imp::work_coming();
}

/// Whether the hint session runs (false where the platform has none).
pub fn active() -> bool {
    imp::active()
}

#[cfg(not(target_os = "android"))]
mod imp {
    use std::time::Duration;

    pub fn register_thread() {}
    pub fn report_work(_d: Duration) {}
    pub fn work_coming() {}
    pub fn active() -> bool {
        false
    }
}

#[cfg(target_os = "android")]
mod imp {
    use super::{INCREASE_GAP, TARGET};
    use std::cell::Cell;
    use std::ffi::{c_char, c_void, CStr};
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    type GetManager = unsafe extern "C" fn() -> *mut c_void;
    type CreateSession = unsafe extern "C" fn(*mut c_void, *const i32, usize, i64) -> *mut c_void;
    type Report = unsafe extern "C" fn(*mut c_void, i64) -> i32;
    type SetThreads = unsafe extern "C" fn(*mut c_void, *const i32, usize) -> i32;
    type Close = unsafe extern "C" fn(*mut c_void);
    type Notify = unsafe extern "C" fn(*mut c_void, bool, bool, *const c_char) -> i32;

    /// The performance hint API's functions in libandroid.so.
    struct Api {
        manager: usize,
        create: CreateSession,
        report: Report,
        set_threads: Option<SetThreads>,
        close: Close,
        increase: Option<Notify>,
    }

    struct State {
        tids: Vec<i32>,
        /// The session (a pointer), 0 while none.
        session: usize,
        last_increase: Option<Instant>,
    }

    static STATE: Mutex<State> = Mutex::new(State { tids: Vec::new(), session: 0, last_increase: None });

    thread_local! {
        static IN: Cell<bool> = const { Cell::new(false) };
    }

    fn api() -> Option<&'static Api> {
        static API: OnceLock<Option<Api>> = OnceLock::new();
        API.get_or_init(|| unsafe {
            let lib = libc::dlopen(c"libandroid.so".as_ptr(), libc::RTLD_NOW);
            if lib.is_null() {
                return None;
            }
            let sym = |name: &CStr| {
                let p = libc::dlsym(lib, name.as_ptr());
                (!p.is_null()).then_some(p)
            };
            let get: GetManager = std::mem::transmute(sym(c"APerformanceHint_getManager")?);
            let create: CreateSession = std::mem::transmute(sym(c"APerformanceHint_createSession")?);
            let report: Report = std::mem::transmute(sym(c"APerformanceHint_reportActualWorkDuration")?);
            let close: Close = std::mem::transmute(sym(c"APerformanceHint_closeSession")?);
            let set_threads = sym(c"APerformanceHint_setThreads").map(|p| std::mem::transmute::<_, SetThreads>(p));
            let increase = sym(c"APerformanceHint_notifyWorkloadIncrease").map(|p| std::mem::transmute::<_, Notify>(p));
            let manager = get();
            if manager.is_null() {
                log::info!("performance hints: none on this device");
                return None;
            }
            Some(Api { manager: manager as usize, create, report, set_threads, close, increase })
        })
        .as_ref()
    }

    /// The CPUs other than the slowest kind, by `cpu_capacity`: None where all are alike, or
    /// fewer than two would be left.
    fn fast_cpus() -> Option<&'static [usize]> {
        static FAST: OnceLock<Option<Vec<usize>>> = OnceLock::new();
        FAST.get_or_init(|| {
            let mut caps = Vec::new();
            for i in 0..libc::CPU_SETSIZE as usize {
                let dir = format!("/sys/devices/system/cpu/cpu{i}");
                if !std::path::Path::new(&dir).exists() {
                    break;
                }
                let cap = std::fs::read_to_string(format!("{dir}/cpu_capacity")).ok()?.trim().parse::<u32>().ok()?;
                caps.push((i, cap));
            }
            let min = caps.iter().map(|c| c.1).min()?;
            let fast: Vec<usize> = caps.iter().filter(|c| c.1 > min).map(|c| c.0).collect();
            if fast.len() < 2 {
                return None;
            }
            log::info!("receive threads on CPUs {fast:?} (capacities {:?})", caps.iter().map(|c| c.1).collect::<Vec<_>>());
            Some(fast)
        })
        .as_deref()
    }

    /// Keep the calling thread on [`fast_cpus`] (within its cpuset, which the system narrows).
    fn pin_fast() {
        let Some(cpus) = fast_cpus() else { return };
        unsafe {
            let mut set: libc::cpu_set_t = std::mem::zeroed();
            for &c in cpus {
                libc::CPU_SET(c, &mut set);
            }
            if libc::sched_setaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &set) != 0 {
                log::warn!("receive thread affinity: {}", std::io::Error::last_os_error());
            }
        }
    }

    fn alive(tid: i32) -> bool {
        std::path::Path::new(&format!("/proc/self/task/{tid}")).exists()
    }

    /// Bring the session's threads to `st.tids` (those still running), creating it if none.
    fn update(a: &Api, st: &mut State) {
        st.tids.retain(|&t| alive(t));
        if st.tids.is_empty() {
            return;
        }
        if st.session != 0 {
            if let Some(set) = a.set_threads {
                if unsafe { set(st.session as *mut c_void, st.tids.as_ptr(), st.tids.len()) } == 0 {
                    return;
                }
            }
            unsafe { (a.close)(st.session as *mut c_void) };
            st.session = 0;
        }
        let s = unsafe {
            (a.create)(a.manager as *mut c_void, st.tids.as_ptr(), st.tids.len(), TARGET.as_nanos() as i64)
        };
        st.session = s as usize;
        if s.is_null() {
            log::warn!("performance hints: no session for {} threads", st.tids.len());
        } else {
            log::info!("performance hints: session for {} receive threads", st.tids.len());
        }
    }

    pub fn register_thread() {
        if IN.with(|c| c.replace(true)) {
            return;
        }
        pin_fast();
        let Some(a) = api() else { return };
        let tid = unsafe { libc::gettid() };
        let mut st = STATE.lock().unwrap();
        if !st.tids.contains(&tid) {
            st.tids.push(tid);
        }
        update(a, &mut st);
    }

    pub fn report_work(d: Duration) {
        register_thread();
        let Some(a) = api() else { return };
        let st = STATE.lock().unwrap();
        if st.session != 0 {
            let ns = (d.as_nanos() as i64).max(1);
            unsafe { (a.report)(st.session as *mut c_void, ns) };
        }
    }

    pub fn work_coming() {
        register_thread();
        let Some(a) = api() else { return };
        let Some(inc) = a.increase else { return };
        let mut st = STATE.lock().unwrap();
        let now = Instant::now();
        if st.session == 0 || st.last_increase.is_some_and(|t| now - t < INCREASE_GAP) {
            return;
        }
        st.last_increase = Some(now);
        unsafe { inc(st.session as *mut c_void, true, false, c"decode".as_ptr()) };
    }

    pub fn active() -> bool {
        STATE.lock().unwrap().session != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hints_do_nothing_off_android() {
        register_thread();
        work_coming();
        report_work(Duration::from_millis(5));
        assert_eq!(active(), cfg!(target_os = "android"));
    }
}
