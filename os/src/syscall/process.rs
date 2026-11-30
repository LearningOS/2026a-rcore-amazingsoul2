//! Process management syscalls
use crate::mm::{checked_user_byte, PTEFlags};
use crate::task::{
    change_program_brk, current_syscall_count, current_user_token, exit_current_and_run_next,
    suspend_current_and_run_next, with_current_memory,
};
use crate::{mm::copy_to_user, timer::get_time_us};

#[repr(C)]
#[derive(Debug)]
pub struct TimeVal {
    pub sec: usize,
    pub usec: usize,
}

/// task exits and submit an exit code
pub fn sys_exit(_exit_code: i32) -> ! {
    trace!("kernel: sys_exit");
    exit_current_and_run_next();
    panic!("Unreachable in sys_exit!");
}

/// current task gives up resources for other tasks
pub fn sys_yield() -> isize {
    trace!("kernel: sys_yield");
    suspend_current_and_run_next();
    0
}

/// YOUR JOB: get time with second and microsecond
/// HINT: You might reimplement it with virtual memory management.
/// HINT: What if [`TimeVal`] is splitted by two pages ?
pub fn sys_get_time(ts: *mut TimeVal, _tz: usize) -> isize {
    let time = get_time_us();
    let mut bytes = [0; core::mem::size_of::<TimeVal>()];
    let word = core::mem::size_of::<usize>();
    bytes[..word].copy_from_slice(&(time / 1_000_000).to_ne_bytes());
    bytes[word..].copy_from_slice(&(time % 1_000_000).to_ne_bytes());
    copy_to_user(current_user_token(), ts as usize, &bytes).map_or(-1, |_| 0)
}

/// TODO: Finish sys_trace to pass testcases
/// HINT: You might reimplement it with virtual memory management.
pub fn sys_trace(request: usize, id: usize, data: usize) -> isize {
    let access = match request {
        0 => PTEFlags::R,
        1 => PTEFlags::W,
        2 => return current_syscall_count(id) as isize,
        _ => return -1,
    };
    let Some(byte) = checked_user_byte(current_user_token(), id, access) else {
        return -1;
    };
    if request == 0 {
        unsafe { byte.read_volatile() as isize }
    } else {
        unsafe { byte.write_volatile(data as u8) };
        0
    }
}

// YOUR JOB: Implement mmap.
pub fn sys_mmap(start: usize, len: usize, prot: usize) -> isize {
    if with_current_memory(|memory| memory.map_anonymous(start, len, prot)) {
        0
    } else {
        -1
    }
}

// YOUR JOB: Implement munmap.
pub fn sys_munmap(start: usize, len: usize) -> isize {
    if with_current_memory(|memory| memory.unmap_anonymous(start, len)) {
        0
    } else {
        -1
    }
}
/// change data segment size
pub fn sys_sbrk(size: i32) -> isize {
    trace!("kernel: sys_sbrk");
    if let Some(old_brk) = change_program_brk(size) {
        old_brk as isize
    } else {
        -1
    }
}
