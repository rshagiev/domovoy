use crate::{Error, layout::Role, mapping::Action};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, Command},
    sync::{Mutex, watch},
    time::{Instant, timeout},
};

type Update = watch::Receiver<Option<Arc<Value>>>;

const FRESH: Duration = Duration::from_secs(10);
const RETRY: Duration = Duration::from_secs(5);
const SESSION_AGE: Duration = Duration::from_secs(300);

enum Session {
    Aircon(kn1012_aircon::Session),
    Purifier(kn1012_purifier::Session),
}

#[derive(Default)]
struct Local {
    session: Option<(Instant, Session)>,
}

impl Local {
    fn request(
        &mut self,
        role: Role,
        action: &str,
        changes: Option<Value>,
    ) -> Result<Value, Error> {
        // Taking the session drops it on every error. Writes always re-read the
        // profile, open a fresh session and verify state, with no command replay.
        let saved = self.session.take();
        let (opened, mut session) = match saved {
            Some(pair) if action == "status" && pair.0.elapsed() < SESSION_AGE => pair,
            _ => (
                Instant::now(),
                match role {
                    Role::Aircon => Session::Aircon(kn1012_aircon::Session::connect()?),
                    Role::Purifier => Session::Purifier(kn1012_purifier::Session::connect()?),
                    Role::Exit => return Err("exit scene has no climate session".into()),
                },
            ),
        };
        let status = match (&mut session, action, changes) {
            (Session::Aircon(ac), "status", None) => serde_json::to_value(ac.status()?)?,
            (Session::Aircon(ac), "set", Some(change)) => {
                serde_json::to_value(ac.set(serde_json::from_value(change)?)?)?
            }
            (Session::Purifier(p), action, None) => Value::Object(p.execute(action)?),
            _ => return Err("unsupported device action".into()),
        };
        self.session = Some((opened, session));
        Ok(status)
    }
}

enum Endpoint {
    Native(Arc<Mutex<Local>>),
    Script(PathBuf),
}

impl Endpoint {
    fn script(&self) -> Result<&Path, Error> {
        match self {
            Self::Script(path) => Ok(path),
            Self::Native(_) => Err("expected script endpoint".into()),
        }
    }
}

enum Sample {
    Ready(Instant, Arc<Value>),
    Failed(Instant),
}

fn poll_interval(status: Option<&Value>, failures: u32) -> Duration {
    let seconds = match status {
        Some(s) if s["power"] == false || s["power"] == 0 => 60,
        Some(_) => 30,
        None => 15 << failures.saturating_sub(1).min(3),
    };
    Duration::from_secs(seconds)
}

pub struct Devices {
    aircon: Arc<Driver>,
    purifier: Arc<Driver>,
    exit: Arc<Driver>,
}

impl Devices {
    pub fn system() -> Self {
        let local = || Endpoint::Native(Arc::default());
        Self::new(
            local(),
            local(),
            "/opt/homebridge/exit-scene/kn1012-exit-scene".into(),
        )
    }

    pub fn fixture(path: &Path) -> Self {
        Self::new(
            Endpoint::Script(path.join("aircon")),
            Endpoint::Script(path.join("purifier")),
            path.join("exit"),
        )
    }

    fn new(aircon: Endpoint, purifier: Endpoint, exit: PathBuf) -> Self {
        let input = |role, endpoint| {
            Arc::new(Driver {
                role,
                endpoint,
                cache: Mutex::new(None),
                exit: Mutex::new(None),
                updates: watch::channel(None).0,
            })
        };
        Self {
            aircon: input(Role::Aircon, aircon),
            purifier: input(Role::Purifier, purifier),
            exit: input(Role::Exit, Endpoint::Script(exit)),
        }
    }

    pub fn driver(&self, role: Role) -> Arc<Driver> {
        match role {
            Role::Aircon => self.aircon.clone(),
            Role::Purifier => self.purifier.clone(),
            Role::Exit => self.exit.clone(),
        }
    }

    pub async fn check(&self) -> Result<(), Error> {
        self.aircon.read().await?;
        self.purifier.read().await?;
        let status = timeout(
            Duration::from_secs(12),
            Command::new(self.exit.endpoint.script()?)
                .arg("check")
                .kill_on_drop(true)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .status(),
        )
        .await??;
        if !status.success() {
            return Err("exit scene dry run failed".into());
        }
        Ok(())
    }
}

pub struct Driver {
    role: Role,
    endpoint: Endpoint,
    cache: Mutex<Option<Sample>>,
    exit: Mutex<Option<ExitWorker>>,
    updates: watch::Sender<Option<Arc<Value>>>,
}

impl Driver {
    pub fn subscribe(&self) -> Update {
        self.updates.subscribe()
    }

    pub fn poll(self: &Arc<Self>) {
        if self.role == Role::Exit {
            return;
        }
        let driver = self.clone();
        tokio::spawn(async move {
            let mut failures = 0u32;
            loop {
                let status = driver.read().await.ok();
                failures = if status.is_some() {
                    0
                } else {
                    failures.saturating_add(1)
                };
                tokio::time::sleep(poll_interval(status.as_deref(), failures)).await;
            }
        });
    }

    pub async fn read(&self) -> Result<Arc<Value>, Error> {
        if self.role == Role::Exit {
            return Ok(self
                .updates
                .borrow()
                .clone()
                .unwrap_or_else(|| Arc::new(json!({"on":false}))));
        }
        let mut guard = self.cache.lock().await;
        match &*guard {
            Some(Sample::Ready(last, status)) if last.elapsed() < FRESH => {
                return Ok(status.clone());
            }
            Some(Sample::Failed(last)) if last.elapsed() < RETRY => {
                return Err("device temporarily unavailable".into());
            }
            _ => {}
        }
        let result = self.request("status", None).await;
        *guard = Some(match &result {
            Ok(status) => Sample::Ready(Instant::now(), status.clone()),
            Err(_) => Sample::Failed(Instant::now()),
        });
        result
    }

    pub async fn write(&self, action: Action) -> Result<(), Error> {
        let mut guard = self.cache.lock().await;
        *guard = None;
        let result = match action {
            Action::Purifier(action) => self.request(&action, None).await,
            Action::Aircon(changes) => self.request("set", Some(changes)).await,
            Action::Exit(on) => return self.set_exit(on).await,
        };
        match result {
            Ok(status) => {
                *guard = Some(Sample::Ready(Instant::now(), status));
                Ok(())
            }
            Err(error) => {
                *guard = Some(Sample::Failed(Instant::now()));
                Err(error)
            }
        }
    }

    async fn request(&self, action: &str, changes: Option<Value>) -> Result<Arc<Value>, Error> {
        let api = async {
            if let Endpoint::Native(local) = &self.endpoint {
                // A cancelled or timed-out UDP call can still be running. Hold
                // the per-device permit on the worker, never queue a duplicate.
                let mut local = local.clone().try_lock_owned()?;
                let role = self.role;
                let action = action.to_owned();
                let mut job = tokio::task::JoinSet::new();
                job.spawn_blocking(move || local.request(role, &action, changes));
                let status = job.join_next().await.ok_or("device task missing")???;
                return Ok(Arc::new(status));
            }
            let mut child = Command::new(self.endpoint.script()?)
                .arg(action)
                .kill_on_drop(true)
                .stdin(if changes.is_some() {
                    Stdio::piped()
                } else {
                    Stdio::null()
                })
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .spawn()?;
            if let Some(changes) = changes {
                let mut input = child
                    .stdin
                    .take()
                    .ok_or("could not open local device input")?;
                input.write_all(changes.to_string().as_bytes()).await?;
            }
            let response = child.wait_with_output().await?;
            if !response.status.success() {
                return Err("local device driver failed".into());
            }
            let output: Value = serde_json::from_slice(&response.stdout)?;
            let key = if self.role == Role::Purifier {
                "status"
            } else {
                "state"
            };
            let status = output
                .get(key)
                .filter(|status| output["ok"] == true && status.is_object())
                .ok_or("missing local device status")?
                .clone();
            Ok::<_, Error>(Arc::new(status))
        };
        let status = timeout(Duration::from_secs(11), api).await??;
        self.updates.send_if_modified(|latest| {
            if latest.as_ref() == Some(&status) {
                return false;
            }
            *latest = Some(status.clone());
            true
        });
        Ok(status)
    }

    async fn set_exit(&self, on: bool) -> Result<(), Error> {
        let mut process = self.exit.lock().await;
        if process
            .as_mut()
            .is_some_and(|worker| !matches!(worker.process.try_wait(), Ok(None)))
        {
            *process = None;
        }
        if process.is_none() {
            if !on {
                return Ok(());
            }
            *process = Some(ExitWorker::new(
                self.endpoint.script()?,
                self.updates.clone(),
            )?);
        }
        let result = process.as_mut().expect("exit worker exists").set(on).await;
        if result.is_err() {
            *process = None;
            self.updates
                .send_replace(Some(Arc::new(json!({"on":false}))));
        }
        result
    }
}

struct ExitWorker {
    process: Child,
    input: ChildStdin,
    ack: watch::Receiver<Option<u32>>,
    next: u32,
    reader: tokio::task::JoinHandle<()>,
}

impl Drop for ExitWorker {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

impl ExitWorker {
    fn new(path: &Path, updates: watch::Sender<Option<Arc<Value>>>) -> Result<Self, Error> {
        let mut process = Command::new(path)
            .arg("worker")
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
        let input = process
            .stdin
            .take()
            .ok_or("exit worker input unavailable")?;
        let output = process
            .stdout
            .take()
            .ok_or("exit worker output unavailable")?;
        let (sender, ack) = watch::channel(None);
        let reader = tokio::spawn(async move {
            let mut lines = BufReader::new(output).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Some((id, state)) = line.split_once(' ') else {
                    continue;
                };
                let Ok(id) = id.parse::<u32>() else { continue };
                let on = match state {
                    "on" => true,
                    "off" => false,
                    _ => continue,
                };
                updates.send_replace(Some(Arc::new(json!({"on":on}))));
                if id != 0 {
                    sender.send_replace(Some(id));
                }
            }
            updates.send_replace(Some(Arc::new(json!({"on":false}))));
        });
        Ok(Self {
            process,
            input,
            ack,
            next: 1,
            reader,
        })
    }

    async fn set(&mut self, on: bool) -> Result<(), Error> {
        let id = self.next;
        self.next = self.next.checked_add(1).unwrap_or(1);
        let request = format!("{id} {}\n", if on { "on" } else { "off" });
        timeout(Duration::from_secs(2), async {
            self.input.write_all(request.as_bytes()).await?;
            self.input.flush().await?;
            self.ack.wait_for(|value| *value == Some(id)).await?;
            Ok::<_, Error>(())
        })
        .await??;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    fn script(path: &Path, body: &str) {
        fs::write(
            path,
            format!("#!/bin/sh\nset -eu\ncd \"$(dirname \"$0\")\"\n{body}\n"),
        )
        .unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[tokio::test]
    async fn outage_is_coalesced_without_masking_recovery_or_blocking_neighbors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        script(
            &path.join("aircon"),
            r#"
            echo call >> calls
            if ! test -f online; then
                while ! test -f release; do sleep 0.02; done
                exit 1
            fi
            echo '{"ok":true,"state":{"power":1}}'
        "#,
        );
        script(
            &path.join("purifier"),
            r#"echo '{"ok":true,"status":{"power":false}}'"#,
        );
        let devices = Devices::fixture(path);
        let ac = devices.aircon.clone();
        let first = tokio::spawn(async move { ac.read().await });
        timeout(Duration::from_secs(3), async {
            while !path.join("calls").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert_eq!(devices.purifier.read().await.unwrap()["power"], false);
        })
        .await
        .unwrap();
        assert!(!first.is_finished());
        fs::write(path.join("release"), "").unwrap();
        assert!(first.await.unwrap().is_err());
        let ac = devices.aircon;
        fs::write(path.join("online"), "").unwrap();
        for _ in 1..28 {
            assert!(ac.read().await.is_err());
        }
        assert_eq!(
            fs::read_to_string(path.join("calls"))
                .unwrap()
                .lines()
                .count(),
            1
        );
        *ac.cache.lock().await = Some(Sample::Failed(Instant::now() - RETRY));
        let reads = futures::future::join_all((0..28).map(|_| ac.read())).await;
        assert!(reads.into_iter().all(|r| r.unwrap()["power"] == 1));
        assert_eq!(
            fs::read_to_string(path.join("calls"))
                .unwrap()
                .lines()
                .count(),
            2
        );
    }

    #[tokio::test]
    async fn outstanding_native_operation_rejects_another_request() {
        let devices = Devices::system();
        let Endpoint::Native(local) = &devices.aircon.endpoint else {
            panic!()
        };
        let _busy = local.lock().await;
        let error = devices.aircon.read().await.unwrap_err();
        assert!(error.is::<tokio::sync::TryLockError>());
        assert!(devices.aircon.updates.borrow().is_none());
    }

    #[test]
    fn background_polling_is_bounded() {
        for off in [json!({"power":0}), json!({"power":false})] {
            assert_eq!(poll_interval(Some(&off), 0).as_secs(), 60);
        }
        assert_eq!(poll_interval(Some(&json!({"power":1})), 0).as_secs(), 30);
        assert_eq!(
            [1, 2, 3, 4, u32::MAX].map(|n| poll_interval(None, n).as_secs()),
            [15, 30, 60, 120, 120]
        );
    }
}
