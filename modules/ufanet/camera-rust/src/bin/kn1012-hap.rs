// Retain the standalone entry points for preflight and rollback. Only the
// Ufanet supervisor requests both of its existing bridges in one process.
#[path = "../../../../main-hap-rust/src/main.rs"]
mod home;
#[path = "../../../locks-rust/src/main.rs"]
mod locks;
#[path = "../main.rs"]
mod camera;

use home::{Error, devices, graph, layout, mapping};

// Each server constructs its own IpServer, identity, storage and subscriptions.
// An exit of either must propagate to the supervisor, which restarts the pair.
#[tokio::main(flavor = "current_thread")]
async fn pair(mut args: Vec<String>) -> Result<(), Error> {
    if args.len() != 10 {
        return Err("expected camera parameters and a lock layout".into());
    }
    let layout = args.pop().unwrap();
    args[0] = "serve".into();
    let locks = ["serve".to_owned(), layout, args[2].clone(), args[3].clone()];
    tokio::select! {
        result = locks::run(locks.into_iter().map(Into::into)) => result,
        result = camera::run(&args) => result,
    }
}

fn main() -> Result<(), Error> {
    let name = std::env::args_os().next().ok_or("missing program name")?;
    let name = std::path::Path::new(&name).file_name().and_then(|n| n.to_str());
    match name.map(|n| n.strip_suffix(".pending").unwrap_or(n)) {
        Some("kn1012-home") => home::main(),
        Some("ufanet-locks") => locks::main(),
        Some("ufanet-camera") if std::env::args().nth(1).as_deref() == Some("serve-pair") => {
            pair(std::env::args().skip(1).collect())
        }
        Some("ufanet-camera") => camera::main(),
        _ => Err("expected kn1012-home, ufanet-locks or ufanet-camera".into()),
    }
}
