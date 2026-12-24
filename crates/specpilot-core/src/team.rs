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
        /// 本地宿主核验的正式文件摘要。
        revision: String,
    },
}

/// 最近一次核对所得信息，不包含成员秘密或本地路径。
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workspace {
    /// 与连接文件逐字核对。
    pub space: String,
    /// 服务认证的实际操作者。
    pub member: String,
    /// 按版本降序，至多二十项。
    pub entries: Vec<Entry>,
}

/// 只追加的团队事件。
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// 空间内单调事件号。
    pub version: i64,
    /// 操作者。
    pub member: String,
    /// 正式需求的 SHA-256。
    pub revision: String,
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
                    && member_name(&e.member)
                    && valid_hex(&e.revision, 64)
                    && e.at > 0
            })
    }
}
