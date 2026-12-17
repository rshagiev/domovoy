#[tokio::main(flavor = "current_thread")]
async fn main() {
    if let Err(error) = ufanet_fcm::run().await {
        eprintln!("Ufanet Rust FCM receiver failed: {error}");
        std::process::exit(1);
    }
}
