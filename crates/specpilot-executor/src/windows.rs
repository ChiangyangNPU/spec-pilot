//! 在 Windows 上挂起创建主线程，加入启用关闭清理的 Job 后才恢复。
use std::{
    io,
    mem::size_of,
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    process::{Child, Command},
    ptr::null,
};
use windows_sys::Win32::{
    Foundation::INVALID_HANDLE_VALUE,
    System::{Diagnostics::ToolHelp::*, JobObjects::*, Threading::*},
};

/// 句柄由当前进程独占，关闭时内核清理未退出的后代。
pub(super) struct Job(OwnedHandle);
impl Job {
    /// 创建内核对象并登记挂起的子进程，失败时回收半初始化进程。
    ///
    /// # Errors
    /// 系统不允许嵌套、分配或恢复失败时返回错误，禁止无 Job 降级。
    pub(super) fn spawn(cmd: &mut Command) -> io::Result<(Self, Child)> {
        // SAFETY: 匿名对象没有可继承的安全属性，成功后立即转交 OwnedHandle。
        let handle = unsafe { CreateJobObjectW(null(), null()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: 唯一有效句柄，后续原始引用均短于 job 的生命周期。
        let job = Self(unsafe { OwnedHandle::from_raw_handle(handle) });
        let mut limit = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limit.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: 信息类型与缓冲区结构、长度一致，调用期间一直存活。
        if unsafe {
            SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                (&limit as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of_val(&limit) as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut child = cmd
            .creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW)
            .spawn()?;
        // SAFETY: 子进程仍处于挂起状态，两个所有者都在当前作用域内。
        let attached = unsafe { AssignProcessToJobObject(handle, child.as_raw_handle()) };
        let result = if attached == 0 {
            Err(io::Error::last_os_error())
        } else {
            resume(child.id())
        };
        if let Err(error) = result {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        Ok((job, child))
    }
    /// 终止整个 Job，包括主进程先行退出时遗留的子进程。
    ///
    /// # Errors
    /// 内核无法确认终止请求时返回系统错误。
    pub(super) fn terminate(&self) -> io::Result<()> {
        // SAFETY: 持有有效的独占句柄且具有终止权限。
        if unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// 只恢复新建挂起进程的初始线程。标准库稳定接口未直接暴露该句柄。
///
/// # Errors
/// 找不到初始线程或线程不属于目标时中止启动。
fn resume(pid: u32) -> io::Result<()> {
    // SAFETY: 快照只读，错误哨兵不可作为 OwnedHandle。
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: 该函数独占刚创建的快照。
    let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut entry = THREADENTRY32 {
        dwSize: size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    // SAFETY: 结构已初始化并指定容量，快照活到循环结束。
    let mut ok = unsafe { Thread32First(snapshot.as_raw_handle(), &mut entry) };
    while ok != 0 {
        if entry.th32OwnerProcessID == pid {
            // SAFETY: 请求仅限验证归属和恢复所需权限。
            let raw = unsafe {
                OpenThread(
                    THREAD_SUSPEND_RESUME | THREAD_QUERY_LIMITED_INFORMATION,
                    0,
                    entry.th32ThreadID,
                )
            };
            if raw.is_null() {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: 句柄非空且独占，恢复前再次核对线程归属。
            let thread = unsafe { OwnedHandle::from_raw_handle(raw) };
            if unsafe {
                GetProcessIdOfThread(thread.as_raw_handle()) == pid
                    && ResumeThread(thread.as_raw_handle()) == 1
            } {
                return Ok(());
            }
            return Err(io::Error::other("无法恢复受控进程"));
        }
        // SAFETY: 复用相同大小的输出缓冲区。
        ok = unsafe { Thread32Next(snapshot.as_raw_handle(), &mut entry) };
    }
    Err(io::Error::last_os_error())
}
