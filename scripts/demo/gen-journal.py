#!/usr/bin/env python3
"""Writes a synthetic systemd journal in export format to stdout: gen-journal.py [ENTRIES].

Every name, address and device is invented (host `tililix`, documentation IP ranges, no real
user): the output ends up in public screenshots. Seeded, so runs are identical.
"""
import calendar
import random
import sys

N = int(sys.argv[1]) if len(sys.argv) > 1 else 40000
rng = random.Random(2026)
BOOT = "0123456789abcdef0123456789abcdef"
HOST = "tililix"
t0 = calendar.timegm((2026, 3, 14, 7, 12, 3)) * 1_000_000
UNITS = ["gnome-shell", "NetworkManager", "systemd", "pipewire", "wireplumber", "dbus-daemon",
         "bluetoothd", "gdm", "udisksd", "avahi-daemon", "cupsd", "polkitd", "tracker-miner-fs-3",
         "gsd-power", "xdg-desktop-portal", "systemd-logind", "colord", "fwupd"]
OK = [
    ("systemd", 6, "Started Session {n} of User demo."),
    ("systemd", 6, "Starting Daily apt download activities..."),
    ("systemd", 6, "Finished Daily Cleanup of Temporary Directories."),
    ("systemd", 6, "Reached target Sound Card."),
    ("NetworkManager", 6, "<info>  [{ts}] device (wlp3s0): state change: activated -> activated (reason 'none')"),
    ("NetworkManager", 6, "<info>  [{ts}] dhcp4 (wlp3s0): state changed new lease, address=192.0.2.{h}"),
    ("NetworkManager", 6, "<info>  [{ts}] manager: NetworkManager state is now CONNECTED_GLOBAL"),
    ("gnome-shell", 6, "Window manager warning: Buggy client sent a _NET_ACTIVE_WINDOW message with a timestamp of 0"),
    ("gnome-shell", 6, "Object St.Button (0x55d0c4a2b0), has been already disposed"),
    ("pipewire", 6, "pw.node: (alsa_output.pci-0000_00_1f.3.analog-stereo-{h}) suspended -> running"),
    ("wireplumber", 6, "default: Default sink changed to alsa_output.pci-0000_00_1f.3.analog-stereo"),
    ("dbus-daemon", 6, "[session uid=1000 pid=1204] Successfully activated service 'org.gnome.Shell.Notifications'"),
    ("bluetoothd", 6, "Endpoint registered: sender=:1.{h} path=/MediaEndpoint/A2DPSource/sbc"),
    ("udisksd", 6, "Mounted /dev/sdb{h} at /run/media/demo/DATA on behalf of UID 1000"),
    ("avahi-daemon", 6, "Joining mDNS multicast group on interface wlp3s0.IPv4 with address 192.0.2.{h}."),
    ("cupsd", 6, "REQUEST localhost - - \"POST / HTTP/1.1\" 200 363 Renew-Subscription successful-ok"),
    ("polkitd", 6, "Registered Authentication Agent for unix-session:2 (system bus name :1.{h})"),
    ("kernel", 6, "usb 1-{h}: new high-speed USB device number {n} using xhci_hcd"),
    ("kernel", 6, "audit: type=1400 audit({ts}:{n}): apparmor=\"ALLOWED\" operation=\"open\" profile=\"snap.demo\""),
    ("kernel", 6, "EXT4-fs (nvme0n1p2): re-mounted. Quota mode: none."),
    ("kernel", 6, "wlp3s0: associated with 00:00:5e:00:53:{h:02x}"),
    ("gsd-power", 6, "Screen is now on, resetting idle timeout"),
    ("xdg-desktop-portal", 6, "Choosing gnome.portal for org.freedesktop.impl.portal.Settings"),
    ("tracker-miner-fs-3", 6, "Finished indexing 214 files in 0.84 s"),
    ("fwupd", 6, "Emitting ChangedSignal(): device {h} changed"),
]
ERR = [
    ("kernel", 3, "ata1.00: exception Emask 0x0 SAct 0x{h:x} SErr 0x0 action 0x6 frozen error"),
    ("kernel", 3, "nvme nvme0: I/O {n} QID {h} timeout, aborting: error"),
    ("kernel", 3, "Bluetooth: hci0: Opcode 0x{h:04x} failed: error -110"),
    ("kernel", 3, "iwlwifi 0000:03:00.0: Microcode SW error detected. Restarting 0x0."),
    ("kernel", 3, "EXT4-fs error (device nvme0n1p2): ext4_lookup:{n}: inode #{n}: comm updatedb: iget: bad extra_isize"),
    ("kernel", 3, "usb 1-{h}: device descriptor read/64, error -71"),
    ("NetworkManager", 3, "<error> [{ts}] device (wlp3s0): Activation: failed for connection 'Guest-WiFi' (error)"),
    ("NetworkManager", 4, "<warn>  [{ts}] dhcp4 (wlp3s0): request timed out, error code {h}"),
    ("gnome-shell", 3, "JS ERROR: TypeError: this._source is null\\n_onActorDestroy@resource:///org/gnome/shell/ui/messageTray.js:{n}:{h}"),
    ("gnome-shell", 3, "error: Failed to connect to the portal: Timeout was reached"),
    ("pipewire", 3, "pw.context: error connecting to the bluez5 device: Input/output error"),
    ("bluetoothd", 3, "src/profile.c:ext_io_disconnected() Unable to get io data for Hands-Free Voice gateway: getpeername: Transport endpoint is not connected (107) error"),
    ("systemd", 3, "snapd.service: Main process exited, code=exited, status=1/FAILURE"),
    ("systemd", 3, "Failed to start Daily apt upgrade and clean activities: error code {h}"),
    ("udisksd", 3, "Error mounting /dev/sdb{h}: wrong fs type, bad option, bad superblock error"),
    ("dbus-daemon", 3, "[system] Failed to activate service 'org.freedesktop.fwupd': timed out (service_start_timeout=25000ms): error"),
    ("cupsd", 3, "Unable to open listen socket for address [v1:::1]:631 - Cannot assign requested address (error)"),
    ("colord", 3, "failed to get edid: error reading /sys/class/drm/card0-eDP-1/edid"),
]
sys.stdout.reconfigure(newline="\n")
t = t0
mono = 3_200_000
for i in range(N):
    t += rng.randint(2_000, 60_000_000)
    mono += rng.randint(2_000, 60_000_000)
    # An incident in the last 300 entries: the screen the search lands on is full of errors.
    pool = ERR if rng.random() < (0.5 if i >= N - 300 else 0.07) else OK
    ident, prio, msg = rng.choice(pool)
    msg = msg.format(h=rng.randint(2, 250), n=rng.randint(100, 99999), ts=f"{t / 1e6:.4f}")
    pid = 1 if ident == "systemd" else rng.randint(300, 4500)
    sys.stdout.write(
        f"__REALTIME_TIMESTAMP={t}\n__MONOTONIC_TIMESTAMP={mono}\n_BOOT_ID={BOOT}\n"
        f"PRIORITY={prio}\nSYSLOG_IDENTIFIER={ident}\n_COMM={ident}\n"
        + ("" if ident == "kernel" else f"_PID={pid}\n") +
        f"_HOSTNAME={HOST}\n_TRANSPORT={'kernel' if ident == 'kernel' else 'journal'}\n"
        f"MESSAGE={msg}\n\n"
    )
