Sill for Windows

  Sill (Start menu)   opens Sill. It starts the host, which then waits in the notification area
                      (tray). Click the tray icon for the quick panel; right-click for Pair a
                      device, Pause and Quit.
  app\Sill.exe        the Sill app (Status, Pair a device, Devices, Streaming, Network, Logs).
  sill-host.exe       the host that streams this PC. It runs on its own once started; closing the
                      app's window leaves it running. Quit it from the tray.

To pair: open Sill > Pair a device, scan the QR code with Sill on the iPhone or iPad, or tap
Add a Mac > Type address and code. Start at sign-in: Sill > Network (or the option in Setup).

Paired devices and the host's identity live in %LOCALAPPDATA%\Sill (encrypted for this Windows
user); uninstalling keeps them unless you choose to remove them. Logs: %LOCALAPPDATA%\Sill\logs.

Firewall: Setup adds one rule, "Sill host (private networks and Tailscale)": inbound TCP to
sill-host.exe on ports 7455 (remote door) and 7456 (home door), on private networks only (home
Wi-Fi, Tailscale), never public ones. A host started with other ports (--remote-port,
--home-port) needs its own rule. The uninstaller removes it.

Needs: Windows 10 2004 or later (or Windows 11) and a GPU with hardware HEVC encoding. Keep this
folder together (the host lets only the app in its own app folder control it).
