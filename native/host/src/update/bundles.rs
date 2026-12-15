//! The running hub is the compatibility boundary. A channel change takes effect
//! when the guard boots that build, never by borrowing pins from an untried build.
use super::{fleet, svc, tsci};
use crate::{files::kicad, hub::Hub, solidcraft};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};

pub async fn enabled(hub: &Hub) -> bool {
    !cfg!(test)
        && !svc::off()
        && !crate::guard::safe()
        && std::env::var_os("BACKPLANE_NO_AUTO_UPGRADE").is_none()
        && fleet::silent_app_on(
            &hub.setting(fleet::SETTING_SILENT_APP)
                .await
                .unwrap_or_default(),
        )
}

/// Separate from the app's last check. Even a package-managed Backplane can
/// own tools. A new process always checks, including after guard rollback.
#[derive(Default)]
pub struct Schedule(Mutex<u64>);

impl Schedule {
    pub(super) fn claim(&self, now: u64) -> bool {
        let mut last = self.0.lock().unwrap();
        if !svc::due(now, *last) {
            return false;
        }
        *last = now;
        true
    }

    pub fn check(&self, hub: &Arc<Hub>, now: u64) {
        if !self.claim(now) {
            return;
        }
        let h = hub.clone();
        tokio::spawn(async move {
            if !enabled(&h).await {
                return;
            }
            // A slow or unreachable feed must not delay another tool.
            tokio::join!(
                kicad::pins::check_for_upgrade(&h),
                solidcraft::runtime::upgrade(&h),
                solidcraft::web::upgrade(&h),
                tsci::refresh(&h, false),
            );
        });
    }
}

/// Only complete, validated version directories reach discovery. A pending
/// version is durable on disk but invisible to this process until idle. On
/// restart the hold disappears, with no journal to replay or old tree to move.
static HELD: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Default::default);

pub fn visible(dir: &Path) -> bool {
    !HELD.lock().unwrap().contains(dir)
}

pub struct Hold(PathBuf);
impl Hold {
    pub fn new(dir: PathBuf) -> Result<Self, String> {
        let mut held = HELD.lock().unwrap();
        if dir.try_exists().map_err(|e| e.to_string())? || !held.insert(dir.clone()) {
            return Err(format!(
                "Keeping the existing installation in {}",
                dir.display()
            ));
        }
        Ok(Self(dir))
    }

    pub async fn wait(&self, mut busy: impl AsyncFnMut() -> bool) {
        while busy().await {
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    }
}
impl Drop for Hold {
    fn drop(&mut self) {
        HELD.lock().unwrap().remove(&self.0);
    }
}

/// Keep a second hub (notably a Windows home sharing LOCALAPPDATA) away
/// from the same partial download. A process exit releases the OS lock.
pub struct InstallerLock(fs::File);
impl Drop for InstallerLock {
    fn drop(&mut self) {
        // Another thread can fork between locking and close. Release the
        // lock explicitly even if that child has not reached exec yet.
        let _ = self.0.unlock();
    }
}

pub fn lock(parent: &Path) -> Result<InstallerLock, String> {
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(parent.join(".install.lock"))
        .map_err(|e| e.to_string())?;
    file.try_lock()
        .map_err(|e| format!("Could not lock the installer: {e}"))?;
    Ok(InstallerLock(file))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_pass_per_hour_but_always_on_restart() {
        let schedule = Schedule::default();
        assert!(schedule.claim(1_000));
        assert!(!schedule.claim(1_000));
        assert!(!schedule.claim(4_599));
        assert!(schedule.claim(4_600));
        assert!(Schedule::default().claim(4_601));
        assert!(schedule.claim(500));
    }

    #[test]
    fn lock_is_exclusive_and_released_on_failure() {
        let home = crate::plat::tmp::dir("bundle-lock");
        let held = lock(&home).unwrap();
        assert!(lock(&home).is_err());
        drop(held);
        assert!(lock(&home).is_ok());
    }

    #[tokio::test]
    async fn active_solidcraft_keeps_its_old_tree_until_idle() {
        let home = crate::plat::tmp::dir("sc-hold");
        let base = home.join("solidcraft");
        let old = base.join("0.9.0");
        let new = base.join("0.10.0");
        let discover = || {
            solidcraft::runtime::find_in(None, &base, &[], false)
                .cli
                .unwrap()
        };
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("solidcraft-cli"), "old").unwrap();
        let gate = Hold::new(new.clone()).unwrap();
        assert!(Hold::new(new.clone()).is_err());
        fs::create_dir_all(&new).unwrap();
        fs::write(new.join("solidcraft-cli"), "new").unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(10), gate.wait(async || true))
                .await
                .is_err()
        );
        assert_eq!(discover(), old.join("solidcraft-cli"));
        gate.wait(async || false).await;
        drop(gate);
        assert_eq!(discover(), new.join("solidcraft-cli"));
        assert_eq!(
            fs::read_to_string(old.join("solidcraft-cli")).unwrap(),
            "old"
        );
        assert!(Hold::new(new).is_err());
    }
}
