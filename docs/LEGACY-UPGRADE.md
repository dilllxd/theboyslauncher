Legacy Windows upgrade and repeatable recovery

Cancel the dev.1 installer if it reports a pre-existing legacy folder. Do not choose Repair over a v3/v4 install. Native Velopack Repair is appropriate only after the directory is already a native Velopack installation. The dev.1 TaskDialogIndirect error is a separate missing common-controls-v6 manifest defect; dev.2 embeds and checks that manifest.

Identity and data

The legacy Go v3 installer is [TheBoysLauncher.iss](https://github.com/dilllxd/theboyslauncher/blob/cc87cc794dba5273e8c31867194cf90918cca6d4/TheBoysLauncher.iss). Its default root is LocalAppData/TheBoysLauncher, its Inno identity is {D5E2B1A3-7C4F-4A2D-9E8F-1A2B3C4D5E6F}_is1 in the uninstall registry (scope depends on elevation), and it writes Software/TheBoysLauncher InstallPath under HKLM and HKCU. It creates a Start Menu folder, optionally Desktop and Quick Launch links. Its UninstallDelete section deletes instances and the entire application root. NEVER silently invoke this uninstaller or delete the root. getLauncherHome in [platform_windows.go](https://github.com/dilllxd/theboyslauncher/blob/cc87cc794dba5273e8c31867194cf90918cca6d4/platform_windows.go) stores v3 data in that same root by default, a registry-selected custom root, or USERPROFILE/.theboyslauncher. v3 settings/schema are different; v3 accounts and instances are not automatically translated by this patch. They remain intact. Manual schema-aware import is still needed for v3.

The real v4.0.7 NSIS install has HKCU/Software/Microsoft/Windows/CurrentVersion/Uninstall/TheBoysLauncher, DisplayVersion 4.0.7 and UninstallString LocalAppData/TheBoysLauncher/uninstall.exe. It contains theboyslauncher.exe and resources. Detection requires the key, 4.x display version, exact uninstall path, the exe, and uninstall.exe FileVersion AND ProductVersion 4.x plus FileDescription TheBoysLauncher. A mixed Velopack Update.exe layout is refused. No automatic NSIS template assumptions are needed because we NEVER execute that uninstaller. App files are moved into a recovery backup, not deleted.

v4 Tauri and v5 GPUI both depend on the same crates/launcher-core and its ProjectDirs("com", "theboys", "TheBoysLauncher"). On Windows the confirmed paths are:
Roaming/theboys/TheBoysLauncher/config contains settings.json, profiles.json, minecraft-accounts.json and minecraft-session.json.
Roaming/theboys/TheBoysLauncher/data contains profiles/worlds, logs and runtimes.
Local/theboys/TheBoysLauncher/cache contains assets, libraries, modloaders, modpack-archives, natives and versions.
These are intentionally reused IN PLACE. Account/session JSON is never printed or uploaded. An account may still need reauthentication if its token expired.
Local/com.theboys.launcher/EBWebView is old WebView2 state, not Minecraft credentials.
Roaming/com.theboys.launcher and Roaming/TheBoysLauncher may be empty.
THEBOYS_LAUNCHER_ROOT_DIR and explicit DATA/CONFIG/CACHE/LOG directory overrides can redirect the core paths; inspect those before testing. The upgrade helper preserves the standard paths and never relocates custom data.

Running the guarded v4 upgrade

Download the matching new Setup.exe and Upgrade-Legacy.ps1 into Downloads. This is a separate, explicit bootstrap step, not code that Setup.exe magically runs before its own collision check. Default invocation is read-only:
powershell -NoProfile -File .\Upgrade-Legacy.ps1 -SetupPath .\TheBoysLauncher-dev-win-x64-Setup.exe

After reading the plan, close Minecraft/Java and both launchers, then request the upgrade:
powershell -NoProfile -File .\Upgrade-Legacy.ps1 -SetupPath .\TheBoysLauncher-dev-win-x64-Setup.exe -Apply

Do not disable PowerShell execution policy globally. If local policy blocks the downloaded script, inspect it and use an approved per-process policy or run the native installer after an equivalent manual backup/cleanup.

The tool requests confirmation. It refuses links/reparse points, app-local data, v3/mixed/unverified identities and running launcher processes. It recursively backs up the known data roots, verifies every source file SHA256, exports the old uninstall registration, backs up only shortcuts whose target is the exact legacy exe/uninstaller, moves the old app to the timestamped backup, and removes only its exact registration and matching per-user Desktop/Start Menu links. All original data folders remain. It then runs the provided installer.
Backups may need several GB of free disk and contain private account tokens. Keep them private. No tokens or file contents are emitted to the console. The backup is intentionally never automatically deleted. Shared/public shortcuts and custom shortcut locations are not modified; remove those manually after checking their targets if present.
No registry or file deletion occurs during read-only mode. If interrupted during commit or Setup failure, follow the recovery sequence below. This is not a system-level atomic transaction; the recoverable app and data backups are retained.

If v4 was already manually removed

Do not run the helper with -Apply. It refuses unverified/missing registration. Install dev.2 directly. If dev.1 is now installed as Velopack, dev.2 Setup may offer Repair because this time it IS a native install. Close the old native app and repair/reinstall the native app only. The old shared data directories are already the correct v4-to-v5 handoff, so do not delete them.

Repeatable restoration on an isolated test Windows user/VM

Do not merge a v4 restore into a live native install. Close both apps and all relevant Minecraft sessions. First preserve any NEW worlds or settings created during the test. Record the current user and full paths; registry exports are HKCU, not portable between unrelated profiles without review.

For the migration tool's timestamped backup, first uninstall the native application with settings retention (or quarantine its app-only directory if it cannot start). Verify the app path does not contain worlds or custom data before removing anything. Ensure the native uninstall key is removed by its uninstaller before restoring the legacy registration. Move Backup/LegacyApp back to LocalAppData/TheBoysLauncher. Restore each saved data root to its corresponding Roaming/Local location using a COPY, never a mirror/delete operation. Preserve newer original data elsewhere first if you need an exact baseline. Import uninstall-key.reg into the SAME test user's HKCU. Recreate each shortcut by copying shortcuts.json Saved back to Original only if the destination does not already belong to another app. Verify registry and shortcut targets point at the restored v4 executable, and only then launch v4.

For Dylan's pre-existing C:/Users/Dylan/TBL-legacy-backup, the app copy is Local_TheBoysLauncher, not LegacyApp. Restore that to LocalAppData/TheBoysLauncher. The Roaming_theboys, Local_theboys, Roaming_com.theboys.launcher, Local_com.theboys.launcher and Roaming_TheBoysLauncher copies map directly to the paths named above. Review and import uninstall-key.reg, then restore the separately saved Desktop and Start Menu links. Do not blindly overwrite an installed native app or delete post-test worlds. Full exact-baseline reset is best done by reverting a VM snapshot.

Testing and limitations

Three local manifest source/regression tests and four offline release-command tests run. Windows CI extracts RT_MANIFEST resource 1 directly from the linked tbl-desktop.exe using LoadLibraryEx as data only, parses it and checks common-controls 6, asInvoker, PerMonitorV2, Windows 10/11 compatibility and long paths. Icon group 1 and version resource 1 must also exist. The full manifest is printed in CI as evidence. Windows CI also syntax-parses the upgrade PowerShell.
Actual v4-to-v5 app/registry/shortcut cleanup, session reuse and restoration remain unverified until the backup is restored on Windows and the rehearsal is run. The helper is not an automatic v3 migrator and does not invoke any old uninstaller. It never deletes data, even after successful launch; optional data cleanup is not implemented.
