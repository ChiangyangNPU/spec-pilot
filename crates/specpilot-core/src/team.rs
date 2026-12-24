//! 共享需求的有界协议。凭证与页面可见的快照分离，服务端按已认证主体写入事件。
use crate::audit::valid_hex;
use serde::{Deserialize, Serialize};

/// 管理员交付给一个成员的连接文件。禁止作为窗口响应或诊断输出。
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    /// 文件格式版本。
    pub format: u8,
    /// 含协议和可选端口的规范原点。
    pub origin: String,
    /// 单个自托管项目空间。
    pub space: String,
    /// 连接确认时展示的预期身份。
    pub member: String,
    /// 仅在请求头发送的随机凭证。
    pub token: String,
}

/// 空间成员名保持简短，禁止路径和控制字符。
pub fn member_name(name: &str) -> bool {
    (1..=40).contains(&name.len())
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

/// 仅接受完整 Git 对象号，排除全零占位值、选项、路径和任意版本表达式。
pub fn commit_id(value: &str) -> bool {
    (valid_hex(value, 40) || valid_hex(value, 64)) && value.bytes().any(|b| b != b'0')
}

/// 传输层先解析 URL 再回传规范原点，拒绝用户信息、路径、重定向入口及非回环明文。
pub fn allowed_origin(raw: &str, canonical: &str) -> bool {
    raw.len() <= 256
        && raw == canonical
        && (raw.starts_with("https://")
            || raw == "http://127.0.0.1"
            || raw.starts_with("http://127.0.0.1:"))
}

/// 一次显式请求，身份由服务在同一事务内核对。
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// 避免发错项目空间。
    pub space: String,
    /// 读取或基于所见版本发布。
    pub intent: Intent,
}

/// 版本检查由服务端完成。只有写入才携带本地摘要。
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum Intent {
    /// 只读核对。
    Read,
    /// 分享当前正式需求的修订。
    Publish {
        /// 读到的最后一个事件，新空间为零。
        expected: i64,
        /// 手动选择 Git 关联时由本机读取的完整提交号。
        commit: Option<String>,
        /// 本地宿主核验的正式文件摘要。
        revision: String,
    },
    /// 针对已存在的修订指派或决定。
    Review {
        /// 所见最新事件号。
        expected: i64,
        /// 所见正式需求摘要。
        revision: String,
        /// 由服务端按角色校验。
        decision: Decision,
    },
}

/// 具名任务，指派或针对当前任务作决定。
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum Decision {
    /// 发布人选择另一名有效评审人。
    Assign {
        /// 由管理员登记的成员名。
        reviewer: String,
    },
    /// 指定的评审人同意此修订。
    Approve,
    /// 拒绝此修订，需先提交新修订。
    Reject,
}

/// 成员持有互斥的单一职责。
#[derive(Serialize, Deserialize, Copy, Clone, PartialEq, Eq, Debug)]
pub enum Role {
    /// 可发布，负责为自己的修订分配任务。
    Publisher,
    /// 只读和处理分配给本人的任务。
    Reviewer,
}

/// 事件同时表达当前团队修订的有效状态。
#[derive(Serialize, Deserialize, Copy, Clone, PartialEq, Eq, Debug)]
pub enum Kind {
    /// 等待作者指派。
    Published,
    /// 等待指定评审人。
    Assigned,
    /// 同意最新修订。
    Approved,
    /// 需要修改。
    Rejected,
    /// 原指派或通过结果因当事人撤权失效。
    Revoked,
}

/// 最近一次核对所得信息，不包含成员秘密或本地路径。
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workspace {
    /// 与连接文件逐字核对。
    pub space: String,
    /// 服务认证的实际操作者。
    pub member: String,
    /// 当前身份在本空间内的职责。
    pub role: Role,
    /// 按版本降序，至多二十项。
    pub entries: Vec<Entry>,
}

/// 只追加的团队事件。
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// 本次变更后的有效状态。
    pub kind: Kind,
    /// 发布正式修订的成员。
    pub author: String,
    /// 已指派的评审人。
    pub reviewer: Option<String>,
    /// 空间内单调事件号。
    pub version: i64,
    /// 操作者。
    pub member: String,
    /// 正式需求的 SHA-256。
    pub revision: String,
    /// 由发布事件固定，指派、审批和撤权时继承。
    pub commit: Option<String>,
    /// 服务器 Unix 秒，排序使用事件号。
    pub at: i64,
}

impl Workspace {
    /// 空间为空时回传零，供首次发布使用。
    pub fn version(&self) -> i64 {
        self.entries.first().map_or(0, |entry| entry.version)
    }

    /// 核对身份、完整的尾部窗口及可无损传给网页的版本，拒绝截断或乱序响应。
    pub fn matches(&self, link: &Link) -> bool {
        let top = self.version();
        self.space == link.space
            && self.member == link.member
            && (0..=9_007_199_254_740_991).contains(&top)
            && self.entries.len() == top.min(20) as usize
            && self.entries.iter().enumerate().all(|(index, e)| {
                e.version == top - index as i64
                    && e.valid()
                    && valid_hex(&e.revision, 64)
                    && e.at > 0
            })
    }
}

impl Entry {
    /// 复核当前事件的参与者关系。撤权事件记录的是失效成员。
    pub fn valid(&self) -> bool {
        if self.commit.as_deref().is_some_and(|id| !commit_id(id))
            || !member_name(&self.member)
            || !member_name(&self.author)
        {
            return false;
        }
        if self.kind == Kind::Published {
            return self.author == self.member && self.reviewer.is_none();
        }
        let Some(reviewer) = &self.reviewer else {
            return false;
        };
        if reviewer == &self.author || !member_name(reviewer) {
            return false;
        }
        match self.kind {
            Kind::Assigned => self.author == self.member,
            Kind::Approved | Kind::Rejected => reviewer == &self.member,
            Kind::Revoked => reviewer == &self.member || self.author == self.member,
            Kind::Published => false,
        }
    }

    /// 判断当前主体是否能在此事件后追加决定。目标评审人的实际授权由数据库事务查验。
    pub fn allows(&self, member: &str, role: Role, decision: &Decision) -> bool {
        if !self.valid() {
            return false;
        }
        match decision {
            Decision::Assign { reviewer } => {
                role == Role::Publisher
                    && self.author == member
                    && member_name(reviewer)
                    && reviewer != member
                    && (matches!(self.kind, Kind::Published | Kind::Revoked)
                        || self.kind == Kind::Assigned && self.reviewer.as_ref() != Some(reviewer))
            }
            Decision::Approve | Decision::Reject => {
                role == Role::Reviewer
                    && self.kind == Kind::Assigned
                    && self.reviewer.as_deref() == Some(member)
                    && self.author != member
            }
        }
    }
}
