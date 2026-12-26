//! 只在 IPv4 回环监听。由宿主反代负责远程 TLS，HTTP 层限制并发、时间及消息长度。
use crate::{Error, Service};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    body::{Bytes, Incoming},
    server::conn::http1,
    service::service_fn,
    Method, Request, Response,
};
use hyper_util::rt::TokioIo;
use specpilot_core::limits::{TEAM_REQUEST_LIMIT, TEAM_TIMEOUT};
use std::{convert::Infallible, net::Ipv4Addr, sync::Arc};
use tokio::{net::TcpListener, sync::Semaphore};

/// 只从管理员启动时指定的库选择，网络请求没有文件系统寻址权。
type Projects = Arc<std::collections::BTreeMap<String, Service>>;

/// 只允许固定路径和单个授权头。限制实际读取字节数，包括分块请求。
///
/// # Errors
/// 报文错误、权限不足、版本冲突或任务失败只返回固定类别。
async fn dispatch(service: Projects, request: Request<Incoming>) -> Result<Vec<u8>, Error> {
    if request.method() != Method::POST
        || request.uri() != "/v1/workspace"
        || request.headers().get_all("authorization").iter().count() != 1
    {
        return Err(Error::Invalid);
    }
    let token = request.headers()["authorization"]
        .to_str()
        .ok()
        .and_then(|h| h.strip_prefix("Bearer "))
        .ok_or(Error::Denied)?
        .to_owned();
    // 预算按一条满额评论经 JSON 转义后的体积推导，与客户端的评论长度一致。
    let body = Limited::new(request.into_body(), TEAM_REQUEST_LIMIT)
        .collect()
        .await
        .map_err(|_| Error::Invalid)?
        .to_bytes();
    let message: specpilot_core::team::Request =
        serde_json::from_slice(&body).map_err(|_| Error::Invalid)?;
    let service = service.get(&message.space).ok_or(Error::Denied)?.clone();
    // SQLite 等待写锁时不占用网络事件线程。
    let workspace = tokio::task::spawn_blocking(move || service.exchange(&token, message))
        .await
        .map_err(|_| Error::Storage)??;
    serde_json::to_vec(&workspace).map_err(|_| Error::Storage)
}

/// 所有响应禁止缓存，错误体为空。成功体仅包含已认证的空间投影。
async fn respond(
    service: Projects,
    request: Request<Incoming>,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let (status, body) = match dispatch(service, request).await {
        Ok(bytes) => (200, bytes),
        Err(Error::Denied) => (403, vec![]),
        Err(Error::Conflict) => (409, vec![]),
        Err(Error::Invalid) => (400, vec![]),
        Err(Error::Storage) => (503, vec![]),
    };
    Ok(Response::builder()
        .status(status)
        .header("cache-control", "no-store")
        .header("content-type", "application/json")
        .body(Full::new(Bytes::from(body)))
        .expect("固定响应头和状态码"))
}

/// 由调用方绑定回环端口并控制生命周期，最多同时处理 32 条单请求连接。
///
/// # Errors
/// 拒绝公开监听，监听套接字失效时退出。单个请求失败不影响其他连接。
pub async fn serve(listener: TcpListener, service: Service) -> Result<(), Error> {
    serve_projects(listener, vec![service]).await
}

/// 构建固定空间映射并共享监听端口。保留单库入口的超时、回环与并发限制。
///
/// # Errors
/// 空列表、重复空间号、无效库或监听失败均停止整个服务。
pub async fn serve_projects(listener: TcpListener, projects: Vec<Service>) -> Result<(), Error> {
    let mut map = std::collections::BTreeMap::new();
    for project in projects {
        let (_, id) = project.connection()?;
        if map.insert(id, project).is_some() {
            return Err(Error::Invalid);
        }
    }
    if map.is_empty() {
        return Err(Error::Invalid);
    }
    let service = Arc::new(map);
    if listener.local_addr().map_err(|_| Error::Storage)?.ip() != Ipv4Addr::LOCALHOST {
        return Err(Error::Invalid);
    }
    let slots = Arc::new(Semaphore::new(32));
    loop {
        let permit = slots
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| Error::Storage)?;
        let (stream, _) = listener.accept().await.map_err(|_| Error::Storage)?;
        let service = service.clone();
        // 连接超时丢弃响应。已进入数据库的写操作可能成功，客户端必须重新读取。
        // 时限与桌面客户端共用同一常量，慢速链路上的大响应不会在传输途中被切断。
        tokio::spawn(async move {
            let _permit = permit;
            let handler = service_fn(move |request| respond(service.clone(), request));
            let conn = http1::Builder::new()
                .keep_alive(false)
                .max_buf_size(16384)
                .serve_connection(TokioIo::new(stream), handler);
            let _ = tokio::time::timeout(TEAM_TIMEOUT, conn).await;
        });
    }
}
