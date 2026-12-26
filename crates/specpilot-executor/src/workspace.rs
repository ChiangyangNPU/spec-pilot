//! 单次执行的权限和临时副本。只接受宿主已核准的材料，不解析外部文件路径。
use specpilot_core::limits::FILE_LIMIT;
use std::{
    fs, io,
    process::Command,
    time::{Duration, Instant},
};
use tempfile::TempDir;

/// 白名单输入，名称固定，无法指向父目录或项目源码。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Material {
    /// 需求快照。
    Requirements,
    /// 设计快照。
    Design,
}

/// 独立授权范围，模型连接必须由调用方明确选择。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    /// 拒绝执行。
    Deny,
    /// 仅同意本机降级检查。
    Local,
    /// 同意向模型提供商发送本次固定材料。
    Model,
}

/// 本机执行前由业务层冻结，不允许从 IPC 直接构造。
pub struct Plan {
    /// 不可为零的执行编号。
    pub id: u64,
    /// 业务节点需要的权限。
    pub required: Permission,
    /// 强制隔离角色不得降级。
    pub isolated: bool,
    /// 经宿主审定的输入快照。
    pub inputs: Vec<(Material, String)>,
}

/// 一次性凭据，移动语义防止多次消费。
pub struct Grant {
    /// 连同授权冻结材料，防止事后替换。
    plan: Plan,
    /// 单调时钟起点，系统改时不延长授权。
    issued: Instant,
}

/// 持有临时目录直至进程结束，离开作用域回收副本。
pub struct Workspace {
    /// 目录所有权，外部不能替换路径。
    pub(crate) root: TempDir,
    /// 供执行器核对动作及编号。
    pub(crate) plan: Plan,
}

impl Plan {
    /// 对照本次用户决定和后端能力，拒绝越权或强制隔离降级。
    ///
    /// # Errors
    /// 任何不匹配均在写盘前返回拒绝。
    pub fn authorize(self, permission: Permission) -> io::Result<Grant> {
        if self.id == 0
            || self.isolated
            || permission == Permission::Deny
            || permission != self.required
            || self.inputs.len() > 2
            // 材料来自磁盘快照，单份上限与工程的单文件上限一致，不再是 1 MiB。
            || self.inputs.iter().enumerate().any(|(i, (kind, text))| {
                text.trim().is_empty()
                    || text.len() > FILE_LIMIT as usize
                    || self.inputs[..i].iter().any(|(k, _)| k == kind)
            })
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(Grant {
            plan: self,
            issued: Instant::now(),
        })
    }
}
impl Grant {
    /// 消费授权，在新目录写入允许的材料并设为只读。
    ///
    /// # Errors
    /// 超期、空间不足或权限设置失败时销毁本次临时目录。
    pub fn prepare(self) -> io::Result<Workspace> {
        if self.issued.elapsed() >= Duration::from_secs(60) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let root = tempfile::Builder::new().prefix("specpilot-").tempdir()?;
        let input = root.path().join("input");
        fs::create_dir(&input)?;
        fs::create_dir(root.path().join("draft"))?;
        for (kind, text) in &self.plan.inputs {
            let file = input.join(match kind {
                Material::Requirements => "01-srs.md",
                Material::Design => "02-design.md",
            });
            fs::write(&file, text)?;
            let mut permissions = fs::metadata(&file)?.permissions();
            permissions.set_readonly(true);
            fs::set_permissions(file, permissions)?;
        }
        Ok(Workspace {
            root,
            plan: self.plan,
        })
    }
}
impl Workspace {
    /// 只为受信模块内的固定程序重建环境，禁止继承用户密钥与项目配置。
    pub(crate) fn configure(&self, cmd: &mut Command) {
        let dir = self.root.path();
        cmd.env_clear()
            .current_dir(dir)
            .env("HOME", dir)
            .env("TMPDIR", dir)
            .env("TEMP", dir)
            .env("TMP", dir)
            .env("SPECPILOT_EXECUTION", self.plan.id.to_string());
        #[cfg(windows)]
        {
            cmd.env("USERPROFILE", dir);
            if let Some(root) = std::env::var_os("SystemRoot") {
                cmd.env("SystemRoot", root);
            }
        }
        #[cfg(unix)]
        cmd.env("PATH", "/usr/bin:/bin");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// 创建固定同意范围，避免从当前项目复制任何文件。
    fn plan() -> Plan {
        Plan {
            id: 7,
            required: Permission::Local,
            isolated: false,
            inputs: vec![(Material::Requirements, "示例".into())],
        }
    }
    /// 材料上限与工程的单文件上限一致：旧的 1 MiB 会把导入的大文档当作越权。
    #[test]
    fn large_material_is_copied() {
        let mut large = plan();
        large.inputs[0].1 = "a".repeat(FILE_LIMIT as usize + 1);
        assert!(large.authorize(Permission::Local).is_err());
        let mut large = plan();
        large.inputs[0].1 = "长".repeat(1024 * 1024);
        let text = large.inputs[0].1.clone();
        let work = large
            .authorize(Permission::Local)
            .unwrap()
            .prepare()
            .unwrap();
        let file = work.root.path().join("input/01-srs.md");
        assert_eq!(fs::read_to_string(&file).unwrap(), text);
    }
    /// 隔离不足、权限错误、重复输入和过期均不能产生有效工作区。
    #[test]
    fn rejects_unsafe_plans() {
        assert!(plan().authorize(Permission::Deny).is_err());
        assert!(plan().authorize(Permission::Model).is_err());
        assert!(Plan {
            isolated: true,
            ..plan()
        }
        .authorize(Permission::Local)
        .is_err());
        let mut duplicated = plan();
        duplicated.inputs.push(duplicated.inputs[0].clone());
        assert!(duplicated.authorize(Permission::Local).is_err());
        let mut grant = plan().authorize(Permission::Local).unwrap();
        grant.issued -= Duration::from_secs(61);
        assert!(grant.prepare().is_err());
    }
    /// 只读副本名称固定、没有继承额外环境，离开作用域后删除。
    #[test]
    fn private_copy() {
        let work = plan()
            .authorize(Permission::Local)
            .unwrap()
            .prepare()
            .unwrap();
        let path = work.root.path().to_owned();
        let file = path.join("input/01-srs.md");
        assert_eq!(fs::read_to_string(&file).unwrap(), "示例");
        assert!(file.metadata().unwrap().permissions().readonly());
        assert_eq!(fs::read_dir(path.join("input")).unwrap().count(), 1);
        let mut command = Command::new("unused");
        command.env("UNRELATED", "private");
        work.configure(&mut command);
        assert!(command.get_envs().all(|(name, _)| name != "UNRELATED"));
        drop(work);
        assert!(!path.exists());
    }
}
