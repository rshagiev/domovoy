use super::*;
use rs_matter_cert::r#gen::{CertGenerator, CertType, IssuerDN, SubjectDN, VALID_FOREVER};
use rs_matter_crypto::{SecretKey, TEST_DAC_PRIVKEY, backend::rustcrypto::RustCrypto};
use rs_matter_dm_core::persist::{MemKv, MemKvBlobStore};

const FABRIC: u64 = 0x8134_5678_9abc_def0;
const NODE: u64 = 0x9023_4567_89ab_cdef;
const ROOM_CLUSTER: u32 = 0x150;
const UTC: UtcTime = UtcTime::LastKnown(0);

fn database() -> Result<Connection> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(
        r#"CREATE TABLE matter_fabrics (
            fabric_index INTEGER PRIMARY KEY, pending INTEGER DEFAULT 0,
            fabric_id BLOB, node_id BLOB, compressed_id BLOB, vendor_id INTEGER, label TEXT,
            root_public_key BLOB, root_cert BLOB, vid_statement BLOB, vvsc BLOB
         );
         CREATE TABLE matter_node_identities (
            fabric_index INTEGER PRIMARY KEY, sealed INTEGER DEFAULT 0,
            noc BLOB, icac BLOB, private_key BLOB, ipk BLOB
         );
         CREATE TABLE matter_acl_entries (
            fabric_index INTEGER, privilege INTEGER, auth_mode INTEGER, subjects_json TEXT,
            targets_json TEXT, position INTEGER
         );
         CREATE TABLE matter_group_keys (group_key_set_id INTEGER);
         CREATE TABLE matter_group_key_map (id INTEGER);
         CREATE TABLE matter_group_table (id INTEGER);
         CREATE TABLE matter_groupcast_groups (id INTEGER);
         CREATE TABLE matter_metadata (key TEXT, value INTEGER);
         CREATE TABLE matter_settings (key TEXT, value TEXT);
         INSERT INTO matter_metadata VALUES ('next_fabric_index', 13);
         INSERT INTO matter_settings VALUES
           ('basic_information.unique_id', '1234567890abcdef1234567890abcdef'),
           ('basic_information.node_label', 'Fixture Vacuum'),
           ('basic_information.location', 'XX'),
           ('basic_information.configuration_version', '9');
         INSERT INTO matter_acl_entries VALUES (4, 5, 2, '[18446744060824649729]', NULL, 0);
         INSERT INTO matter_acl_entries VALUES
             (4, 3, 2, '[15]', '[{"endpoint":1,"cluster":336,"deviceType":116}]', 1);"#,
    )?;
    let crypto = RustCrypto::new(StdRng::from_rng(&mut rand::rng()), TEST_DAC_PRIVKEY);
    let root_key = crypto.generate_secret_key()?;
    let node_key = crypto.generate_secret_key()?;
    let mut root_public = CanonPkcPublicKey::new();
    let mut node_public = CanonPkcPublicKey::new();
    root_key.pub_key()?.write_canon(&mut root_public)?;
    node_key.pub_key()?.write_canon(&mut node_public)?;

    let mut root = [0; 2048];
    let root_len = CertGenerator::new(&mut root).generate(
        &crypto,
        CertType::Rcac,
        &[1],
        VALID_FOREVER,
        SubjectDN {
            ca_id: Some(1),
            fabric_id: Some(FABRIC),
            node_id: None,
            cat_ids: &[],
        },
        IssuerDN {
            ca_id: None,
            fabric_id: None,
            is_rcac: false,
        },
        root_public.reference(),
        None,
        &root_key,
    )?;
    let mut noc = [0; 2048];
    let noc_len = CertGenerator::new(&mut noc).generate(
        &crypto,
        CertType::Noc,
        &[2],
        VALID_FOREVER,
        SubjectDN {
            ca_id: None,
            fabric_id: Some(FABRIC),
            node_id: Some(NODE),
            cat_ids: &[],
        },
        IssuerDN {
            ca_id: Some(1),
            fabric_id: Some(FABRIC),
            is_rcac: true,
        },
        node_public.reference(),
        Some(root_public.reference()),
        &root_key,
    )?;
    let compressed = Fabric::compute_compressed_fabric_id(&crypto, root_public.reference(), FABRIC);
    db.execute(
        "INSERT INTO matter_fabrics
            (fabric_index, fabric_id, node_id, compressed_id, vendor_id, label, root_public_key, root_cert)
         VALUES (4, ?1, ?2, ?3, 4660, 'Fixture Home', ?4, ?5)",
        params![
            FABRIC.to_be_bytes(),
            NODE.to_be_bytes(),
            compressed.to_be_bytes(),
            &root_public.reference().access()[..],
            &root[..root_len],
        ],
    )?;
    let mut scalar = rs_matter_crypto::CanonPkcSecretKey::new();
    node_key.write_canon(&mut scalar)?;
    db.execute(
        "INSERT INTO matter_node_identities (fabric_index, noc, private_key, ipk) VALUES (4, ?1, ?2, ?3)",
        params![&noc[..noc_len], &scalar.reference().access()[..], &[0xa5u8; 16]],
    )?;
    Ok(db)
}

#[test]
fn preserves_fabric_index_key_and_scoped_access() -> Result<()> {
    let db = database()?;
    let kv = MemKv::new(MemKvBlobStore::new());
    assert_eq!(import(&db, &kv, UTC)?, 1);
    assert_eq!(
        import_basic_info(&db, &kv)?,
        "1234567890abcdef1234567890abcdef"
    );
    let mut info = BasicInfoSettings::new();
    info.load_persist(&kv)?;
    assert_eq!(info.node_label.as_str(), "Fixture Vacuum");
    assert_eq!(info.configuration_version, 10);
    let mut fabrics = Fabrics::new();
    kv.access(|store, buf| fabrics.load_persist(store, buf))?;
    let fabric = fabrics.fabric(read_index(4)?)?;
    assert!(fabrics.get(read_index(1)?).is_none());
    assert_eq!(fabrics.next_fab_idx().get(), 13);
    assert_eq!(fabric.node_id(), NODE);
    assert_eq!(fabric.fabric_id(), FABRIC);
    assert_eq!(fabric.ipk().epoch_key().access(), &[0xa5u8; 16]);
    let mut expected = AclEntry::new(Some(read_index(4)?), Privilege::OPERATE, AuthMode::Case);
    expected.add_subject(15)?;
    expected.add_target(Target::new(Some(1), Some(ROOM_CLUSTER), Some(116)))?;
    assert_eq!(fabric.acl_iter().nth(1), Some(&expected));
    Ok(())
}

#[test]
fn rejects_key_mismatch_and_unsupported_group_state() -> Result<()> {
    let db = database()?;
    let kv = MemKv::new(MemKvBlobStore::new());
    db.execute("INSERT INTO matter_group_key_map VALUES (1)", [])?;
    assert!(
        import(&db, &kv, UTC)
            .unwrap_err()
            .to_string()
            .contains("group state")
    );
    db.execute("DELETE FROM matter_group_key_map", [])?;
    db.execute(
        "UPDATE matter_node_identities SET private_key = ?1",
        [&TEST_DAC_PRIVKEY.access()[..]],
    )?;
    assert!(
        import(&db, &kv, UTC)
            .unwrap_err()
            .to_string()
            .contains("does not match NOC")
    );
    Ok(())
}
