# Battery diagnostics and recovery

These commands use the kiosk login on the Pi and the installed Sourccey runtime.
Run them from the kiosk repository. Use the standard GoldenMate 12.8 V 10 Ah
4S LiFePO4 pack only. The gauge ID cannot identify the physical battery.

## Check a running robot

Run `python3 setup/battery.py status` for the latest host sample. This is also
the default command. It does not start a second gauge reader. The JSON contains
raw values, including suspect readings. Check the warning below the sample
before relying on the charge estimate. A MaxError of 90% or more triggers a red
warning and suppresses the charge estimate. A high error alone never triggers a
reflash. The reported capacity is a gauge estimate, not a measured pack rating.

## Read the gauge directly

End all control sessions and park the robot before stopping the host.
Use SSH and keep the Pi and gauge on stable power throughout maintenance.

```sh
sudo systemctl stop sourccey-host.service
python3 setup/battery.py diagnose
```

The direct check reads device type, firmware, chemistry, Update Status and
battery measurements. The expected device and firmware are 0x0100 and 0x0201.
The GoldenMate image targets chemistry 0x4203 and learned status 0x06.
Update Status describes learning progress. A 100% MaxError alone cannot
identify chemistry. See [TI's Update Status definitions](https://www.ti.com/lit/ug/sluuco5a/sluuco5a.pdf#page=30).

## Restore the gauge

Manual reflashing overwrites calibration and learned data, even on a working
gauge. Save the diagnostic output first. A dry run verifies the installed
image checksum and parses the commands without programming the gauge.

```sh
python3 setup/battery.py reflash --dry-run
```

For a data-only restore, run `python3 setup/battery.py reflash --confirm-goldenmate`.
This uses the same data image as full setup.

Only for firmware recovery on a responding, compatible gauge, first run
`python3 setup/battery.py reflash --firmware --dry-run`. To replace both firmware
and data, run `python3 setup/battery.py reflash --firmware --confirm-goldenmate`.
Interrupting programming can leave the gauge unusable. Do not disconnect power
or start other battery tools. The script does not attempt blind ROM recovery.

After any write, the tool checks for 0x4203 and 0x06. If verification fails,
keep the host stopped and investigate before retrying. After a successful
check, verify plausible pack voltage and current direction, then run
`sudo systemctl start sourccey-host.service`.

## Automatic commissioning

[Full setup](pi-install.md) loads data only on the supported firmware with
chemistry 0x0107 and Update Status 0x00 or 0x04. It preserves other profiles.
Use `--skip-battery` for other packs. UI updates and runtime repair do not
program the gauge. Both images and the FlashStream runner come from the
installed, pinned robot package.
