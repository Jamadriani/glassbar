# Security policy

The latest release is the supported version. Security fixes are distributed through [GitHub Releases](https://github.com/Jamadriani/glassbar/releases). GlassBar does not check for updates.

## Report a vulnerability

[Send a private vulnerability report](https://github.com/Jamadriani/glassbar/security/advisories/new) with the version, Windows build, impact and minimal steps to reproduce. Please keep exploit details out of public issues. Redact usernames, paths, window titles and confidential data. Never include passwords, tokens or signing keys.

## Verify a download

Get the ZIP and [SHA256SUMS.txt](https://github.com/Jamadriani/glassbar/releases/download/v1.0.0/SHA256SUMS.txt) from the [same release](https://github.com/Jamadriani/glassbar/releases/tag/v1.0.0). In PowerShell, open the download folder and run the following command.

```powershell
Get-FileHash .\GlassBar-1.0.0-windows-x64.zip -Algorithm SHA256
```

Compare the entire hash with the ZIP entry in the checksum file and the release notes. Stop if the hashes differ. You can also verify the extracted executable against the second entry.

The Windows executable is **unsigned**. SmartScreen may warn about an unknown publisher. Leave your security protections enabled. A matching checksum detects changed files, but cannot prove publisher identity if the release account or both files are compromised. Version 1.0.0 was built locally on Windows 10 with the locked dependencies. It has no build attestation. You can also [build from source](https://github.com/Jamadriani/glassbar/blob/main/CONTRIBUTING.md).

## What GlassBar can access

- GlassBar runs with your user permissions. Use a local folder that other users cannot modify. Do not run it as administrator or place it in a shared startup folder.
- It uses out-of-context Windows event hooks, reads window and display information and applies composition effects to top-level taskbar windows. It does not inject a DLL into Explorer. This Windows interface is undocumented and can change.
- Process names, window classes and, when needed, titles are evaluated locally. The optional `--print-windows` command prints titles. A rule containing private text is stored in plain text in your config.
- The app contains no telemetry, network client, remote update mechanism or plugin loader. Use trusted local config paths. Windows itself can access the network for remote paths.
- Config creation refuses existing files. The editor uses Notepad from the Windows system directory. GlassBar watches the config directory when hot reload is enabled.
- **Start with Windows** writes a quoted command under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` named `GlassBar`. Turn it off before moving or removing the folder.
- Other programs in your desktop session may send window messages that trigger tray commands. GlassBar provides no isolation from software already running as you.

The website serves static files from GitHub Pages. It has no application scripts, analytics or third-party embeds. GitHub handles site and download requests under its own [privacy statement](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement).
