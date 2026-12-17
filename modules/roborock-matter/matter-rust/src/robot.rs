use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use async_channel::{Receiver, Sender};
use async_lock::Mutex;
use kn1012_roborock::Status;
use rs_matter::{
    crypto::Rng,
    dm::{Dataver, HandlerContext},
    error::Error,
    im::EventPriority,
};
use serde::Deserialize;

use crate::clusters::{BATTERY, CLEAN, OPERATION, ROOMS, RUN};

pub const EP: u16 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Operation {
    Stopped = 0,
    Running = 1,
    Paused = 2,
    Error = 3,
    SeekingCharger = 64,
    Charging = 65,
    Docked = 66,
}

impl Operation {
    fn active(self) -> bool {
        matches!(self, Self::Running | Self::Paused)
    }
}

#[derive(Clone, Copy)]
pub struct Reading {
    pub operation: Operation,
    pub error: u8,
    pub battery: u8,
    pub clean: u8,
}

impl Reading {
    fn from(status: Status, previous_clean: u8) -> Self {
        let operation = if status.error != 0 {
            Operation::Error
        } else {
            match status.state {
                5 | 11 | 17 | 18 => Operation::Running,
                6 | 15 => Operation::SeekingCharger,
                8 => Operation::Charging,
                9 | 12 => Operation::Error,
                10 => Operation::Paused,
                100 => Operation::Docked,
                _ => Operation::Stopped,
            }
        };
        let error = match status.error {
            0 if operation != Operation::Error => 0,
            1 | 4 | 15 | 20 | 25 | 26 => 78,
            2 | 3 | 8 | 16 => 65,
            5 | 6 | 17 => 77,
            7 => 76,
            9 | 46 => 66,
            12 => 72,
            19 | 22 | 23 => 64,
            24 | 30 | 31 => 73,
            41 => 68,
            _ => 2,
        };
        let clean = status
            .fan_power
            .zip(status.water_box_mode)
            .filter(|(_, water)| *water >= 200)
            .and_then(|(fan, water)| {
                let fan = if matches!(fan, 101 | 104) { fan } else { 102 };
                CLEAN_MODES.iter().position(|profile| {
                    profile.fan == fan && (profile.water > 200) == (water > 200)
                })
            })
            .map_or(previous_clean, |index| index as u8);
        Self {
            operation,
            error,
            battery: status.battery * 2,
            clean,
        }
    }

    pub fn run(self) -> u8 {
        u8::from(self.operation.active())
    }
}

pub struct CleanProfile {
    pub label: &'static str,
    pub fan: u8,
    pub water: u8,
    pub tag: u16,
}

// These IDs are already recorded in Home, including the original automatic modes 0 and 1.
pub const CLEAN_MODES: [CleanProfile; 6] = [
    CleanProfile {
        label: "Vacuum Automatic",
        fan: 102,
        water: 200,
        tag: 0,
    },
    CleanProfile {
        label: "Vacuum & Mop Automatic",
        fan: 102,
        water: 202,
        tag: 0,
    },
    CleanProfile {
        label: "Vacuum Quiet",
        fan: 101,
        water: 200,
        tag: 2,
    },
    CleanProfile {
        label: "Vacuum & Mop Quiet",
        fan: 101,
        water: 201,
        tag: 2,
    },
    CleanProfile {
        label: "Vacuum Max",
        fan: 104,
        water: 200,
        tag: 7,
    },
    CleanProfile {
        label: "Vacuum & Mop Max",
        fan: 104,
        water: 203,
        tag: 7,
    },
];

#[derive(Deserialize)]
pub struct Catalog {
    #[serde(rename = "map_id")]
    pub map: u8,
    #[serde(rename = "map_name")]
    pub name: String,
    pub rooms: Vec<Room>,
}

#[derive(Deserialize)]
pub struct Room {
    pub id: u32,
    pub name: String,
}

impl Catalog {
    pub fn load(path: &std::path::Path) -> Result<Self> {
        let bytes = std::fs::read(path).context("read existing Roborock room catalog")?;
        let catalog: Self = serde_json::from_slice(&bytes)?;
        catalog.validate()?;
        Ok(catalog)
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            self.map <= 62 && valid_label(&self.name),
            "invalid Roborock map"
        );
        let mut ids = 0_u32;
        for room in &self.rooms {
            ensure!(
                (1..=31).contains(&room.id) && valid_label(&room.name),
                "invalid Roborock room"
            );
            let bit = 1_u32 << room.id;
            ensure!(ids & bit == 0, "duplicate Roborock room ID");
            ids |= bit;
        }
        Ok(())
    }

    fn start(&self, selected: &[u32]) -> String {
        if selected.is_empty() || selected.len() == self.rooms.len() {
            return "start".into();
        }
        let rooms = selected
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        format!("segment-{}-{rooms}", self.map)
    }
}

fn valid_label(label: &str) -> bool {
    !label.trim().is_empty() && label.len() <= 64
}

pub struct Robot {
    pub catalog: Catalog,
    profile: PathBuf,
    reading: RefCell<Reading>,
    reported: Cell<bool>,
    selected: RefCell<Vec<u32>>,
    gate: Mutex<()>,
    wake: Sender<()>,
    awake: Receiver<()>,
    pub op_version: Dataver,
    pub run_version: Dataver,
    pub clean_version: Dataver,
    pub battery_version: Dataver,
    pub room_version: Dataver,
}

impl Robot {
    pub fn new(catalog: Catalog, profile: PathBuf, mut rng: impl Rng) -> Result<Self> {
        let initial = kn1012_roborock::request(&profile, "status").map_err(anyhow::Error::msg)?;
        let (wake, awake) = async_channel::bounded(1);
        Ok(Self {
            catalog,
            profile,
            reading: RefCell::new(Reading::from(initial, 0)),
            reported: Cell::new(false),
            selected: RefCell::new(Vec::new()),
            gate: Mutex::new(()),
            wake,
            awake,
            op_version: Dataver::new_rand(&mut rng),
            run_version: Dataver::new_rand(&mut rng),
            clean_version: Dataver::new_rand(&mut rng),
            battery_version: Dataver::new_rand(&mut rng),
            room_version: Dataver::new_rand(&mut rng),
        })
    }

    pub fn reading(&self) -> Reading {
        *self.reading.borrow()
    }

    pub fn note_controller_read(&self) {
        if !self.reported.replace(true) {
            log::info!("Paired Matter controller read S7 state");
        }
    }

    pub fn selected(&self) -> std::cell::Ref<'_, Vec<u32>> {
        self.selected.borrow()
    }

    async fn read_device(&self, action: String) -> kn1012_roborock::Result<Status> {
        let profile = self.profile.clone();
        blocking::unblock(move || kn1012_roborock::request(&profile, &action)).await
    }

    async fn update(
        &self,
        ctx: &impl HandlerContext,
        action: String,
    ) -> kn1012_roborock::Result<()> {
        let status = self.read_device(action).await?;
        let previous = self.reading();
        let current = Reading::from(status, previous.clean);
        self.reading.replace(current);
        if previous.operation != current.operation || previous.error != current.error {
            self.op_version.changed();
            ctx.notify_cluster_changed(EP, OPERATION.id);
        }
        if previous.run() != current.run() {
            self.run_version.changed();
            ctx.notify_cluster_changed(EP, RUN.id);
        }
        if previous.clean != current.clean {
            self.clean_version.changed();
            ctx.notify_cluster_changed(EP, CLEAN.id);
        }
        if previous.battery != current.battery {
            self.battery_version.changed();
            ctx.notify_cluster_changed(EP, BATTERY.id);
        }
        if previous.operation.active() && !current.operation.active() {
            if let Err(error) = ctx.emit_u32_event(
                EP,
                OPERATION.id,
                1,
                EventPriority::Info,
                u32::from(current.error),
            ) {
                log::warn!("Roborock completion event: {error}");
            }
        }
        Ok(())
    }

    pub async fn command(
        &self,
        ctx: &impl HandlerContext,
        action: &str,
    ) -> kn1012_roborock::Result<()> {
        let _guard = self.gate.lock().await;
        let action = if action == "start" {
            self.catalog.start(&self.selected.borrow())
        } else {
            action.into()
        };
        self.update(ctx, action)
            .await
            .inspect_err(|error| log::warn!("Roborock command: {error}"))?;
        let _ = self.wake.try_send(());
        Ok(())
    }

    pub async fn change_clean(
        &self,
        ctx: &impl HandlerContext,
        mode: u8,
    ) -> (u8, Option<&'static str>) {
        let Some(profile) = CLEAN_MODES.get(usize::from(mode)) else {
            return (1, Some("Unsupported cleaning mode"));
        };
        let _guard = self.gate.lock().await;
        let Ok(status) = self.read_device("status".into()).await else {
            return (2, Some("Roborock settings unavailable"));
        };
        if matches!(
            Reading::from(status, 0).operation,
            Operation::Running | Operation::Paused | Operation::SeekingCharger
        ) {
            return (64, Some("Change mode when the robot is idle"));
        }
        let Some(fan) = status.fan_power else {
            return (2, Some("Roborock settings unavailable"));
        };
        if status.water_box_mode.is_none() {
            return (2, Some("Roborock settings unavailable"));
        }
        if !(101..=104).contains(&fan) {
            return (3, Some("Select a standard suction level in Roborock"));
        }
        if self
            .update(ctx, format!("profile-{}-{}", profile.fan, profile.water))
            .await
            .is_err()
        {
            return (2, Some("Roborock did not confirm the mode"));
        }
        let _ = self.wake.try_send(());
        log::info!("S7 clean mode readback verified for mode {mode}");
        (0, None)
    }

    pub async fn select_rooms(
        &self,
        ctx: &impl HandlerContext,
        selected: Vec<u32>,
    ) -> (u8, Option<&'static str>) {
        let _guard = self.gate.lock().await;
        if self.reading().operation.active() {
            return (2, Some("Room selection is available while idle"));
        }
        let mut mask = 0_u32;
        for id in &selected {
            if !self.catalog.rooms.iter().any(|room| room.id == *id) {
                return (1, Some("Unsupported room"));
            }
            let bit = 1u32 << id;
            if mask & bit != 0 {
                return (3, Some("Duplicate room"));
            }
            mask |= bit;
        }
        if *self.selected.borrow() != selected {
            log::info!("S7 room selection accepted with {} room(s)", selected.len());
            self.selected.replace(selected);
            self.room_version.changed();
            ctx.notify_cluster_changed(EP, ROOMS.id);
        }
        (0, None)
    }

    pub async fn poll(&self, ctx: impl HandlerContext) -> Result<(), Error> {
        loop {
            let seconds = match self.reading().operation {
                Operation::Running | Operation::SeekingCharger => 15,
                _ => 60,
            };
            let wake = futures_lite::future::race(
                async {
                    let _ = self.awake.recv().await;
                    true
                },
                async {
                    async_io::Timer::after(Duration::from_secs(seconds)).await;
                    false
                },
            )
            .await;
            if wake {
                async_io::Timer::after(Duration::from_secs(1)).await;
            }
            let _guard = self.gate.lock().await;
            if let Err(error) = self.update(&ctx, "status".into()).await {
                log::warn!("Roborock status: {error}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn room_selection_preserves_saved_map_and_segment_numbers() -> Result<()> {
        let catalog: Catalog = serde_json::from_str(
            r#"{"map_id":1,"map_name":"Home","rooms":[{"id":21,"name":"Кухня"},{"id":16,"name":"Зал"},{"id":17,"name":"Спальня"}]}"#,
        )?;
        catalog.validate()?;
        assert_eq!(catalog.start(&[]), "start");
        assert_eq!(catalog.start(&[21, 16]), "segment-1-21,16");
        assert_eq!(catalog.start(&[21, 16, 17]), "start");
        Ok(())
    }

    #[test]
    fn live_state_maps_to_published_mode_error_and_battery() -> Result<()> {
        let mut status: Status = serde_json::from_str(
            r#"{"state":10,"battery":19,"error_code":0,"fan_power":104,"water_box_mode":203}"#,
        )?;
        let reading = Reading::from(status, 0);
        assert_eq!(reading.run(), 1);
        assert_eq!(reading.operation, Operation::Paused);
        assert_eq!(reading.clean, 5);
        assert_eq!(reading.battery, 38);
        status.error = 7;
        let reading = Reading::from(status, 0);
        assert_eq!(reading.operation, Operation::Error);
        assert_eq!(reading.error, 76);
        assert_eq!(reading.run(), 0);
        Ok(())
    }
}
