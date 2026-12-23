//! 将系统进程和清理范围绑定。所有返回路径都负责清理同组后代。
use std::{
    io,
    process::{Child, Command},
};

#[cfg(windows)]
#[path = "windows.rs"]
mod windows;

/// 只管理本次创建的组，禁止由调用方传入系统 PID。
pub(crate) struct Tree {
    /// 直接子进程，用于读取管道和真实退出状态。
    pub child: Child,
    /// 结束时关闭 Job，终止其中的剩余进程。
    #[cfg(windows)]
    job: windows::Job,
    /// 仅清理一次，避免重用旧的进程组编号。
    stopped: bool,
}

impl Tree {
    /// 在执行用户态代码前建立进程组或 Job。
    ///
    /// # Errors
    /// 启动或归组失败时不返回可执行实例。
    pub fn spawn(command: &mut Command) -> io::Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            let child = command.process_group(0).spawn()?;
            Ok(Self {
                child,
                stopped: false,
            })
        }
        #[cfg(windows)]
        {
            let (job, child) = windows::Job::spawn(command)?;
            Ok(Self {
                job,
                child,
                stopped: false,
            })
        }
    }

    /// 对整个组发停止信号并等待直接子进程退出。已自然退出时仍清理后代。
    ///
    /// # Errors
    /// 无法发送信号或回收进程时向上层报告，不猜测已安全停止。
    pub fn stop(&mut self) -> io::Result<()> {
        if self.stopped {
            return Ok(());
        }
        #[cfg(unix)]
        {
            // SAFETY: 负的子进程编号仅指向刚才创建的新组，绝不使用调用方 PID。
            if unsafe { libc::kill(-(self.child.id() as i32), libc::SIGKILL) } != 0 {
                let err = io::Error::last_os_error();
                if err.raw_os_error() != Some(libc::ESRCH) {
                    return Err(err);
                }
            }
        }
        #[cfg(windows)]
        self.job.terminate()?;
        self.child.wait()?;
        self.stopped = true;
        Ok(())
    }
}
impl Drop for Tree {
    /// 兜底清理早退路径，正常路径显式检查 stop 的结果。
    fn drop(&mut self) {
        if self.stop().is_err() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
