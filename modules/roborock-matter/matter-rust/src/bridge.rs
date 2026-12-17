mod clusters;
mod network;
mod robot;

use std::{
    fs::{DirBuilder, OpenOptions},
    io::Write,
    net::SocketAddrV6,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::ExitCode,
};

use anyhow::{Context, Result, ensure};
use clusters::{BATTERY, CLEAN, IDENTIFY, Identify, OPERATION, ROOMS, RUN};
use network::{Lan, LanSockets, RoborockMdns};
use rand::{SeedableRng, rngs::StdRng};
use robot::{Catalog, EP, Robot};
use rs_matter::{
    BasicCommData, DevCommData, Matter,
    basic_info::BasicInfoConfig,
    clusters as cluster_list,
    crypto::{Crypto, Rng, default_crypto},
    devices,
    dm::{
        Async, Cluster, DataModel, Dataver, EmptyHandler, Endpoint, Node,
        clusters::{
            decl::{
                identify, power_source, rvc_clean_mode, rvc_operational_state, rvc_run_mode,
                service_area,
            },
            desc,
        },
        devices::{
            DEV_TYPE_POWER_SOURCE, DEV_TYPE_ROBOTIC_VACUUM_CLEANER,
            test::{DAC_PRIVKEY, TEST_DEV_ATT},
        },
        endpoints::ROOT_ENDPOINT_ID,
        networks::eth::EthNetwork,
    },
    pairing::{Spake2pVerifierPassword, Spake2pVerifierPasswordRef},
    persist::DirKvBlobStore,
    root_endpoint,
    stack::{MatterStack, eth::PreexistingEthernet},
    transport::network::mdns::builtin::BuiltinMdns,
    utils::init::InitMaybeUninit,
};

const MODEL: &str = "Roborock S7";
const BUMP: usize = 96 * 1024;
const DESCRIPTOR: Cluster<'static> = <desc::DescHandler as desc::ClusterHandler>::CLUSTER;

const NODE: Node<'static> = Node {
    endpoints: &[
        root_endpoint!(eth),
        Endpoint::new(
            EP,
            devices!(DEV_TYPE_ROBOTIC_VACUUM_CLEANER, DEV_TYPE_POWER_SOURCE),
            cluster_list!(DESCRIPTOR, OPERATION, RUN, CLEAN, ROOMS, BATTERY, IDENTIFY),
        ),
    ],
};

fn data_model<'a>(
    matter: &'a Matter<'a>,
    mut rng: impl Rng + Copy,
    robot: &'a Robot,
    identify: &'a Identify<'a>,
) -> impl DataModel + 'a {
    (
        NODE,
        EmptyHandler
            .chain(
                |endpoint, _| endpoint == ROOT_ENDPOINT_ID,
                Async(MatterStack::<BUMP, EthNetwork>::root_handler(
                    matter,
                    &(),
                    rng,
                )),
            )
            .chain(
                |endpoint, cluster| endpoint == EP && cluster == DESCRIPTOR.id,
                Async(desc::DescHandler::new(Dataver::new_rand(&mut rng)).adapt()),
            )
            .chain(
                |endpoint, cluster| endpoint == EP && cluster == OPERATION.id,
                rvc_operational_state::HandlerAsyncAdaptor(robot),
            )
            .chain(
                |endpoint, cluster| endpoint == EP && cluster == RUN.id,
                rvc_run_mode::HandlerAsyncAdaptor(robot),
            )
            .chain(
                |endpoint, cluster| endpoint == EP && cluster == CLEAN.id,
                rvc_clean_mode::HandlerAsyncAdaptor(robot),
            )
            .chain(
                |endpoint, cluster| endpoint == EP && cluster == ROOMS.id,
                service_area::HandlerAsyncAdaptor(robot),
            )
            .chain(
                |endpoint, cluster| endpoint == EP && cluster == BATTERY.id,
                Async(power_source::HandlerAdaptor(robot)),
            )
            .chain(
                |endpoint, cluster| endpoint == EP && cluster == IDENTIFY.id,
                identify::HandlerAsyncAdaptor(identify),
            ),
    )
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "PascalCase")]
struct Commissioning {
    passcode: u32,
    discriminator: u16,
}

fn init_state(dir: &Path) -> Result<()> {
    DirBuilder::new().mode(0o700).create(dir)?;
    let passcode = loop {
        let candidate = rand::random_range(10_000_000..99_999_998);
        if !matches!(candidate, 12_345_678 | 87_654_321) && candidate % 11_111_111 != 0 {
            break candidate;
        }
    };
    let commissioning = Commissioning {
        passcode,
        discriminator: rand::random_range(0..4096),
    };
    let private_file = |file| {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(dir.join(file))
    };
    serde_json::to_writer(private_file("commissioning.json")?, &commissioning)?;
    private_file("unique-id")?.write_all(format!("{:032x}", rand::random::<u128>()).as_bytes())?;
    println!("Created private development state. Add rooms.json before starting the bridge.");
    Ok(())
}

fn run() -> Result<()> {
    let mut args: Vec<_> = std::env::args_os().skip(1).collect();
    if let [command, state] = args.as_slice()
        && command == "init-state"
    {
        return init_state(Path::new(state));
    }
    let test_commissioning = args.last().is_some_and(|arg| arg == "--test-commissioning");
    if test_commissioning {
        args.pop();
    }
    let [legacy, store, profile, listen] = args.as_slice() else {
        anyhow::bail!(
            "usage: kn1012-roborock-matter <setup-dir> <rust-store-dir> <device-profile> <listen-v6> [--test-commissioning] | init-state <new-directory>"
        );
    };
    let legacy = PathBuf::from(legacy);
    let store = PathBuf::from(store);
    let listen: SocketAddrV6 = listen.to_str().context("invalid listen address")?.parse()?;
    ensure!(
        listen.ip().is_unique_local() && listen.port() == 5540,
        "expect the existing LAN ULA and port 5540"
    );
    let lan = Lan::new(*listen.ip())?;
    let catalog = Catalog::load(&legacy.join("rooms.json"))?;
    let comm: Commissioning =
        serde_json::from_slice(&std::fs::read(legacy.join("commissioning.json"))?)?;
    ensure!(
        (1..99_999_998).contains(&comm.passcode) && comm.discriminator <= 4095,
        "invalid preserved commissioning data"
    );
    let unique_id = std::fs::read_to_string(store.join("unique-id"))?;
    ensure!(
        !unique_id.is_empty() && unique_id.len() <= 32,
        "invalid preserved Matter UniqueID"
    );

    let info = BasicInfoConfig {
        vid: 0xfff1,
        pid: 0x8000,
        product_name: MODEL,
        vendor_name: "Keenetic bridge",
        device_name: MODEL,
        device_type: Some(0x0074),
        serial_no: "kn1012-roborock-s7",
        sw_ver: 1,
        sw_ver_str: "1.2.1",
        unique_id: &unique_id,
        ..BasicInfoConfig::new()
    };
    let commissioning = BasicCommData {
        password: Spake2pVerifierPassword::new_from_ref(Spake2pVerifierPasswordRef::new(
            &comm.passcode.to_le_bytes(),
        )),
        discriminator: comm.discriminator,
    };
    let mut stack_storage = Box::new_uninit();
    let stack = stack_storage.init_with(MatterStack::<BUMP, EthNetwork>::init(
        &info,
        DevCommData::Passcode(commissioning.clone()),
        &TEST_DEV_ATT,
    ));
    let crypto = default_crypto(StdRng::from_rng(&mut rand::rng()), DAC_PRIVKEY);
    let kv = stack.kv(DirKvBlobStore::new(store));
    stack.matter().startup(&kv)?;
    if !stack.matter().has_fabrics() {
        ensure!(test_commissioning, "no paired Matter fabric in the store");
        stack.matter().open_basic_comm_window(300, &crypto, &())?;
        println!(
            "Development setup code (expires in 5 minutes): {}",
            commissioning.compute_pretty_pairing_code()
        );
    }

    let mut rng = crypto.rand()?;
    let robot = Robot::new(catalog, PathBuf::from(profile), rng)?;
    let identify = Identify {
        robot: &robot,
        version: Dataver::new_rand(&mut rng),
    };
    futures_lite::future::block_on(stack.run_eth(
        PreexistingEthernet::new(
            LanSockets(listen),
            lan,
            &(),
            RoborockMdns(BuiltinMdns::new()),
        ),
        &crypto,
        data_model(stack.matter(), rng, &robot, &identify),
        kv,
        (),
    ))?;
    Ok(())
}

fn main() -> ExitCode {
    env_logger::init_from_env(
        env_logger::Env::default().default_filter_or("warn,kn1012_roborock_matter=info"),
    );
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Roborock Matter: {error:#}");
            ExitCode::FAILURE
        }
    }
}
