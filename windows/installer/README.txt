Bridge for Windows (built on Sill)

  Bridge (Start menu) opens Bridge. It starts the host, which then waits in the notification area
                      (tray). Click the tray icon for the quick panel; right-click for Pair a
                      device, Pause and Quit.
  app\Sill.exe        the Bridge app (Status, Pair a device, Devices, Computers, Streaming,
                      Network, Logs).
  sill-host.exe       the host that streams this PC. It runs on its own once started; closing the
                      app's window leaves it running. Quit it from the tray.
  sill-view.exe       the viewer the Computers page uses to see and control a Mac.

To pair: open Bridge > Pair a device, scan the QR code with Bridge on the iPhone or iPad, or tap
Add a Mac > Type address and code. Start at sign-in: Bridge > Network (or the option in Setup).

Files a device sends arrive in Downloads\Bridge (Bridge > Network > Allow file transfer).

Paired devices and the host's identity live in %LOCALAPPDATA%\Sill (encrypted for this Windows
user); uninstalling keeps them unless you choose to remove them. Logs: %LOCALAPPDATA%\Sill\logs.

Firewall: Setup adds one rule, "Sill host (private networks and Tailscale)": inbound TCP to
sill-host.exe on ports 7455 (remote door) and 7456 (home door), on private networks only (home
Wi-Fi, Tailscale), never public ones. A host started with other ports (--remote-port,
--home-port) needs its own rule. The uninstaller removes it.

Needs: Windows 10 2004 or later (or Windows 11) and a GPU with hardware HEVC encoding. Keep this
folder together (the host lets only the app in its own app folder control it).
