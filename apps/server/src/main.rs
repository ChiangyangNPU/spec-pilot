//! 自托管空间管理入口。凭据由服务生成并单独写入文件，命令行与标准输出不传递明文令牌。
#![deny(missing_docs)]
use specpilot_server::{Error, Service};
use std::{net::Ipv4Addr, path::Path};

/// 严格匹配命令，初始化与打开分离。管理操作只允许由可访问数据库的本机用户执行。
///
/// # Errors
/// 端口、参数、运行时或存储错误均返回非零退出码。
fn main() -> Result<(), Error> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    match args.as_slice() {
        [cmd, db] if cmd == "upgrade" => Service::upgrade(Path::new(db)),
        [cmd, db, member, origin, file] if cmd == "reviewer" => Service::open(Path::new(db))?
            .grant(
                member,
                origin,
                Path::new(file),
                specpilot_core::team::Role::Reviewer,
            ),
        [cmd, db] if cmd == "init" => Service::init(Path::new(db)).map(drop),
        [cmd, db, member, origin, file] if cmd == "issue" => {
            Service::open(Path::new(db))?.issue(member, origin, Path::new(file))
        }
        [cmd, db, member] if cmd == "revoke" => Service::open(Path::new(db))?.revoke(member),
        [cmd, db, name] if cmd == "rename" => Service::open(Path::new(db))?.rename(name),
        [cmd, db] if cmd == "members" => {
            let directory = Service::open(Path::new(db))?.directory()?;
            println!(
                "{}",
                serde_json::to_string(&directory).map_err(|_| Error::Storage)?
            );
            Ok(())
        }
        [cmd, db, port, rest @ ..] if cmd == "serve" => {
            let port = port
                .parse::<u16>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or(Error::Invalid)?;
            let mut projects = vec![Service::open(Path::new(db))?];
            for path in rest {
                projects.push(Service::open(Path::new(path))?);
            }
            tokio::runtime::Runtime::new()
                .map_err(|_| Error::Storage)?
                .block_on(async move {
                    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port))
                        .await
                        .map_err(|_| Error::Storage)?;
                    specpilot_server::serve_projects(listener, projects).await
                })
        }
        _ => {
            eprintln!("specpilot-server init DB | upgrade DB | issue DB MEMBER ORIGIN FILE | reviewer DB MEMBER ORIGIN FILE | revoke DB MEMBER | rename DB NAME | members DB | serve DB PORT [DB ...]");
            Err(Error::Invalid)
        }
    }
}
