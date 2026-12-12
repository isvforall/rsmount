import dbus, dbus.service, dbus.mainloop.glib, os, sys, time
from gi.repository import GLib
dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
bus = dbus.SystemBus()
name = dbus.service.BusName("org.freedesktop.UDisks2", bus)
BASE = "/org/freedesktop/UDisks2"
S = lambda x: dbus.String(x)
# MOCK_DELAY=<seconds> makes Mount and Unmount slow, like a spun-down disk or a
# big flush, to check that the TUI stays responsive meanwhile.
DELAY = float(os.environ.get("MOCK_DELAY", "0"))
def ay(s): return dbus.ByteArray(s.encode() + b"\0")

state = {  # block path -> mountpoint list
    "sdb1": [], "sda2": ["/"], "sdc1": [], "sr0": [],
}
locked = {"sdc1": True}
def OP(p): return dbus.ObjectPath(p)

def objects():
    o = {}
    o[OP(BASE+"/drives/usb")] = {"org.freedesktop.UDisks2.Drive": {
        "Vendor": S("SanDisk"), "Model": S("Cruzer"), "Removable": dbus.Boolean(True),
        "Optical": dbus.Boolean(False), "ConnectionBus": S("usb")}}
    o[OP(BASE+"/drives/nvme")] = {"org.freedesktop.UDisks2.Drive": {
        "Vendor": S(""), "Model": S("Samsung SSD"), "Removable": dbus.Boolean(False),
        "Optical": dbus.Boolean(False), "ConnectionBus": S("")}}
    o[OP(BASE+"/drives/cd")] = {"org.freedesktop.UDisks2.Drive": {
        "Vendor": S("QEMU"), "Model": S("DVD"), "Removable": dbus.Boolean(True),
        "Optical": dbus.Boolean(True), "ConnectionBus": S("")}}
    def blk(n, drive, label, typ, size, extra=None):
        d = {"Device": ay("/dev/"+n), "IdLabel": S(label), "IdType": S(typ),
             "Size": dbus.UInt64(size), "Drive": OP(BASE+"/drives/"+drive),
             "HintIgnore": dbus.Boolean(False), "CryptoBackingDevice": OP("/")}
        if extra: d.update(extra)
        return d
    fs = lambda n: {"MountPoints": dbus.Array([ay(m) for m in state[n]], signature="ay")}
    o[OP(BASE+"/block_devices/sdb1")] = {
        "org.freedesktop.UDisks2.Block": blk("sdb1","usb","STICK","ext4",15<<30),
        "org.freedesktop.UDisks2.Filesystem": fs("sdb1")}
    o[OP(BASE+"/block_devices/sda2")] = {
        "org.freedesktop.UDisks2.Block": blk("sda2","nvme","root","ext4",500<<30),
        "org.freedesktop.UDisks2.Filesystem": fs("sda2")}
    o[OP(BASE+"/block_devices/sr0")] = {
        "org.freedesktop.UDisks2.Block": blk("sr0","cd","DISC","iso9660",700<<20),
        "org.freedesktop.UDisks2.Filesystem": fs("sr0")}
    # LUKS container on the usb drive; cleartext appears once unlocked
    o[OP(BASE+"/block_devices/sdc1")] = {
        "org.freedesktop.UDisks2.Block": blk("sdc1","usb","","crypto_LUKS",8<<30),
        "org.freedesktop.UDisks2.Encrypted": {"CleartextDevice": OP("/" if locked["sdc1"] else BASE+"/block_devices/dm_0")}}
    if not locked["sdc1"]:
        d = blk("dm-0","usb","SECRET","ext4",8<<30,{"CryptoBackingDevice": OP(BASE+"/block_devices/sdc1"),"Drive":OP("/")})
        o[OP(BASE+"/block_devices/dm_0")] = {"org.freedesktop.UDisks2.Block": d,
            "org.freedesktop.UDisks2.Filesystem": {"MountPoints": dbus.Array([ay(m) for m in state.setdefault("dm_0",[])], signature="ay")}}
    return o

class OM(dbus.service.Object):
    @dbus.service.method("org.freedesktop.DBus.ObjectManager", out_signature="a{oa{sa{sv}}}")
    def GetManagedObjects(self): return objects()

class Mgr(dbus.service.Object):
    @dbus.service.method("org.freedesktop.UDisks2.Manager", in_signature="a{sv}a{sv}", out_signature="ao")
    def ResolveDevice(self, spec, opts):
        n = str(spec["path"]).split("/")[-1]
        return [OP(BASE+"/block_devices/"+n.replace("-", "_"))]

class Blk(dbus.service.Object):
    def __init__(self, n):
        super().__init__(bus, BASE+"/block_devices/"+n); self.n = n
    @dbus.service.method("org.freedesktop.UDisks2.Filesystem", in_signature="a{sv}", out_signature="s")
    def Mount(self, o):
        time.sleep(DELAY)
        if state[self.n]: raise dbus.exceptions.DBusException("already mounted", name="org.freedesktop.UDisks2.Error.AlreadyMounted")
        state[self.n] = ["/run/media/test/"+self.n]; print("MOUNT", self.n, flush=True); return state[self.n][0]
    @dbus.service.method("org.freedesktop.UDisks2.Filesystem", in_signature="a{sv}")
    def Unmount(self, o):
        time.sleep(DELAY)
        state[self.n] = []; print("UNMOUNT", self.n, flush=True)
    @dbus.service.method("org.freedesktop.UDisks2.Encrypted", in_signature="sa{sv}", out_signature="o")
    def Unlock(self, pw, o):
        print("UNLOCK pw=%r" % str(pw), flush=True)
        if str(pw) != "hunter2": raise dbus.exceptions.DBusException("bad passphrase", name="org.freedesktop.UDisks2.Error.Failed")
        locked[self.n] = False; return OP(BASE+"/block_devices/dm_0")
    @dbus.service.method("org.freedesktop.UDisks2.Encrypted", in_signature="a{sv}")
    def Lock(self, o): locked[self.n] = True; print("LOCK", self.n, flush=True)
    @dbus.service.method("org.freedesktop.DBus.Properties", in_signature="ss", out_signature="v")
    def Get(self, i, p):
        return {k: v for k, v in objects().get(OP(self.__dbus_object_path__), {}).get(str(i), {}).items()}[str(p)]

class Drv(dbus.service.Object):
    def __init__(self, n):
        super().__init__(bus, BASE+"/drives/"+n); self.n = n
    @dbus.service.method("org.freedesktop.DBus.Properties", in_signature="ss", out_signature="v")
    def Get(self, i, p):
        props = {"CanPowerOff": dbus.Boolean(True)}
        return props[str(p)]
    @dbus.service.method("org.freedesktop.UDisks2.Drive", in_signature="a{sv}")
    def PowerOff(self, o): print("POWEROFF", self.n, flush=True)
    @dbus.service.method("org.freedesktop.UDisks2.Drive", in_signature="a{sv}")
    def Eject(self, o): print("EJECT", self.n, flush=True)

om = OM(bus, BASE); mgr = Mgr(bus, BASE+"/Manager")
for n in ["sdb1","sda2","sr0","sdc1","dm_0"]: Blk(n)
state.setdefault("dm_0", [])
for n in ["usb","nvme","cd"]: Drv(n)
print("mock ready", flush=True)
GLib.MainLoop().run()
