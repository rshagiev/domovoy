use kn1012_roborock::{PROFILE, Result, Status, request};
use serde_json::json;
use std::{path::Path, process::ExitCode};

fn run() -> Result<Status> {
    let mut args = std::env::args().skip(1);
    let action = args.next().ok_or("missing Roborock action")?;
    let path = args.next().unwrap_or_else(|| PROFILE.into());
    if args.next().is_some() {
        return Err("unexpected Roborock argument");
    }
    request(Path::new(&path), &action)
}

fn main() -> ExitCode {
    match run() {
        Ok(status) => {
            println!("{}", json!({"ok":true,"status":status}));
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("roborock: {error}");
            println!("{}", json!({"ok":false,"error_type":"RoborockError"}));
            ExitCode::FAILURE
        }
    }
}
