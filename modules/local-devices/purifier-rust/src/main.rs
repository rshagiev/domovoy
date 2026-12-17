use kn1012_purifier::Session;
use serde_json::{Map, Value, json};
use std::process::ExitCode;

fn run() -> Result<Map<String, Value>, &'static str> {
    let mut args = std::env::args().skip(1);
    let action = args.next().ok_or("missing purifier action")?;
    let profile = args.next();
    if args.next().is_some() {
        return Err("unexpected purifier argument");
    }
    profile.as_deref().map_or_else(Session::connect, Session::from_path)?.execute(&action)
}

fn main() -> ExitCode {
    match run() {
        Ok(status) => {
            println!("{}", json!({"ok":true, "status":status}));
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("purifier: {error}");
            println!("{}", json!({"ok":false, "error_type":"MiotError"}));
            ExitCode::FAILURE
        }
    }
}
