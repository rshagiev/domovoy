use kn1012_aircon::{Change, State, request};
use serde_json::json;
use std::{
    env,
    io::{self, Read},
    process::ExitCode,
};

fn run() -> Result<State, &'static str> {
    let args: Vec<_> = env::args().skip(1).collect();
    let (action, endpoint) = match args.as_slice() {
        [action] => (action, None),
        [action, ip, mac] => (action, Some((ip.as_str(), mac.as_str()))),
        _ => return Err("expected status or set with optional address and MAC"),
    };
    let change = match action.as_str() {
        "status" => None,
        "set" => {
            let mut input = Vec::new();
            io::stdin()
                .take(4097)
                .read_to_end(&mut input)
                .map_err(|_| "could not read setting")?;
            if input.len() > 4096 {
                return Err("air conditioner request too large");
            }
            let change: Change = serde_json::from_slice(&input)
                .map_err(|_| "invalid or unsupported air conditioner setting")?;
            Some(change)
        }
        _ => return Err("unsupported air conditioner action"),
    };
    request(endpoint, change)
}

fn main() -> ExitCode {
    match run() {
        Ok(state) => {
            println!("{}", json!({"ok":true,"state":state}));
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("aircon: {error}");
            ExitCode::FAILURE
        }
    }
}
