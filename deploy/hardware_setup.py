"""Pi hardware prerequisites adapted from computer-setup 28a1c1c.

Keep this release-local. Provisioning never executes a moving remote setup script.
"""

import re
import shutil
import subprocess
from pathlib import Path

SOURCE = "https://github.com/vulcan-forge/computer-setup/tree/28a1c1cf666aff672c7927a68b5ddc3897ba458a/2025/raspberry-pi"
BEGIN = "# BEGIN Sourccey kiosk hardware"
END = "# END Sourccey kiosk hardware"
PACKAGES = [
    "git",
    "ca-certificates",
    "swig",
    "linux-libc-dev",
    "build-essential",
    "espeak-ng",
    "ffmpeg",
    "logrotate",
    "liblgpio-dev",
    "i2c-tools",
    "python3-smbus",
    "libi2c-dev",
    "libportaudio2",
    "portaudio19-dev",
    "alsa-utils",
    "v4l-utils",
    "usbutils",
]


def boot_config(content):
    """Append effective global Pi 5 settings, preserving unrelated configuration."""
    count = content.count(BEGIN)
    if count != content.count(END) or count > 1:
        raise ValueError(
            "Unexpected Sourccey boot block. Review config.txt before retrying."
        )
    if count:
        content = re.sub(
            re.escape(BEGIN) + r".*?" + re.escape(END) + r"\n?", "", content, flags=re.S
        )
    lines = [
        BEGIN,
        "[all]",
        "dtparam=i2c_arm=on",
        "dtparam=spi=on",
        "[pi5]",
        "# Production robot power supply must support the attached USB load.",
        "usb_max_current_enable=1",
    ]
    for step, temperature in enumerate((30000, 50000, 60000, 70000)):
        lines.extend(
            (
                f"dtparam=fan_temp{step}={temperature}",
                f"dtparam=fan_temp{step}_hyst=5000",
                f"dtparam=fan_temp{step}_speed=255",
            )
        )
    lines.extend(("[all]", END))
    return content.rstrip() + "\n\n" + "\n".join(lines) + "\n"


def configure_boot(path):
    original = path.read_text()
    updated = boot_config(original)
    if updated == original:
        return False
    backup = path.with_name(path.name + ".before-sourccey-hardware")
    if not backup.exists():
        shutil.copy2(path, backup)
    path.write_text(updated)
    return True


def activate_devices(bus=Path("/dev/i2c-1")):
    """Make the boot defaults usable now, before USB routing and gauge checks."""

    def try_load(*command):
        if shutil.which(command[0]):
            subprocess.run(command, check=False)

    if not bus.exists():
        try_load("modprobe", "i2c-dev")
        if not bus.exists():
            try_load("dtparam", "i2c_arm=on")
    try_load("modprobe", "snd-usb-audio")
    try_load("modprobe", "uvcvideo")
    try_load("udevadm", "settle", "--timeout=10")
    if not bus.exists():
        print(
            "I2C is unavailable. Reboot to apply the boot configuration before testing the IMU."
        )


def install():
    model = Path("/proc/device-tree/model").read_text().rstrip("\0")
    if "Raspberry Pi 5" not in model:
        raise ValueError("The robot hardware profile requires Raspberry Pi 5.")
    gpio_lib = (
        "libgpiod2"
        if "bookworm" in Path("/etc/os-release").read_text()
        else "libgpiod3"
    )
    subprocess.run(
        ["apt-get", "install", "-y", "--no-install-recommends", *PACKAGES, gpio_lib],
        check=True,
    )
    config = next(
        (
            p
            for p in (Path("/boot/firmware/config.txt"), Path("/boot/config.txt"))
            if p.is_file()
        ),
        None,
    )
    if config is None:
        raise ValueError("Raspberry Pi boot configuration was not found.")
    changed = configure_boot(config)
    modules = Path("/etc/modules-load.d/sourccey-hardware.conf")
    modules.write_text("i2c-dev\nsnd-usb-audio\nuvcvideo\n")
    modules.chmod(0o644)
    activate_devices()
    print(
        "Pi hardware configured. Reboot to apply all boot settings."
        if changed
        else "Pi hardware prerequisites already configured."
    )
