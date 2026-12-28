//! Background scheduling for app-owned worker threads.
pub trait ThreadPriority {
    fn background(&self) -> Result<(), String>;
}

pub struct SystemThreadPriority;

impl ThreadPriority for SystemThreadPriority {
    fn background(&self) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        let result = unsafe {
            libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_BACKGROUND, 0)
        };
        #[cfg(target_os = "linux")]
        let result = unsafe {
            libc::setpriority(
                libc::PRIO_PROCESS,
                libc::syscall(libc::SYS_gettid) as u32,
                19,
            )
        };
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let result = 0;
        if result == 0 {
            Ok(())
        } else {
            Err(format!("could not set background priority ({result})"))
        }
    }
}

/// Lifts another thread to normal priority until dropped, where a background thread can starve: on macOS, which gives
/// it almost no CPU while normal-priority work fills the cores. A Linux one keeps a share, and an unprivileged process
/// can't raise it again, so nothing is lifted there.
pub struct Lift<'a> {
    #[cfg(target_os = "macos")]
    token: *mut std::ffi::c_void,
    /// The thread's handle must outlive the start of the lift: it keeps the thread's id valid.
    _thread: std::marker::PhantomData<&'a std::thread::JoinHandle<()>>,
}

// The token names a kernel override, which any thread may end.
unsafe impl Send for Lift<'_> {}

#[cfg(target_os = "macos")]
extern "C" {
    fn pthread_override_qos_class_start_np(
        thread: libc::pthread_t,
        class: libc::qos_class_t,
        relative_priority: libc::c_int,
    ) -> *mut std::ffi::c_void;
    fn pthread_override_qos_class_end_np(token: *mut std::ffi::c_void) -> libc::c_int;
}

impl<'a> Lift<'a> {
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
    pub fn new(thread: &'a std::thread::JoinHandle<()>) -> Self {
        Self {
            #[cfg(target_os = "macos")]
            token: unsafe {
                use std::os::unix::thread::JoinHandleExt;
                pthread_override_qos_class_start_np(
                    thread.as_pthread_t() as libc::pthread_t,
                    libc::qos_class_t::QOS_CLASS_DEFAULT,
                    0,
                )
            },
            _thread: std::marker::PhantomData,
        }
    }
}

#[cfg(target_os = "macos")]
impl Drop for Lift<'_> {
    fn drop(&mut self) {
        // Null when the thread had already ended.
        if !self.token.is_null() {
            unsafe { pthread_override_qos_class_end_np(self.token) };
        }
    }
}
