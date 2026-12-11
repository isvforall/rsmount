//! UDisks2 over D-Bus.
//!
//! zbus 6 has no blocking API. The TUI is synchronous, so every D-Bus operation
//! is an `async fn` in this file, and `Bus` is its synchronous face: each method
//! runs one whole operation to completion with `zbus::block_on`.
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    os::unix::ffi::OsStringExt,
    path::PathBuf,
};
use zbus::{
    Connection, OwnedObjectPath, OwnedVariant, Variant, block_on, proxy, proxy::CacheProperties,
};

pub type Res<T> = zbus::Result<T>;

const SVC: &str = "org.freedesktop.UDisks2";
const FS_IF: &str = "org.freedesktop.UDisks2.Filesystem";
const ENC_IF: &str = "org.freedesktop.UDisks2.Encrypted";
const BLOCK_IF: &str = "org.freedesktop.UDisks2.Block";

#[proxy(
    interface = "org.freedesktop.UDisks2.Manager",
    default_service = "org.freedesktop.UDisks2",
    default_path = "/org/freedesktop/UDisks2/Manager"
)]
trait Manager {
    fn resolve_device(
        &self,
        devspec: HashMap<&str, Variant<'_>>,
        options: HashMap<&str, Variant<'_>>,
    ) -> zbus::Result<Vec<OwnedObjectPath>>;
}

#[proxy(
    interface = "org.freedesktop.UDisks2.Block",
    default_service = "org.freedesktop.UDisks2"
)]
trait Block {
    #[zbus(property)]
    fn drive(&self) -> zbus::Result<OwnedObjectPath>;
}

#[proxy(
    interface = "org.freedesktop.UDisks2.Filesystem",
    default_service = "org.freedesktop.UDisks2"
)]
trait Filesystem {
    fn mount(&self, options: HashMap<&str, Variant<'_>>) -> zbus::Result<String>;
    fn unmount(&self, options: HashMap<&str, Variant<'_>>) -> zbus::Result<()>;
    #[zbus(property)]
    fn mount_points(&self) -> zbus::Result<Vec<Vec<u8>>>;
}

#[proxy(
    interface = "org.freedesktop.UDisks2.Encrypted",
    default_service = "org.freedesktop.UDisks2"
)]
trait Encrypted {
    fn unlock(
        &self,
        passphrase: &str,
        options: HashMap<&str, Variant<'_>>,
    ) -> zbus::Result<OwnedObjectPath>;
    fn lock(&self, options: HashMap<&str, Variant<'_>>) -> zbus::Result<()>;
    #[zbus(property)]
    fn cleartext_device(&self) -> zbus::Result<OwnedObjectPath>;
}

#[proxy(
    interface = "org.freedesktop.UDisks2.Drive",
    default_service = "org.freedesktop.UDisks2"
)]
trait Drive {
    fn eject(&self, options: HashMap<&str, Variant<'_>>) -> zbus::Result<()>;
    fn power_off(&self, options: HashMap<&str, Variant<'_>>) -> zbus::Result<()>;
    #[zbus(property)]
    fn can_power_off(&self) -> zbus::Result<bool>;
}

// Property caching off: one-shot reads must not go stale after a mount.
// Only usable inside an `async fn`.
macro_rules! proxy_at {
    ($ty:ident, $c:expr, $p:expr) => {
        $ty::builder($c)
            .path($p.clone())
            .cache_properties(CacheProperties::No)
            .build()
            .await?
    };
}

fn none<'a>() -> HashMap<&'a str, Variant<'a>> {
    HashMap::new()
}

/// Connection to the system bus, used from synchronous code. Cheap to clone.
/// Every method blocks until its D-Bus operation has finished.
#[derive(Clone)]
pub struct Bus(Connection);

impl Bus {
    pub fn system() -> Res<Self> {
        block_on(Connection::system()).map(Self)
    }

    pub fn list_devices(&self) -> Res<Vec<Device>> {
        block_on(list_devices(&self.0))
    }

    /// Mount; for a locked LUKS container, unlock first (needs the passphrase).
    pub fn mount_device(&self, d: &Device, passphrase: Option<&str>) -> Res<PathBuf> {
        block_on(mount_device(&self.0, d, passphrase))
    }

    /// Unmount; a LUKS container is also locked again. Returns the old
    /// mountpoint (for hooks), since it is gone afterwards.
    pub fn unmount_device(&self, d: &Device) -> Res<Option<PathBuf>> {
        block_on(unmount_device(&self.0, d))
    }

    /// Unmount everything on the drive, lock LUKS containers, then power off
    /// (or eject if the drive cannot power off).
    pub fn power_off(&self, dev: &str) -> Res<()> {
        block_on(power_off(&self.0, dev))
    }
}

/// "/dev/sdb1" -> "/org/freedesktop/UDisks2/block_devices/sdb1"
async fn resolve(c: &Connection, dev: &str) -> Res<OwnedObjectPath> {
    let devspec = HashMap::from([("path", Variant::from(dev))]);
    ManagerProxy::new(c)
        .await?
        .resolve_device(devspec, none())
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| zbus::Error::Failure(format!("{dev}: not known to UDisks2")))
}

async fn mount_obj(c: &Connection, obj: &OwnedObjectPath) -> Res<PathBuf> {
    Ok(PathBuf::from(
        proxy_at!(FilesystemProxy, c, obj).mount(none()).await?,
    ))
}

async fn unlock_obj(
    c: &Connection,
    obj: &OwnedObjectPath,
    passphrase: &str,
) -> Res<OwnedObjectPath> {
    proxy_at!(EncryptedProxy, c, obj)
        .unlock(passphrase, none())
        .await
}

async fn mount_points_obj(c: &Connection, obj: &OwnedObjectPath) -> Res<Vec<PathBuf>> {
    Ok(proxy_at!(FilesystemProxy, c, obj)
        .mount_points()
        .await?
        .into_iter()
        .map(|mut b| {
            while b.last() == Some(&0) {
                b.pop(); // NUL-terminated byte arrays
            }
            PathBuf::from(OsString::from_vec(b))
        })
        .collect())
}

async fn blocks_of_drive(
    c: &Connection,
    drive: &OwnedObjectPath,
) -> Res<Vec<(OwnedObjectPath, HashSet<String>)>> {
    let om = zbus::fdo::ObjectManagerProxy::builder(c)
        .destination(SVC)
        .path("/org/freedesktop/UDisks2")
        .build()
        .await?;
    let mut out = vec![];
    for (path, ifaces) in om.get_managed_objects().await? {
        let names: HashSet<String> = ifaces.keys().map(|k| k.to_string()).collect();
        if names.contains(BLOCK_IF) && proxy_at!(BlockProxy, c, path).drive().await? == *drive {
            out.push((path, names));
        }
    }
    Ok(out)
}

async fn power_off(c: &Connection, dev: &str) -> Res<()> {
    let blk = resolve(c, dev).await?;
    let drive = proxy_at!(BlockProxy, c, blk).drive().await?;
    if drive.as_str() == "/" {
        return Err(zbus::Error::Failure(format!("{dev} has no drive")));
    }
    for (obj, ifaces) in blocks_of_drive(c, &drive).await? {
        if ifaces.contains(ENC_IF) {
            let enc = proxy_at!(EncryptedProxy, c, obj);
            let clear = enc.cleartext_device().await?;
            if clear.as_str() != "/" {
                // "/" means locked
                if !mount_points_obj(c, &clear).await?.is_empty() {
                    proxy_at!(FilesystemProxy, c, clear).unmount(none()).await?;
                }
                enc.lock(none()).await?;
            }
        }
        if ifaces.contains(FS_IF) && !mount_points_obj(c, &obj).await?.is_empty() {
            proxy_at!(FilesystemProxy, c, obj).unmount(none()).await?;
        }
    }
    let d = proxy_at!(DriveProxy, c, drive);
    if d.can_power_off().await? {
        d.power_off(none()).await
    } else {
        d.eject(none()).await
    }
}

// ---------------------------------------------------------------------------
// Device model
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Kind {
    Removable,
    Optical,
    Internal,
}

#[derive(Clone, Debug)]
pub struct Device {
    pub obj: OwnedObjectPath,
    /// e.g. "/dev/sdb1"
    pub dev: String,
    pub label: String,
    pub fstype: String,
    pub size: u64,
    pub kind: Kind,
    /// "Vendor Model" of the underlying drive, if known.
    pub drive: String,
    pub encrypted: bool,
    /// Object of the unlocked (cleartext) device, for LUKS containers.
    pub cleartext: Option<OwnedObjectPath>,
    pub mountpoints: Vec<PathBuf>,
}

impl Device {
    pub fn is_mounted(&self) -> bool {
        !self.mountpoints.is_empty()
    }
    pub fn needs_unlock(&self) -> bool {
        self.encrypted && self.cleartext.is_none()
    }
    pub fn short(&self) -> &str {
        self.dev.rsplit('/').next().unwrap_or(&self.dev)
    }
    pub fn mountpoint(&self) -> Option<String> {
        self.mountpoints
            .first()
            .map(|p| p.to_string_lossy().into_owned())
    }
    pub fn info_lines(&self) -> Vec<String> {
        let mut v = vec![
            format!("Device:      {}", self.dev),
            format!(
                "Label:       {}",
                if self.label.is_empty() {
                    "-"
                } else {
                    &self.label
                }
            ),
            format!(
                "Filesystem:  {}",
                if self.fstype.is_empty() {
                    "-"
                } else {
                    &self.fstype
                }
            ),
            format!("Size:        {}", human(self.size)),
            format!(
                "Drive:       {}",
                if self.drive.is_empty() {
                    "-"
                } else {
                    &self.drive
                }
            ),
        ];
        if self.encrypted {
            v.push(format!(
                "Encrypted:   yes ({})",
                if self.cleartext.is_some() {
                    "unlocked"
                } else {
                    "locked"
                }
            ));
        }
        if self.mountpoints.is_empty() {
            v.push("Mounted:     no".into());
        } else {
            for (i, m) in self.mountpoints.iter().enumerate() {
                v.push(format!(
                    "{:<13}{}",
                    if i == 0 { "Mounted at:" } else { "" },
                    m.display()
                ));
            }
        }
        v
    }
}

pub fn human(n: u64) -> String {
    const U: [&str; 5] = ["B", "K", "M", "G", "T"];
    let (mut v, mut i) = (n as f64, 0);
    while v >= 1024.0 && i < 4 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n}B")
    } else {
        format!("{v:.1}{}", U[i])
    }
}

type Props = HashMap<String, OwnedVariant>;

fn prop<T: TryFrom<OwnedVariant>>(p: &Props, k: &str) -> Option<T> {
    p.get(k)?.try_clone().ok().and_then(|v| T::try_from(v).ok())
}

fn trim_nul(mut b: Vec<u8>) -> Vec<u8> {
    while b.last() == Some(&0) {
        b.pop();
    }
    b
}

fn bytes_to_string(b: Vec<u8>) -> String {
    String::from_utf8_lossy(&trim_nul(b)).into_owned()
}

/// One D-Bus round trip: lists mountable block devices, grouped
/// Removable -> Optical -> Internal. Unlocked LUKS containers absorb their
/// cleartext device, so an encrypted volume is a single entry.
async fn list_devices(c: &Connection) -> Res<Vec<Device>> {
    let om = zbus::fdo::ObjectManagerProxy::builder(c)
        .destination(SVC)
        .path("/org/freedesktop/UDisks2")
        .build()
        .await?;
    let objs = om.get_managed_objects().await?;

    let index: HashMap<&OwnedObjectPath, HashMap<&str, &Props>> = objs
        .iter()
        .map(|(p, ifs)| (p, ifs.iter().map(|(k, v)| (k.as_str(), v)).collect()))
        .collect();

    // backing container -> cleartext object
    let mut clear_of: HashMap<OwnedObjectPath, OwnedObjectPath> = HashMap::new();
    for (path, ifs) in &index {
        if let Some(b) = ifs.get(BLOCK_IF)
            && let Some(backing) = prop::<OwnedObjectPath>(b, "CryptoBackingDevice")
            && backing.as_str() != "/"
        {
            clear_of.insert(backing, (*path).clone());
        }
    }

    let mps = |ifs: &HashMap<&str, &Props>| -> Vec<PathBuf> {
        ifs.get(FS_IF)
            .and_then(|f| prop::<Vec<Vec<u8>>>(f, "MountPoints"))
            .unwrap_or_default()
            .into_iter()
            .map(|b| PathBuf::from(OsString::from_vec(trim_nul(b))))
            .collect()
    };

    let mut out = vec![];
    for (path, ifs) in &index {
        let Some(blk) = ifs.get(BLOCK_IF) else {
            continue;
        };
        if prop::<bool>(blk, "HintIgnore") == Some(true) {
            continue;
        }
        let encrypted = ifs.contains_key(ENC_IF);
        if !encrypted && !ifs.contains_key(FS_IF) {
            continue;
        }
        // a cleartext device: shown via its container
        if prop::<OwnedObjectPath>(blk, "CryptoBackingDevice").is_some_and(|b| b.as_str() != "/") {
            continue;
        }

        let cleartext = clear_of.get(*path).cloned();
        let clear_ifs = cleartext.as_ref().and_then(|p| index.get(p));
        let clear_blk = clear_ifs.and_then(|i| i.get(BLOCK_IF));

        let mut label: String = prop(blk, "IdLabel").unwrap_or_default();
        let mut fstype: String = prop(blk, "IdType").unwrap_or_default();
        let mut mountpoints = mps(ifs);
        if let (Some(ci), Some(cb)) = (clear_ifs, clear_blk) {
            let cl: String = prop(cb, "IdLabel").unwrap_or_default();
            if !cl.is_empty() {
                label = cl;
            }
            fstype = prop(cb, "IdType").unwrap_or(fstype);
            mountpoints = mps(ci);
        }

        // drive info
        let drive_path: Option<OwnedObjectPath> = prop(blk, "Drive");
        let drive_props = drive_path
            .as_ref()
            .and_then(|d| index.get(d))
            .and_then(|i| i.get("org.freedesktop.UDisks2.Drive"));
        let (mut kind, mut drive) = (Kind::Internal, String::new());
        if let Some(d) = drive_props {
            let bus: String = prop(d, "ConnectionBus").unwrap_or_default();
            if prop::<bool>(d, "Optical") == Some(true) {
                kind = Kind::Optical;
            } else if prop::<bool>(d, "Removable") == Some(true) || bus == "usb" {
                kind = Kind::Removable;
            }
            let vendor: String = prop(d, "Vendor").unwrap_or_default();
            let model: String = prop(d, "Model").unwrap_or_default();
            drive = format!("{} {}", vendor.trim(), model.trim())
                .trim()
                .to_string();
        }

        let dev = prop::<Vec<u8>>(blk, "Device")
            .map(bytes_to_string)
            .unwrap_or_else(|| path.to_string());
        out.push(Device {
            obj: (*path).clone(),
            dev,
            label,
            fstype,
            size: prop(blk, "Size").unwrap_or(0),
            kind,
            drive,
            encrypted,
            cleartext,
            mountpoints,
        });
    }
    out.sort_by(|a, b| (a.kind, &a.dev).cmp(&(b.kind, &b.dev)));
    Ok(out)
}

async fn mount_device(c: &Connection, d: &Device, passphrase: Option<&str>) -> Res<PathBuf> {
    let target = if d.encrypted {
        match &d.cleartext {
            Some(cl) => cl.clone(),
            None => {
                let p =
                    passphrase.ok_or_else(|| zbus::Error::Failure("passphrase required".into()))?;
                unlock_obj(c, &d.obj, p).await?
            }
        }
    } else {
        d.obj.clone()
    };
    mount_obj(c, &target).await
}

async fn unmount_device(c: &Connection, d: &Device) -> Res<Option<PathBuf>> {
    let mp = d.mountpoints.first().cloned();
    if d.encrypted {
        if let Some(cl) = &d.cleartext {
            if !mount_points_obj(c, cl).await?.is_empty() {
                proxy_at!(FilesystemProxy, c, cl).unmount(none()).await?;
            }
            proxy_at!(EncryptedProxy, c, d.obj).lock(none()).await?;
        }
    } else {
        proxy_at!(FilesystemProxy, c, d.obj).unmount(none()).await?;
    }
    Ok(mp)
}
