# Desktop app

**English** · [한국어](desktop.ko.md) · [Back to README](../README.md)

The desktop app runs the same server and web app on one PC, in its own window. It needs no Docker or Node.js, and you do not sign in: the window always opens as the local admin on `127.0.0.1`. The data stays on the PC (see [Data folder](#data-folder)). Colleagues on the same network can use it while you [turn the server on](#turning-the-server-on).

## Download and first launch

Download the installer from the `desktop-vX.Y.Z` release on [GitHub Releases](https://github.com/TeiNam/database-diff/releases). It is built from the same commit as the server version `vX.Y.Z` (Docker image) and is the latest release. The installers are not signed, so the OS warns on first launch.

| OS | File | First launch |
|---|---|---|
| macOS 13+ (Apple Silicon) | `ddm-desktop-X.Y.Z-macos-arm64.dmg` | Open the dmg and drag **Database Diff** to Applications. macOS does not open it the first time: close the warning, open **System Settings > Privacy & Security** and click **Open Anyway** next to the message about Database Diff (the button stays for about an hour after the attempt). Or run `xattr -dr com.apple.quarantine "/Applications/Database Diff.app"` once |
| Windows 10/11 (x64) | `ddm-desktop-X.Y.Z-windows-x64-setup.exe` | SmartScreen shows **Windows protected your PC**: click **More info**, then **Run anyway**. On a PC with Smart App Control turned on, the installer is blocked and there is no per-app exception. It installs for the current user and needs no administrator rights |

The Windows app needs the Microsoft Edge WebView2 Runtime. Windows 11 and most up-to-date Windows 10 PCs already have it; otherwise the installer downloads it, which needs internet access. On a PC without internet access, first install the WebView2 **Evergreen Standalone Installer** (x64) from [developer.microsoft.com/microsoft-edge/webview2](https://developer.microsoft.com/microsoft-edge/webview2/).

## Turning the server on

Until you turn the server on, only this PC can reach the app. To share it on the network, click **서버** (Server) in the header, set the port (3000 by default) and click **켜기** (Turn on); the dialog then lists an address for each network interface. Others sign in with accounts you create under **계정 관리** (Manage accounts), which appears in the header only while the server is on. An admin account cannot be created there, and admin cannot sign in over the network.

> **Risk**: the server uses plain HTTP. Anyone on the same network can reach the sign-in screen, and sign-in passwords, session cookies, `.tdm` passphrases and DDL travel unencrypted, so others on the network can see them. Turn it on only on a network you trust.

- The app always starts with the server off. Turning it off, or quitting the app, closes the port and signs everyone out.
- While the server is on, closing the window keeps the app running in the menu bar (macOS) or the notification area (Windows), with **열기** (Open), **서버 끄기** (Turn server off) and **종료** (Quit). With the server off, closing the window quits the app; if no window is open, **서버 끄기** quits it too.
- Firewall: the first time the server is turned on, Windows Defender Firewall asks whether to allow the app. Allow it on private networks; this needs administrator rights, and a company policy can block it. macOS asks only when its firewall is turned on, and can ask again after an update. While the server is off the app listens on `127.0.0.1` only, so no prompt appears.

## Data folder

| OS | Folder |
|---|---|
| macOS | `~/Library/Application Support/io.github.teinam.database-diff-manager/` |
| Windows | `%LOCALAPPDATA%\io.github.teinam.database-diff-manager\` |

The folder holds the database (`tdm.db`), the settings (`desktop.json`: server port and local port) and the logs (`logs/`). To back up the data, quit the app, then copy `tdm.db` together with `tdm.db-wal` and `tdm.db-shm` if they exist: recent changes can still be in `tdm.db-wal`. The desktop app has no backup command.

If the app does not start, see `<data folder>/logs/tdm.<UTC date>.log`. Log file dates are in UTC: a new file starts each day at 00:00 UTC, and the last 7 files are kept.

On macOS, files you download in the app are saved to the Downloads folder without asking; if a file with the same name exists, a number such as ` (1)` is added to the name.
