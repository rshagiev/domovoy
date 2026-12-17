use std::fs::{self, DirBuilder};
use std::num::NonZeroU8;
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, ensure};
use rand::{SeedableRng, rngs::StdRng};
use rs_matter_cert::CertRef;
use rs_matter_crypto::{
    CanonAeadKeyRef, CanonPkcPublicKey, CanonPkcSecretKeyRef, Crypto, PublicKey, SigningSecretKey,
    backend::rustcrypto::RustCrypto,
};
use rs_matter_dm_core::{
    Privilege,
    persist::{DirKvBlobStore, KV_BUF_SIZE, KvBlobStoreAccess, Persist, SharedKvBlobStore},
};
use rs_matter_node_core::{
    acl::{AclEntry, AuthMode, Target},
    basic_info::BasicInfoSettings,
    fabric::{Fabric, FabricPersist, Fabrics},
};
use rs_matter_tlv::TLVElement;
use rs_matter_utils::{cell::RefCell, epoch::UtcTime, sync::blocking::Mutex};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use zeroize::Zeroizing;

struct Identity {
    index: NonZeroU8,
    fabric_id: u64,
    node_id: u64,
    compressed_id: u64,
    vendor: u16,
    label: String,
    root_public_key: Vec<u8>,
    root: Vec<u8>,
    noc: Vec<u8>,
    intermediate: Vec<u8>,
    key: Zeroizing<Vec<u8>>,
    ipk: Zeroizing<Vec<u8>>,
    vid_statement: Option<Vec<u8>>,
    vvsc: Option<Vec<u8>>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LegacyTarget {
    endpoint: Option<u16>,
    cluster: Option<u32>,
    device_type: Option<u32>,
}

fn read_acl(db: &Connection, index: NonZeroU8) -> Result<Vec<AclEntry>> {
    let mut query = db.prepare(
        "SELECT privilege, auth_mode, subjects_json, targets_json
         FROM matter_acl_entries WHERE fabric_index = ?1 ORDER BY position",
    )?;
    let mut rows = query.query(params![index.get()])?;
    let mut acl = Vec::new();
    while let Some(row) = rows.next()? {
        let privilege = Privilege::from_acl_value(row.get(0)?).context("unknown ACL privilege")?;
        let auth = match row.get::<_, u8>(1)? {
            1 => AuthMode::Pase,
            2 => AuthMode::Case,
            3 => AuthMode::Group,
            _ => anyhow::bail!("unknown ACL authentication mode"),
        };
        let subjects: Option<Vec<u64>> = serde_json::from_str(&row.get::<_, String>(2)?)?;
        let targets = row
            .get::<_, Option<String>>(3)?
            .map(|json| serde_json::from_str::<Option<Vec<LegacyTarget>>>(&json))
            .transpose()?
            .flatten();
        let mut entry = AclEntry::new(Some(index), privilege, auth);
        for subject in subjects.into_iter().flatten() {
            entry.add_subject(subject)?;
        }
        for target in targets.into_iter().flatten() {
            entry.add_target(Target::new(
                target.endpoint,
                target.cluster,
                target.device_type,
            ))?;
        }
        acl.push(entry);
    }
    Ok(acl)
}

fn read_index(value: u8) -> Result<NonZeroU8> {
    NonZeroU8::new(value)
        .filter(|index| index.get() <= 254)
        .context("invalid Matter fabric index")
}

fn read_id(bytes: Vec<u8>) -> Result<u64> {
    let bytes: [u8; 8] = bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("invalid Matter ID length"))?;
    Ok(u64::from_be_bytes(bytes))
}

fn validate_identity(crypto: impl Crypto, identity: &Identity, utc: UtcTime) -> Result<()> {
    let root = CertRef::new(TLVElement::new(&identity.root));
    let noc = CertRef::new(TLVElement::new(&identity.noc));
    ensure!(
        root.pubkey()? == identity.root_public_key,
        "root certificate key mismatch"
    );
    let mut public_key = CanonPkcPublicKey::new();
    crypto
        .secret_key(CanonPkcSecretKeyRef::try_from(&identity.key[..])?)?
        .pub_key()?
        .write_canon(&mut public_key)?;
    ensure!(
        public_key.reference().access() == noc.pubkey()?,
        "operational key does not match NOC"
    );
    let mut buf = [0; 2048];
    let chain = noc.verify_chain_start(&crypto, utc);
    if identity.intermediate.is_empty() {
        chain.add_cert(&root, &mut buf)?.finalise(&mut buf)?;
    } else {
        let intermediate = CertRef::new(TLVElement::new(&identity.intermediate));
        chain
            .add_cert(&intermediate, &mut buf)?
            .add_cert(&root, &mut buf)?
            .finalise(&mut buf)?;
    }
    Ok(())
}

fn validate_stored(fabric: &Fabric, identity: &Identity, acl: &[AclEntry]) -> Result<()> {
    ensure!(
        fabric.fab_idx() == identity.index
            && fabric.fabric_id() == identity.fabric_id
            && fabric.node_id() == identity.node_id
            && fabric.compressed_fabric_id() == identity.compressed_id
            && fabric.vendor_id() == identity.vendor
            && fabric.label() == identity.label
            && fabric.root_ca() == identity.root
            && fabric.noc() == identity.noc
            && fabric.icac() == identity.intermediate
            && fabric.vid_verification_statement()
                == identity.vid_statement.as_deref().unwrap_or_default()
            && fabric.vvsc() == identity.vvsc.as_deref().unwrap_or_default()
            && fabric.secret_key().access() == &identity.key[..]
            && fabric.ipk().epoch_key().access() == &identity.ipk[..]
            && fabric.acl_iter().eq(acl),
        "imported Matter fabric differs from the source"
    );
    Ok(())
}

fn import_basic_info(db: &Connection, store: &impl KvBlobStoreAccess) -> Result<String> {
    let setting = |key: &str| -> Result<Option<String>> {
        Ok(db
            .query_row(
                "SELECT value FROM matter_settings WHERE key = ?1",
                [key],
                |row| row.get(0),
            )
            .optional()?)
    };
    let unique_id =
        setting("basic_information.unique_id")?.context("legacy Matter UniqueID missing")?;
    ensure!(
        !unique_id.is_empty() && unique_id.len() <= 32,
        "invalid legacy Matter UniqueID"
    );
    let node_label =
        setting("basic_information.node_label")?.unwrap_or_else(|| "Roborock S7".into());
    let mut info = BasicInfoSettings::new();
    info.node_label
        .push_str(&node_label)
        .map_err(|_| anyhow::anyhow!("invalid legacy Matter NodeLabel"))?;
    if let Some(location) = setting("basic_information.location")? {
        ensure!(
            location.len() == 2 && location.bytes().all(|byte| byte.is_ascii_uppercase()),
            "invalid legacy Matter Location"
        );
        info.set_location(&location);
    }
    let version: u32 = setting("basic_information.configuration_version")?
        .as_deref()
        .unwrap_or("1")
        .parse()?;
    ensure!(version > 0, "invalid legacy Matter ConfigurationVersion");
    // The implementation of the root clusters changed. Existing controllers
    // may keep their cached views of fixed attributes until this increases.
    info.configuration_version = version.saturating_add(1);
    info.store_persist(&mut Persist::strict(store))?;
    let mut loaded = BasicInfoSettings::new();
    loaded.load_persist(store)?;
    ensure!(
        info == loaded,
        "imported Matter BasicInformation differs from the source"
    );
    Ok(unique_id)
}

fn import(db: &Connection, store: impl KvBlobStoreAccess, utc: UtcTime) -> Result<usize> {
    let incompatible: bool = db.query_row(
        "SELECT EXISTS (SELECT 1 FROM matter_fabrics f
          LEFT JOIN matter_node_identities i USING (fabric_index)
          WHERE f.pending != 0 OR i.sealed IS NOT 0)
         OR EXISTS (SELECT 1 FROM matter_group_keys WHERE group_key_set_id != 0)
         OR EXISTS (SELECT 1 FROM matter_group_key_map)
         OR EXISTS (SELECT 1 FROM matter_group_table)
         OR EXISTS (SELECT 1 FROM matter_groupcast_groups)",
        [],
        |row| row.get(0),
    )?;
    ensure!(
        !incompatible,
        "source contains pending, sealed or group state that requires migration support"
    );
    let mut query = db.prepare(
        "SELECT fabric_index, fabric_id, node_id, compressed_id, vendor_id, label,
                root_public_key, root_cert, noc, icac, private_key, ipk, vid_statement, vvsc
         FROM matter_fabrics JOIN matter_node_identities USING (fabric_index)
         ORDER BY fabric_index",
    )?;
    let mut rows = query.query([])?;
    let mut imported = Vec::new();
    let mut fabrics = Fabrics::new();
    let mut persist = FabricPersist::strict(&store);
    while let Some(row) = rows.next()? {
        let identity = Identity {
            index: read_index(row.get(0)?)?,
            fabric_id: read_id(row.get(1)?)?,
            node_id: read_id(row.get(2)?)?,
            compressed_id: read_id(row.get(3)?)?,
            vendor: row.get(4)?,
            label: row.get(5)?,
            root_public_key: row.get(6)?,
            root: row.get(7)?,
            noc: row.get(8)?,
            intermediate: row.get::<_, Option<Vec<u8>>>(9)?.unwrap_or_default(),
            key: Zeroizing::new(row.get(10)?),
            ipk: Zeroizing::new(row.get(11)?),
            vid_statement: row.get(12)?,
            vvsc: row.get(13)?,
        };
        let key = CanonPkcSecretKeyRef::try_from(&identity.key[..])?;
        let crypto = RustCrypto::new(StdRng::from_rng(&mut rand::rng()), key);
        validate_identity(&crypto, &identity, utc)?;
        let acl = read_acl(db, identity.index)?;

        // The previous Matter node may have removed earlier fabrics. Keep gaps
        // in the local indices instead of compacting active fabrics to 1..N.
        persist.store_next_fab_idx(identity.index)?;
        store.access(|kv, buf| fabrics.load_persist(kv, buf))?;
        let fabric = fabrics.add_with_acl(
            &crypto,
            key,
            &identity.root,
            &identity.noc,
            &identity.intermediate,
            Some(CanonAeadKeyRef::try_from(&identity.ipk[..])?),
            identity.vendor,
            acl.iter().cloned().map(Ok),
        )?;
        fabric.set_vid_verification(
            None,
            identity.vid_statement.as_deref(),
            identity.vvsc.as_deref(),
        )?;
        let fabric = fabrics.update_label(identity.index, &identity.label)?;
        validate_stored(fabric, &identity, &acl)?;
        persist.store(fabric)?;
        imported.push((identity, acl));
    }
    ensure!(
        !imported.is_empty(),
        "no existing Matter pairing in the source"
    );
    let next = read_index(db.query_row(
        "SELECT value FROM matter_metadata WHERE key = 'next_fabric_index'",
        [],
        |row| row.get(0),
    )?)?;
    persist.store_next_fab_idx(next)?;
    store.access(|kv, buf| fabrics.load_persist(kv, buf))?;
    ensure!(
        fabrics.iter().count() == imported.len() && fabrics.next_fab_idx() == next,
        "fabric persistence readback failed"
    );
    for (identity, acl) in &imported {
        validate_stored(fabrics.fabric(identity.index)?, identity, acl)?;
    }
    Ok(imported.len())
}

fn run() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [source, destination] = args.as_slice() else {
        anyhow::bail!("usage: kn1012-matter-import <original-matter.db> <new-store-dir | --check>");
    };
    let db = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.execute_batch("PRAGMA query_only = ON; BEGIN")?;

    let matter_epoch = UNIX_EPOCH + std::time::Duration::from_secs(946_684_800);
    let utc = UtcTime::Reliable(
        SystemTime::now()
            .duration_since(matter_epoch)?
            .as_micros()
            .try_into()?,
    );
    let count = if destination == "--check" {
        use rs_matter_dm_core::persist::{MemKv, MemKvBlobStore};
        let store = MemKv::new(MemKvBlobStore::new());
        let count = import(&db, &store, utc)?;
        import_basic_info(&db, &store)?;
        count
    } else {
        let destination = PathBuf::from(destination);
        let parent = destination
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."));
        let staging = tempfile::tempdir_in(parent)?;
        let buf = Mutex::new(RefCell::new([0; KV_BUF_SIZE]));
        let store = SharedKvBlobStore::new(DirKvBlobStore::new(staging.path().to_owned()), &buf);
        let count = import(&db, &store, utc)?;
        let unique_id = import_basic_info(&db, &store)?;
        fs::write(staging.path().join("unique-id"), unique_id)?;
        DirBuilder::new().mode(0o700).create(&destination)?;
        if let Err(error) = fs::rename(staging.path(), &destination) {
            let _ = fs::remove_dir(&destination);
            return Err(error.into());
        }
        count
    };
    println!("Verified {count} operational Matter fabric(s) and their ACL");
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("Matter import failed: {error:#}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests;
