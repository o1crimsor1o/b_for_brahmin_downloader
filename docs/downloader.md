# Windows and Linux downloader

Version 0.3.0 provides a command-line downloader. On Windows, run
`brahmin-client.exe` in PowerShell. The downloader reads a Proton Drive Viewer
link without an account and uses the existing B-for-Brahmin mod library when
it finds one. Pass `--mods-dir` with an existing directory to choose the
destination explicitly.

## Build and run on Windows

From the repository root on Linux, run `make windows` with stable Rust,
`cargo-xwin`, LLVM, and the `x86_64-pc-windows-msvc` Rust target installed.
Copy `target/x86_64-pc-windows-msvc/release/brahmin-client.exe` to the Windows
machine. On a Windows development host, build it with
`cargo build --locked --release -p brahmin-client` using the MSVC toolchain.

From PowerShell in the directory containing the executable:

```powershell
$env:BRAHMIN_SHARE_URL = Read-Host 'Proton Drive Viewer link, including the fragment'
.\brahmin-client.exe --version
.\brahmin-client.exe list
.\brahmin-client.exe download mod-id --mods-dir 'C:\path\to\mods'
```

Set `BRAHMIN_SHARE_PASSWORD` if the Viewer link has a separate password. Use the
complete ID printed by `list` and install any prerequisites shown by the client.
For Proton Drive QA, use the dummy share and a scratch directory. Its fixture
is transfer test data and should stay out of a game installation.

## Build and run on Linux

Run `make linux-client` from the repository root. Use the same commands with
`target/release/brahmin-client` and a Linux mods directory.

## Download behavior

The downloader validates the public manifest and checks free space on the
destination drive before downloading. It stages the selected bundle inside
`.staging/`, verifies the declared size and SHA-256 of each file, and starts
installation once every required file has verified. Files marked
`install_if_missing` keep their existing local copies. Each verified file is
committed separately, so an I/O failure during installation can leave the
bundle partly installed. Rerun the command after clearing the error.

The desktop app, application downloads, persistent queue, and self-update
are still planned. The Windows executable is the downloader only.
