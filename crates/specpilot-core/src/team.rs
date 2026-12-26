//! 共享需求的有界协议。凭证与页面可见的快照分离，服务端按已认证主体写入事件。
use crate::{audit::valid_hex, limits::TASK_LIMIT};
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
    /// 给当前指派中的修订追加一条公开给空间成员的评论。
    Comment {
        /// 最后核对的审批事件。
        expected: i64,
        /// 当前需求原始字节摘要。
        revision: String,
        /// 所见最新评论序号，避免重放或遗漏并发回复。
        seen: i64,
        /// 用户逐次确认的明文。
        note: Note,
    },
    /// 引用回复或管理阻塞问题，身份和发布时间由服务端锁定。
    Discuss {
        /// 空间事件号。
        expected: i64,
        /// 当前正式文件的摘要。
        revision: String,
        /// 已读动态编号。
        seen: i64,
        /// 用户确认的操作。
        change: Change,
    },
    /// 返修后原子发布并再次指派。
    Resubmit {
        /// 退回事件号。
        expected: i64,
        /// 已读动态编号。
        seen: i64,
        /// 新的正式需求摘要。
        revision: String,
        /// 按原来的关联策略核对。
        commit: Option<String>,
        /// 原评审人，须仍然有效。
        reviewer: String,
    },
    /// 针对已存在的修订指派或决定。
    Review {
        /// 所见最新事件号。
        expected: i64,
        /// 所见正式需求摘要。
        revision: String,
        /// 决定前需读过所有新评论。
        seen: i64,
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

/// 评论输入与服务签发的身份和序号分离。
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Note {
    /// 可选需求条目，缺省讨论整份需求。
    pub target: Option<String>,
    /// 纯文本，可含换行分段，最多一份单份文本（[`TASK_LIMIT`]），禁止其余控制符与方向控制。
    pub text: String,
}

impl Note {
    /// 服务仅检查编号语法。真实存在且唯一的定义需要由持有正式文件的桌面核验。
    pub fn valid(&self) -> bool {
        self.target.as_deref().is_none_or(|id| {
            id.len() <= 48
                && id
                    .strip_prefix("FR-")
                    .or_else(|| id.strip_prefix("NFR-"))
                    .is_some_and(|rest| {
                        rest.split('-')
                            .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric()))
                    })
        }) && !self.text.trim().is_empty()
            && self.text.len() <= TASK_LIMIT
            && !self.text.chars().any(|c| {
                // 换行用于分段，是唯一放行的控制符。网页输入框按规范把回车归一为换行，
                // 其他来源带回车、制表符的文本一律拒绝，服务端因此只需保存一种换行。
                (c.is_control() && c != '\n')
                    || matches!(c,'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            })
    }
}

/// 用户对当前讨论的意图。状态变更不允许携带自定义文本。
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum Change {
    /// 当前评审人提出阻塞问题。
    Issue {
        /// 含可选需求编号的意见。
        note: Note,
    },
    /// 引用根评论，沿用其需求条目。
    Reply {
        /// 原始评论编号。
        parent: i64,
        /// 可分段的明文。
        note: Note,
    },
    /// 当前评审人变更问题状态。
    Resolve {
        /// 原问题编号。
        parent: i64,
        /// 真表示解决，假表示重开。
        resolved: bool,
    },
}

/// 普通意见不阻止审批，问题只允许评审人处置。
#[derive(Serialize, Deserialize, Debug, PartialEq, Eq, Copy, Clone)]
pub enum CommentKind {
    /// 普通意见。
    Note,
    /// 阻塞问题。
    Issue,
    /// 引用根评论。
    Reply,
    /// 已解决。
    Resolved,
    /// 再次打开。
    Reopened,
}

/// 当前发布的问题及最后一次有效处置。
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Issue {
    /// 首次提出问题的记录。
    pub root: Comment,
    /// 缺少状态事件时为未解决。
    pub resolved: bool,
}

/// 发布事件号区分再次采用相同摘要的两次讨论。
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Comment {
    /// 由服务器派生的动态类型。
    pub kind: CommentKind,
    /// 引用根，只有普通意见与新问题为空。
    pub parent: Option<i64>,
    /// 空间内的连续评论序号。
    pub id: i64,
    /// 本轮发布事件号。
    pub publication: i64,
    /// 对应发布的摘要。
    pub revision: String,
    /// 经认证的发送人。
    pub member: String,
    /// 服务器时间，单位为秒。
    pub at: i64,
    /// 不可变的原始意见。
    pub note: Note,
}

/// 单个成员的公开身份，不返回任何凭证信息。
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Member {
    /// 空间内唯一的账号。
    pub name: String,
    /// 由管理员分配的固定职责。
    pub role: Role,
    /// 仅有效成员可被指派。
    pub active: bool,
}

/// 服务器返回的项目名和成员摘要。主机管理员可直接查看完整名单。
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Directory {
    /// 未命名时为空，展示端回退到空间号。
    pub name: String,
    /// 优先展示有效成员。
    pub members: Vec<Member>,
    /// 名单是否截断。
    pub more: bool,
}

impl Directory {
    /// 项目名仅作展示，禁止首尾空白、控制字符和双向文本覆盖。
    pub fn valid_name(name: &str) -> bool {
        name.len() <= 96
            && name.trim() == name
            && !name.chars().any(|c| {
                c.is_control() || matches!(c, '\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            })
    }

    /// 身份必须唯一，已返回的本人资料须与认证角色一致。
    pub fn valid(&self, member: &str, role: Role) -> bool {
        let mut names = std::collections::BTreeSet::new();
        Self::valid_name(&self.name)
            && self.members.len() <= 80
            && (!self.more || self.members.len() == 80)
            && self.members.iter().all(|m| {
                member_name(&m.name)
                    && names.insert(m.name.as_str())
                    && (m.name != member || (m.active && m.role == role))
            })
            && (self.more || names.contains(member))
    }
}

/// 最近一次核对所得信息，不包含成员秘密或本地路径。
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workspace {
    /// 仅认证成功后提供。
    pub directory: Directory,
    /// 与连接文件逐字核对。
    pub space: String,
    /// 服务认证的实际操作者。
    pub member: String,
    /// 当前身份在本空间内的职责。
    pub role: Role,
    /// 最新发布事件号，未发布时为零。
    pub publication: i64,
    /// 按独立序号降序的最近二十条讨论。
    pub comments: Vec<Comment>,
    /// 未解决优先的阻塞问题，与最近动态窗口独立。
    pub issues: Vec<Issue>,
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

    /// 所见最新评论序号，空讨论使用零作为初始比较值。
    pub fn seen(&self) -> i64 {
        self.comments.first().map_or(0, |comment| comment.id)
    }

    /// 将讨论按连续序号核对，当前发布的评论必须与活动需求一致。
    pub fn discussion_valid(&self) -> bool {
        let seen = self.seen();
        let top = self.version();
        let mut ids = std::collections::BTreeSet::new();
        if self.issues.len() > 12
            || self.issues.iter().any(|issue| {
                let c = &issue.root;
                c.kind != CommentKind::Issue
                    || c.parent.is_some()
                    || !ids.insert(c.id)
                    || !(1..=seen).contains(&c.id)
                    || c.at <= 0
                    || !member_name(&c.member)
                    || !c.note.valid()
                    || c.publication != self.publication
                    || self
                        .entries
                        .first()
                        .is_none_or(|e| e.revision != c.revision)
            })
        {
            return false;
        }
        let recent = self.entries.iter().find(|e| e.kind == Kind::Published);
        (if top == 0 {
            self.publication == 0
        } else {
            (1..=top).contains(&self.publication)
        }) && recent.map_or_else(
            || self.publication == 0 || self.publication <= top - 20,
            |e| e.version == self.publication,
        ) && (0..=9_007_199_254_740_991).contains(&seen)
            && self.comments.len() == seen.min(20) as usize
            && self.comments.iter().enumerate().all(|(i, c)| {
                c.id == seen - i as i64
                    && match c.kind {
                        CommentKind::Note | CommentKind::Issue => c.parent.is_none(),
                        _ => c.parent.is_some_and(|id| (1..c.id).contains(&id)),
                    }
                    && c.at > 0
                    && c.note.valid()
                    && member_name(&c.member)
                    && (1..=self.publication).contains(&c.publication)
                    && valid_hex(&c.revision, 64)
                    && (c.publication != self.publication
                        || self
                            .entries
                            .first()
                            .is_some_and(|e| e.revision == c.revision))
            })
    }

    /// 核对身份、完整的尾部窗口及可无损传给网页的版本，拒绝截断或乱序响应。
    pub fn matches(&self, link: &Link) -> bool {
        let top = self.version();
        self.directory.valid(&self.member, self.role)
            && self.space == link.space
            && self.member == link.member
            && (0..=9_007_199_254_740_991).contains(&top)
            && self.entries.len() == top.min(20) as usize
            && self.discussion_valid()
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

    /// 仅当前指派中的两方可追加评论，决定、撤权或改派后按最新参与者重算。
    pub fn may_comment(&self, member: &str, role: Role) -> bool {
        self.valid()
            && self.kind == Kind::Assigned
            && match role {
                Role::Publisher => self.author == member,
                Role::Reviewer => self.reviewer.as_deref() == Some(member),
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

/// 仅供待办导航的分工，不授予执行或审批权。
#[derive(Clone, Copy, Serialize, Debug, PartialEq, Eq)]
pub enum Task {
    /// 作者需选择评审人，含撤权后的重新指派。
    Assign,
    /// 当前成员收到指派。
    Review,
    /// 当前作者的需求被退回。
    Revise,
    /// 本次发布的最后一条意见由评审人发出。
    Discuss,
    /// 本机材料不匹配，优先手动核对。
    Material,
}

/// 只保留本人的任务和修订，待办不缓存评论、正文、身份或授权信息。
pub struct Assignment {
    /// 当前正式文件的比对基准。
    revision: String,
    /// 上次手动核对结果。
    task: Task,
}

impl Assignment {
    /// 从已认证的当前状态计算本人的下一步。历史决定和其他成员的发言不能冒充新任务。
    pub fn from_workspace(view: &Workspace) -> Option<Self> {
        let head = view.entries.first()?;
        let task = if view.role == Role::Publisher && head.author == view.member {
            match head.kind {
                Kind::Published | Kind::Revoked => Task::Assign,
                Kind::Rejected => Task::Revise,
                Kind::Assigned
                    if view.comments.first().is_some_and(|c| {
                        c.publication == view.publication
                            && Some(&c.member) == head.reviewer.as_ref()
                    }) =>
                {
                    Task::Discuss
                }
                _ => return None,
            }
        } else if head.allows(&view.member, view.role, &Decision::Approve) {
            Task::Review
        } else {
            return None;
        };
        Some(Self {
            revision: head.revision.clone(),
            task,
        })
    }

    /// 仅当任务依赖当前修订时要求匹配。退回后修改文件不会消除作者重新发布的责任。
    pub fn resolve(&self, local: Option<&str>) -> Task {
        if self.task != Task::Revise && local != Some(&self.revision) {
            Task::Material
        } else {
            self.task
        }
    }
}
