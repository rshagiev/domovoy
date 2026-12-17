use crate::media::CameraSource;
use hyper::body::Bytes;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const LIMIT: u64 = 2 * 1024 * 1024;
const TTL: Duration = Duration::from_secs(3);
type Error = Box<dyn std::error::Error + Send + Sync>;

#[derive(Deserialize)]
struct Request {
    aid: u64,
    #[serde(rename = "resource-type")]
    resource: String,
    #[serde(rename = "image-width")]
    width: u16,
    #[serde(rename = "image-height")]
    height: u16,
}

struct Snapshot {
    url: String,
    cache: Arc<Mutex<Option<(Instant, Bytes)>>>,
}

pub struct Snapshots {
    relay: ureq::Agent,
    cameras: BTreeMap<u64, Snapshot>,
}

impl Snapshots {
    pub fn new(cameras: &BTreeMap<u64, CameraSource>) -> Self {
        let relay = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_millis(7500)))
            .build()
            .into();
        let cameras = cameras
            .iter()
            .map(|(aid, camera)| {
                (
                    *aid,
                    Snapshot {
                        url: camera.jpeg_url(),
                        cache: Arc::default(),
                    },
                )
            })
            .collect();
        Self { relay, cameras }
    }

    // Call on a blocking worker. The provider already supplies a downscaled JPEG.
    pub fn get(&self, payload: &[u8]) -> Result<Bytes, Error> {
        let request: Request = serde_json::from_slice(payload)?;
        if request.resource != "image"
            || !(1..=4096).contains(&request.width)
            || !(1..=4096).contains(&request.height)
        {
            return Err("invalid HomeKit photo request".into());
        }
        let camera = self
            .cameras
            .get(&request.aid)
            .ok_or("unknown HomeKit camera")?;
        let mut cache = camera
            .cache
            .lock()
            .map_err(|_| "camera photo cache unavailable")?;
        if let Some((sampled, jpeg)) = &*cache
            && sampled.elapsed() < TTL
        {
            return Ok(jpeg.clone());
        }

        *cache = None;
        let mut response = self.relay.get(&camera.url).call()?;
        if response.status() != 200
            || response
                .headers()
                .get("content-type")
                .is_none_or(|value| value != "image/jpeg")
        {
            return Err("Ufanet did not return a JPEG".into());
        }
        let jpeg = response
            .body_mut()
            .with_config()
            .limit(LIMIT)
            .read_to_vec()?;
        if !jpeg.starts_with(b"\xff\xd8\xff") || !jpeg.ends_with(b"\xff\xd9") {
            return Err("invalid Ufanet JPEG".into());
        }
        let jpeg = Bytes::from(jpeg);
        // Keep only small previews. A delayed cleanup never holds a JPEG or
        // contends with a blocking fetch for a newer generation.
        if jpeg.len() <= 256 * 1024 {
            let sampled = Instant::now();
            *cache = Some((sampled, jpeg.clone()));
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                let slot = Arc::downgrade(&camera.cache);
                handle.spawn(async move {
                    tokio::time::sleep(TTL).await;
                    if let Some(slot) = slot.upgrade()
                        && let Ok(mut entry) = slot.try_lock()
                        && matches!(entry.as_ref(), Some((stamp, _)) if *stamp == sampled)
                    {
                        *entry = None;
                    }
                });
            }
        }
        Ok(jpeg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };

    #[tokio::test(flavor = "current_thread")]
    async fn routes_the_paired_camera_and_reuses_its_jpeg() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(1)))
                .unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                socket.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            assert!(request.starts_with(b"GET /camera/aabbccddeeff/snapshot.jpg HTTP/1.1\r\n"));
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nContent-Type: image/jpeg\r\nConnection: close\r\n\r\n\xff\xd8\xff\xff\xd9").unwrap();
        });
        let photos = Snapshots::new(&BTreeMap::from([(
            2,
            CameraSource::new(port, "aabbccddeeff", None).unwrap(),
        )]));
        assert!(
            photos
                .get(br#"{"aid":3,"resource-type":"image","image-width":320,"image-height":200}"#)
                .is_err()
        );
        let request = br#"{"aid":2,"resource-type":"image","image-width":320,"image-height":200}"#;
        let jpeg = photos.get(request).unwrap();
        assert_eq!(&jpeg[..], b"\xff\xd8\xff\xff\xd9");
        server.join().unwrap();
        assert_eq!(jpeg.as_ptr(), photos.get(request).unwrap().as_ptr());
        tokio::time::timeout(TTL + Duration::from_secs(2), async {
            while photos.cameras[&2].cache.lock().unwrap().is_some() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }).await.expect("preview should expire even without another request");
    }
}
