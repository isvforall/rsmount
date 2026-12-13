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
#[cfg(test)]
const BASE: &str = "/org/freedesktop/UDisks2";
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

#[cfg(test)]
impl Device {
    /// A plain, unencrypted device, for the unit tests of other modules.
    pub(crate) fn fake(dev: &str, kind: Kind, mounts: &[&str]) -> Self {
        // UDisks2 escapes anything that is not valid in an object path as `_`.
        let name: String = dev
            .rsplit('/')
            .next()
            .unwrap()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        Device {
            obj: OwnedObjectPath::try_from(format!("{BASE}/block_devices/{name}")).unwrap(),
            dev: dev.into(),
            label: String::new(),
            fstype: "ext4".into(),
            size: 0,
            kind,
            drive: String::new(),
            encrypted: false,
            cleartext: None,
            mountpoints: mounts.iter().map(PathBuf::from).collect(),
        }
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
    Ok(build_devices(&om.get_managed_objects().await?))
}

/// The pure part of `list_devices`: UDisks2's object tree in, sorted devices
/// out. Split from the D-Bus call so it can be tested on hand-made trees.
fn build_devices(objs: &zbus::fdo::ManagedObjects) -> Vec<Device> {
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
    out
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

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::{fdo::ManagedObjects, names::OwnedInterfaceName};

    // ---- helpers to build UDisks2 object trees --------------------------

    const DRIVE_IF: &str = "org.freedesktop.UDisks2.Drive";

    fn ov(v: impl Into<Variant<'static>>) -> OwnedVariant {
        OwnedVariant::try_from(v.into()).unwrap()
    }

    fn op(path: &str) -> OwnedObjectPath {
        OwnedObjectPath::try_from(path).unwrap()
    }

    fn path_v(path: &str) -> OwnedVariant {
        ov(zbus::ObjectPath::try_from(path.to_string()).unwrap())
    }

    /// A NUL-terminated byte string, as UDisks2 sends device and mount paths.
    fn nul_bytes(s: &str) -> Vec<u8> {
        let mut b = s.as_bytes().to_vec();
        b.push(0);
        b
    }

    fn props<const N: usize>(kv: [(&str, OwnedVariant); N]) -> Props {
        kv.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
    }

    fn add(tree: &mut ManagedObjects, path: &str, ifaces: Vec<(&str, Props)>) {
        let ifaces = ifaces
            .into_iter()
            .map(|(i, p)| (OwnedInterfaceName::try_from(i).unwrap(), p))
            .collect();
        tree.insert(op(path), ifaces);
    }

    fn drive_path(name: &str) -> String {
        format!("{BASE}/drives/{name}")
    }

    fn block_path(name: &str) -> String {
        format!("{BASE}/block_devices/{name}")
    }

    fn add_drive(
        t: &mut ManagedObjects,
        name: &str,
        vendor: &str,
        model: &str,
        removable: bool,
        optical: bool,
        bus: &str,
    ) {
        let p = props([
            ("Vendor", ov(vendor.to_string())),
            ("Model", ov(model.to_string())),
            ("Removable", ov(removable)),
            ("Optical", ov(optical)),
            ("ConnectionBus", ov(bus.to_string())),
        ]);
        add(t, &drive_path(name), vec![(DRIVE_IF, p)]);
    }

    /// The Block interface of `/dev/<name>`; `drive` is a drive name or "/" for none.
    fn block(name: &str, drive: &str, label: &str, fstype: &str, size: u64) -> Props {
        let drive = if drive == "/" {
            "/".to_string()
        } else {
            drive_path(drive)
        };
        props([
            ("Device", ov(nul_bytes(&format!("/dev/{name}")))),
            ("IdLabel", ov(label.to_string())),
            ("IdType", ov(fstype.to_string())),
            ("Size", ov(size)),
            ("Drive", path_v(&drive)),
            ("HintIgnore", ov(false)),
            ("CryptoBackingDevice", path_v("/")),
        ])
    }

    fn fs(mounts: &[&str]) -> Props {
        let mps: Vec<Vec<u8>> = mounts.iter().map(|m| nul_bytes(m)).collect();
        props([("MountPoints", ov(mps))])
    }

    /// A mountable filesystem on `/dev/<name>`.
    fn add_fs(t: &mut ManagedObjects, name: &str, blk: Props, mounts: &[&str]) {
        add(
            t,
            &block_path(name),
            vec![(BLOCK_IF, blk), (FS_IF, fs(mounts))],
        );
    }

    fn names(devs: &[Device]) -> Vec<&str> {
        devs.iter().map(|d| d.dev.as_str()).collect()
    }

    fn find<'a>(devs: &'a [Device], dev: &str) -> &'a Device {
        devs.iter()
            .find(|d| d.dev == dev)
            .expect("device is listed")
    }

    // ---- human ----------------------------------------------------------

    #[test]
    fn human_sizes() {
        assert_eq!(human(0), "0B");
        assert_eq!(human(1023), "1023B");
        assert_eq!(human(1024), "1.0K");
        assert_eq!(human(1536), "1.5K");
        assert_eq!(human(700 << 20), "700.0M");
        assert_eq!(human(15 << 30), "15.0G");
        assert_eq!(human(1 << 40), "1.0T");
    }

    #[test]
    fn human_stops_at_terabytes() {
        assert_eq!(human(2048 << 40), "2048.0T");
        assert!(human(u64::MAX).ends_with('T'));
    }

    // ---- byte strings ---------------------------------------------------

    #[test]
    fn trim_nul_only_removes_trailing_nuls() {
        assert_eq!(trim_nul(b"abc\0".to_vec()), b"abc");
        assert_eq!(trim_nul(b"abc\0\0\0".to_vec()), b"abc");
        assert_eq!(trim_nul(b"abc".to_vec()), b"abc");
        assert_eq!(trim_nul(b"\0abc".to_vec()), b"\0abc");
        assert_eq!(trim_nul(b"a\0b\0".to_vec()), b"a\0b");
        assert_eq!(trim_nul(b"\0\0".to_vec()), b"");
        assert_eq!(trim_nul(vec![]), b"");
    }

    #[test]
    fn bytes_to_string_drops_the_terminator_and_survives_bad_utf8() {
        assert_eq!(bytes_to_string(nul_bytes("/dev/sdb1")), "/dev/sdb1");
        assert_eq!(bytes_to_string(vec![0xff, b'a', 0]), "\u{fffd}a");
    }

    // ---- Device ---------------------------------------------------------

    #[test]
    fn device_state_helpers() {
        let mut d = Device::fake("/dev/sdb1", Kind::Removable, &[]);
        assert!(!d.is_mounted());
        assert_eq!(d.mountpoint(), None);
        d.mountpoints = vec!["/mnt/a".into(), "/mnt/b".into()];
        assert!(d.is_mounted());
        assert_eq!(
            d.mountpoint().as_deref(),
            Some("/mnt/a"),
            "first mountpoint wins"
        );
    }

    #[test]
    fn needs_unlock_only_for_locked_containers() {
        let mut d = Device::fake("/dev/sdc1", Kind::Removable, &[]);
        assert!(!d.needs_unlock(), "plain filesystem");
        d.encrypted = true;
        assert!(d.needs_unlock(), "locked");
        d.cleartext = Some(op(&block_path("dm_0")));
        assert!(!d.needs_unlock(), "unlocked");
    }

    #[test]
    fn short_is_the_last_path_component() {
        assert_eq!(
            Device::fake("/dev/sdb1", Kind::Removable, &[]).short(),
            "sdb1"
        );
        assert_eq!(
            Device::fake("/dev/mapper/luks-1", Kind::Removable, &[]).short(),
            "luks-1"
        );
        let mut d = Device::fake("x", Kind::Removable, &[]);
        d.dev = "sdb1".into();
        assert_eq!(d.short(), "sdb1");
    }

    #[test]
    fn info_lines_for_an_unmounted_plain_device() {
        let mut d = Device::fake("/dev/sdb1", Kind::Removable, &[]);
        d.label = "STICK".into();
        d.size = 15 << 30;
        d.drive = "SanDisk Cruzer".into();
        assert_eq!(
            d.info_lines(),
            [
                "Device:      /dev/sdb1",
                "Label:       STICK",
                "Filesystem:  ext4",
                "Size:        15.0G",
                "Drive:       SanDisk Cruzer",
                "Mounted:     no",
            ]
        );
    }

    #[test]
    fn info_lines_show_a_dash_for_missing_fields() {
        let mut d = Device::fake("/dev/sdb1", Kind::Removable, &[]);
        d.fstype = String::new();
        let lines = d.info_lines();
        assert!(lines.contains(&"Label:       -".to_string()));
        assert!(lines.contains(&"Filesystem:  -".to_string()));
        assert!(lines.contains(&"Drive:       -".to_string()));
    }

    #[test]
    fn info_lines_report_encryption_state() {
        let mut d = Device::fake("/dev/sdc1", Kind::Removable, &[]);
        assert!(!d.info_lines().iter().any(|l| l.starts_with("Encrypted")));
        d.encrypted = true;
        assert!(
            d.info_lines()
                .contains(&"Encrypted:   yes (locked)".to_string())
        );
        d.cleartext = Some(op(&block_path("dm_0")));
        assert!(
            d.info_lines()
                .contains(&"Encrypted:   yes (unlocked)".to_string())
        );
    }

    #[test]
    fn info_lines_align_every_mountpoint_under_the_first() {
        let d = Device::fake("/dev/sdb1", Kind::Removable, &["/mnt/a", "/mnt/b"]);
        let lines = d.info_lines();
        let n = lines.len();
        assert_eq!(lines[n - 2], "Mounted at:  /mnt/a");
        assert_eq!(lines[n - 1], format!("{}/mnt/b", " ".repeat(13)));
    }

    // ---- build_devices: which devices appear, and as what ---------------

    #[test]
    fn a_usb_stick_is_removable_with_its_details() {
        let mut t = ManagedObjects::new();
        add_drive(&mut t, "usb", " SanDisk ", " Cruzer", true, false, "usb");
        add_fs(
            &mut t,
            "sdb1",
            block("sdb1", "usb", "STICK", "vfat", 15 << 30),
            &["/run/media/me/STICK"],
        );
        let devs = build_devices(&t);
        assert_eq!(devs.len(), 1);
        let d = &devs[0];
        assert_eq!(d.dev, "/dev/sdb1");
        assert_eq!(d.label, "STICK");
        assert_eq!(d.fstype, "vfat");
        assert_eq!(d.size, 15 << 30);
        assert_eq!(d.kind, Kind::Removable);
        assert_eq!(
            d.drive, "SanDisk Cruzer",
            "vendor and model are trimmed and joined"
        );
        assert_eq!(
            d.mountpoints,
            [PathBuf::from("/run/media/me/STICK")],
            "NUL terminator is dropped"
        );
        assert!(!d.encrypted && d.cleartext.is_none());
    }

    #[test]
    fn drive_kind_is_optical_removable_or_internal() {
        let mut t = ManagedObjects::new();
        add_drive(&mut t, "cd", "QEMU", "DVD", true, true, "");
        add_drive(&mut t, "usb", "A", "B", true, false, "");
        add_drive(&mut t, "usbbus", "A", "B", false, false, "usb"); // not flagged removable, but on USB
        add_drive(&mut t, "nvme", "", "Samsung SSD", false, false, "");
        add_fs(&mut t, "sr0", block("sr0", "cd", "DISC", "iso9660", 0), &[]);
        add_fs(&mut t, "sdb1", block("sdb1", "usb", "", "ext4", 0), &[]);
        add_fs(&mut t, "sdd1", block("sdd1", "usbbus", "", "ext4", 0), &[]);
        add_fs(
            &mut t,
            "nvme0n1p2",
            block("nvme0n1p2", "nvme", "", "ext4", 0),
            &["/"],
        );
        let devs = build_devices(&t);
        assert_eq!(find(&devs, "/dev/sr0").kind, Kind::Optical);
        assert_eq!(find(&devs, "/dev/sdb1").kind, Kind::Removable);
        assert_eq!(
            find(&devs, "/dev/sdd1").kind,
            Kind::Removable,
            "bus == usb counts as removable"
        );
        assert_eq!(find(&devs, "/dev/nvme0n1p2").kind, Kind::Internal);
        assert_eq!(
            find(&devs, "/dev/nvme0n1p2").drive,
            "Samsung SSD",
            "empty vendor leaves no stray space"
        );
    }

    #[test]
    fn optical_wins_over_removable() {
        let mut t = ManagedObjects::new();
        add_drive(&mut t, "cd", "QEMU", "DVD", true, true, "usb");
        add_fs(&mut t, "sr0", block("sr0", "cd", "", "iso9660", 0), &[]);
        assert_eq!(build_devices(&t)[0].kind, Kind::Optical);
    }

    #[test]
    fn a_device_without_a_drive_is_internal() {
        let mut t = ManagedObjects::new();
        add_fs(&mut t, "loop0", block("loop0", "/", "", "squashfs", 0), &[]);
        let devs = build_devices(&t);
        assert_eq!(devs[0].kind, Kind::Internal);
        assert_eq!(devs[0].drive, "");
    }

    #[test]
    fn devices_are_grouped_removable_optical_internal_then_by_name() {
        let mut t = ManagedObjects::new();
        add_drive(&mut t, "usb", "A", "B", true, false, "usb");
        add_drive(&mut t, "cd", "C", "D", true, true, "");
        add_drive(&mut t, "nvme", "", "E", false, false, "");
        add_fs(&mut t, "sda2", block("sda2", "nvme", "", "ext4", 0), &["/"]);
        add_fs(&mut t, "sr0", block("sr0", "cd", "", "iso9660", 0), &[]);
        add_fs(&mut t, "sdc1", block("sdc1", "usb", "", "ext4", 0), &[]);
        add_fs(&mut t, "sdb1", block("sdb1", "usb", "", "ext4", 0), &[]);
        add_fs(
            &mut t,
            "sda1",
            block("sda1", "nvme", "", "vfat", 0),
            &["/boot"],
        );
        let devs = build_devices(&t);
        assert_eq!(
            names(&devs),
            [
                "/dev/sdb1",
                "/dev/sdc1",
                "/dev/sr0",
                "/dev/sda1",
                "/dev/sda2"
            ]
        );
    }

    #[test]
    fn hint_ignore_hides_a_device() {
        let mut t = ManagedObjects::new();
        let mut blk = block("sdb1", "/", "", "ext4", 0);
        blk.insert("HintIgnore".into(), ov(true));
        add_fs(&mut t, "sdb1", blk, &[]);
        add_fs(&mut t, "sdb2", block("sdb2", "/", "", "ext4", 0), &[]);
        assert_eq!(names(&build_devices(&t)), ["/dev/sdb2"]);
    }

    #[test]
    fn blocks_that_cannot_be_mounted_or_unlocked_are_skipped() {
        let mut t = ManagedObjects::new();
        // A whole disk / swap / partition table: a Block interface, but no Filesystem or Encrypted.
        add(
            &mut t,
            &block_path("sdb"),
            vec![(BLOCK_IF, block("sdb", "/", "", "", 0))],
        );
        // Objects with no Block interface at all (drives, jobs, ...).
        add_drive(&mut t, "usb", "A", "B", true, false, "usb");
        add_fs(&mut t, "sdb1", block("sdb1", "usb", "", "ext4", 0), &[]);
        assert_eq!(names(&build_devices(&t)), ["/dev/sdb1"]);
    }

    #[test]
    fn missing_properties_fall_back_instead_of_failing() {
        let mut t = ManagedObjects::new();
        // No Device, Size, IdLabel, IdType or Drive at all.
        add(
            &mut t,
            &block_path("mystery"),
            vec![(BLOCK_IF, Props::new()), (FS_IF, Props::new())],
        );
        let devs = build_devices(&t);
        assert_eq!(devs.len(), 1);
        assert_eq!(
            devs[0].dev,
            block_path("mystery"),
            "falls back to the object path"
        );
        assert_eq!(devs[0].size, 0);
        assert_eq!(devs[0].label, "");
        assert_eq!(devs[0].kind, Kind::Internal);
        assert!(devs[0].mountpoints.is_empty());
    }

    #[test]
    fn several_mountpoints_are_all_kept_in_order() {
        let mut t = ManagedObjects::new();
        add_fs(
            &mut t,
            "sdb1",
            block("sdb1", "/", "", "btrfs", 0),
            &["/mnt/a", "/mnt/b"],
        );
        let mp: Vec<_> = build_devices(&t)[0].mountpoints.clone();
        assert_eq!(mp, [PathBuf::from("/mnt/a"), PathBuf::from("/mnt/b")]);
    }

    #[test]
    fn an_empty_tree_has_no_devices() {
        assert!(build_devices(&ManagedObjects::new()).is_empty());
    }

    // ---- build_devices: LUKS containers ---------------------------------

    /// A LUKS container `sdc1` on the usb drive, locked.
    fn locked_luks(t: &mut ManagedObjects, container_label: &str) {
        add_drive(t, "usb", "A", "B", true, false, "usb");
        add(
            t,
            &block_path("sdc1"),
            vec![
                (
                    BLOCK_IF,
                    block("sdc1", "usb", container_label, "crypto_LUKS", 8 << 30),
                ),
                (ENC_IF, props([("CleartextDevice", path_v("/"))])),
            ],
        );
    }

    /// The cleartext device `dm_0` that appears once `sdc1` is unlocked.
    fn unlock_luks(t: &mut ManagedObjects, label: &str, fstype: &str, mounts: &[&str]) {
        let mut blk = block("dm-0", "/", label, fstype, 8 << 30);
        blk.insert("CryptoBackingDevice".into(), path_v(&block_path("sdc1")));
        add_fs(t, "dm_0", blk, mounts);
        t.get_mut(&op(&block_path("sdc1"))).unwrap().insert(
            OwnedInterfaceName::try_from(ENC_IF).unwrap(),
            props([("CleartextDevice", path_v(&block_path("dm_0")))]),
        );
    }

    #[test]
    fn a_locked_container_is_one_entry_that_needs_unlocking() {
        let mut t = ManagedObjects::new();
        locked_luks(&mut t, "");
        let devs = build_devices(&t);
        assert_eq!(names(&devs), ["/dev/sdc1"]);
        let d = &devs[0];
        assert!(d.encrypted);
        assert!(d.cleartext.is_none());
        assert!(d.needs_unlock());
        assert_eq!(d.fstype, "crypto_LUKS");
        assert_eq!(
            d.kind,
            Kind::Removable,
            "kind comes from the container's drive"
        );
        assert!(!d.is_mounted());
    }

    #[test]
    fn an_unlocked_container_absorbs_its_cleartext_device() {
        let mut t = ManagedObjects::new();
        locked_luks(&mut t, "");
        unlock_luks(&mut t, "SECRET", "ext4", &["/run/media/me/SECRET"]);
        let devs = build_devices(&t);
        // One entry, not two: the cleartext device is shown through its container.
        assert_eq!(names(&devs), ["/dev/sdc1"]);
        let d = &devs[0];
        assert!(d.encrypted);
        assert_eq!(d.cleartext, Some(op(&block_path("dm_0"))));
        assert!(!d.needs_unlock());
        assert_eq!(d.label, "SECRET", "label comes from the cleartext device");
        assert_eq!(d.fstype, "ext4", "so does the filesystem type");
        assert_eq!(d.mountpoints, [PathBuf::from("/run/media/me/SECRET")]);
        assert_eq!(d.kind, Kind::Removable);
    }

    #[test]
    fn an_unlocked_container_keeps_its_own_label_if_the_cleartext_has_none() {
        let mut t = ManagedObjects::new();
        locked_luks(&mut t, "vault");
        unlock_luks(&mut t, "", "ext4", &[]);
        let devs = build_devices(&t);
        assert_eq!(devs[0].label, "vault");
        assert_eq!(devs[0].fstype, "ext4");
        assert!(devs[0].mountpoints.is_empty());
    }

    #[test]
    fn the_container_s_own_mountpoints_are_ignored_once_unlocked() {
        // Only the cleartext filesystem can be mounted; what is reported is its state.
        let mut t = ManagedObjects::new();
        locked_luks(&mut t, "");
        unlock_luks(&mut t, "SECRET", "ext4", &[]);
        assert!(!build_devices(&t)[0].is_mounted());
    }

    #[test]
    fn a_cleartext_device_is_never_listed_on_its_own() {
        let mut t = ManagedObjects::new();
        locked_luks(&mut t, "");
        unlock_luks(&mut t, "SECRET", "ext4", &["/mnt/x"]);
        assert!(!names(&build_devices(&t)).contains(&"/dev/dm-0"));
    }
}
