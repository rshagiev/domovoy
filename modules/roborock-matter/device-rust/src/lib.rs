mod wire;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs, net::Ipv4Addr, path::Path};
use wire::Client;

pub const PROFILE: &str = "/var/lib/homebridge/local-devices.json";

pub type Result<T> = std::result::Result<T, &'static str>;

#[derive(Deserialize)]
struct Profile {
    vacuum: Device,
}

#[derive(Deserialize)]
struct Device {
    ip: Ipv4Addr,
    local_key: String,
}

impl Device {
    fn connect(&self) -> Result<Client> {
        if !self.ip.is_private() {
            return Err("expected private LAN address for Roborock");
        }
        let key = self
            .local_key
            .as_bytes()
            .try_into()
            .map_err(|_| "invalid Roborock local key")?;
        Client::connect((self.ip, 58867).into(), key)
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
pub struct Status {
    pub state: u16,
    pub battery: u8,
    #[serde(default, rename(deserialize = "error_code"))]
    pub error: u16,
    pub water_box_mode: Option<u8>,
    pub fan_power: Option<u8>,
    #[serde(default, skip_serializing)]
    map_status: Option<u8>,
    #[serde(default, skip_serializing)]
    in_cleaning: u8,
}

impl Status {
    fn idle(&self) -> bool {
        matches!(self.state, 3 | 8 | 100)
    }
}

enum Action {
    Status,
    Command(&'static str),
    Resume,
    Water(u8),
    Profile(u8, u8),
    Segment(u8, Vec<u8>),
}

impl Action {
    fn parse(action: &str) -> Result<Self> {
        match action {
            "status" => Ok(Self::Status),
            "start" => Ok(Self::Command("app_start")),
            "pause" => Ok(Self::Command("app_pause")),
            "stop" => Ok(Self::Command("app_stop")),
            "dock" => Ok(Self::Command("app_charge")),
            "locate" => Ok(Self::Command("find_me")),
            "resume" => Ok(Self::Resume),
            action => match action.split('-').collect::<Vec<_>>().as_slice() {
                ["water", water] => Ok(Self::Water(number(water, &[200, 201, 202, 203])?)),
                ["profile", fan, water] => {
                    let fan = number(fan, &[101, 102, 104])?;
                    let water = number(water, &[200, 201, 202, 203])?;
                    Ok(Self::Profile(fan, water))
                }
                ["segment", map, rooms] => {
                    let map = map
                        .parse::<u8>()
                        .ok()
                        .filter(|id| *id <= 62)
                        .ok_or("invalid Roborock map number")?;
                    let mut seen = 0_u32;
                    let rooms = rooms
                        .split(',')
                        .map(|room| {
                            let id = room
                                .parse::<u8>()
                                .ok()
                                .filter(|id| (1..=31).contains(id))
                                .ok_or("invalid Roborock room number")?;
                            let mask = 1 << id;
                            if seen & mask != 0 {
                                return Err("duplicate Roborock room number");
                            }
                            seen |= mask;
                            Ok(id)
                        })
                        .collect::<Result<Vec<_>>>()?;
                    Ok(Self::Segment(map, rooms))
                }
                _ => Err("unsupported Roborock action"),
            },
        }
    }
}

fn number(input: &str, allowed: &[u8]) -> Result<u8> {
    input
        .parse::<u8>()
        .ok()
        .filter(|value| allowed.contains(value))
        .ok_or("invalid Roborock setting")
}

fn status(client: &mut Client) -> Result<Status> {
    let result = client.call("get_status", json!([]))?;
    let status = match result {
        Value::Array(mut rows) if rows.len() == 1 => rows.pop().expect("checked row count"),
        row => row,
    };
    let status: Status = serde_json::from_value(status).map_err(|_| "invalid Roborock status")?;
    if status.battery > 100 {
        return Err("invalid Roborock battery percentage");
    }
    Ok(status)
}

fn send(client: &mut Client, method: &str, params: Value) -> Result<()> {
    let result = client.call(method, params)?;
    if result == json!("ok") || result == json!(["ok"]) || result == json!({}) {
        return Ok(());
    }
    Err("invalid Roborock acknowledgement")
}

struct Setting {
    read: fn(&Status) -> Option<u8>,
    method: &'static str,
    wanted: u8,
    original: u8,
}

fn apply_profile(
    client: &mut Client,
    connect: impl Fn() -> Result<Client>,
    fan: u8,
    water: u8,
) -> Result<Status> {
    let original = status(client)?;
    if !original.idle() {
        return Err("Roborock must be idle to change its cleaning profile");
    }
    let old_fan = original
        .fan_power
        .filter(|v| (101..=104).contains(v))
        .ok_or("unknown starting fan setting")?;
    let old_water = original
        .water_box_mode
        .filter(|v| (200..=204).contains(v))
        .ok_or("unknown starting water setting")?;
    let changed: Vec<_> = [
        Setting {
            read: |s| s.fan_power,
            method: "set_custom_mode",
            wanted: fan,
            original: old_fan,
        },
        Setting {
            read: |s| s.water_box_mode,
            method: "set_water_box_custom_mode",
            wanted: water,
            original: old_water,
        },
    ]
    .into_iter()
    .filter(|change| change.original != change.wanted)
    .collect();
    if changed.is_empty() {
        return Ok(original);
    }

    let mut attempted = Vec::new();
    let result = (|| {
        for change in &changed {
            attempted.push(change);
            send(client, change.method, json!([change.wanted]))?;
        }
        let current = status(client)?;
        if current.fan_power != Some(fan) || current.water_box_mode != Some(water) {
            return Err("Roborock profile readback differs from requested values");
        }
        Ok(current)
    })();
    if result.is_err() {
        let mut recovery = connect().map_err(|_| "Roborock profile rollback could not connect")?;
        let current =
            status(&mut recovery).map_err(|_| "Roborock profile rollback could not read state")?;
        if !current.idle() {
            return Err("Roborock profile rollback requires idle state");
        }
        for change in attempted.iter().rev() {
            if (change.read)(&current) != Some(change.original) {
                send(&mut recovery, change.method, json!([change.original]))?;
            }
        }
        let restored = status(&mut recovery)?;
        if attempted
            .iter()
            .any(|change| (change.read)(&restored) != Some(change.original))
        {
            return Err("Roborock profile rollback could not restore previous settings");
        }
    }
    result
}

fn execute(
    client: &mut Client,
    action: Action,
    connect: impl Fn() -> Result<Client>,
) -> Result<Status> {
    match action {
        Action::Status => return status(client),
        Action::Profile(fan, water) => return apply_profile(client, connect, fan, water),
        Action::Command(method) => send(client, method, json!([]))?,
        Action::Resume => {
            let method = if status(client)?.in_cleaning == 3 {
                "resume_segment_clean"
            } else {
                "app_start"
            };
            send(client, method, json!([]))?;
        }
        Action::Water(water) => {
            send(client, "set_water_box_custom_mode", json!([water]))?;
            let current = status(client)?;
            if current.water_box_mode != Some(water) {
                return Err("Roborock water setting differs from command");
            }
            return Ok(current);
        }
        Action::Segment(map, rooms) => {
            let current = status(client)?;
            if current.map_status.map(|status| status >> 2) != Some(map) || !current.idle() {
                return Err("Roborock map or state does not match room selection");
            }
            send(
                client,
                "app_segment_clean",
                json!([{"segments":rooms,"repeat":1}]),
            )?;
        }
    }
    status(client)
}

/// Execute one LAN operation using the local device profile.
pub fn request(profile: &Path, action: &str) -> Result<Status> {
    let action = Action::parse(action)?;
    let bytes = fs::read(profile).map_err(|_| "cannot read Roborock profile")?;
    let profile: Profile =
        serde_json::from_slice(&bytes).map_err(|_| "invalid Roborock profile")?;
    execute(&mut profile.vacuum.connect()?, action, || {
        profile.vacuum.connect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        net::{SocketAddr, TcpListener},
        thread,
    };
    use wire::fixture::{KEY, exchange, handshake};

    fn sample(fan: u8, water: u8) -> Value {
        json!([{"state":8,"battery":100,"error_code":0,"map_status":5,"in_cleaning":0,
                "fan_power":fan,"water_box_mode":water}])
    }

    fn launch(
        handle: impl FnOnce(TcpListener) + Send + 'static,
    ) -> (SocketAddr, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        (addr, thread::spawn(move || handle(listener)))
    }

    #[test]
    fn validates_map_before_start_and_passes_exact_room_ids() {
        let (addr, mock) = launch(|listener| {
            let (mut peer, _) = listener.accept().unwrap();
            handshake(&mut peer);
            exchange(&mut peer, |request| {
                assert_eq!(request["method"], "get_status");
                sample(102, 200)
            });
            exchange(&mut peer, |request| {
                assert_eq!(request["method"], "app_segment_clean");
                assert_eq!(request["params"], json!([{"segments":[21,16],"repeat":1}]));
                json!(["ok"])
            });
            exchange(&mut peer, |request| {
                assert_eq!(request["method"], "get_status");
                sample(102, 200)
            });
        });
        let mut client = Client::connect(addr, KEY).unwrap();
        let action = Action::parse("segment-1-21,16").unwrap();
        assert_eq!(
            execute(&mut client, action, || unreachable!())
                .unwrap()
                .battery,
            100
        );
        assert!(Action::parse("segment-1-21,21").is_err());
        mock.join().unwrap();

        let (addr, mock) = launch(|listener| {
            let (mut peer, _) = listener.accept().unwrap();
            handshake(&mut peer);
            exchange(&mut peer, |_| sample(102, 200));
        });
        let mut client = Client::connect(addr, KEY).unwrap();
        let action = Action::parse("segment-0-21").unwrap();
        assert_eq!(
            execute(&mut client, action, || unreachable!()).err(),
            Some("Roborock map or state does not match room selection")
        );
        mock.join().unwrap();
    }

    #[test]
    fn restores_previous_profile_after_partial_change() {
        let (addr, mock) = launch(|listener| {
            let (mut peer, _) = listener.accept().unwrap();
            handshake(&mut peer);
            exchange(&mut peer, |_| sample(102, 200));
            exchange(&mut peer, |request| {
                assert_eq!(request["method"], "set_custom_mode");
                assert_eq!(request["params"], json!([104]));
                json!(["ok"])
            });
            exchange(&mut peer, |request| {
                assert_eq!(request["method"], "set_water_box_custom_mode");
                json!("failure")
            });
            let (mut peer, _) = listener.accept().unwrap();
            handshake(&mut peer);
            exchange(&mut peer, |_| sample(104, 200));
            exchange(&mut peer, |request| {
                assert_eq!(request["method"], "set_custom_mode");
                assert_eq!(request["params"], json!([102]));
                json!(["ok"])
            });
            exchange(&mut peer, |_| sample(102, 200));
        });
        let mut client = Client::connect(addr, KEY).unwrap();
        let action = Action::parse("profile-104-203").unwrap();
        assert_eq!(
            execute(&mut client, action, || Client::connect(addr, KEY)).err(),
            Some("invalid Roborock acknowledgement")
        );
        mock.join().unwrap();
    }
}
