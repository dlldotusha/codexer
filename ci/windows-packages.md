# Windows packages

`ci.windows_packages.generate(dist, out, version, base_url)` takes two `Path` objects, a numeric version such as `67.0.1` and the HTTPS URL of the release download directory. Use a fresh output directory for each build.

The script checks the PE architecture and computes a SHA-256 digest for each available `codexer-windows-{amd64,x86,arm64}.exe`. Windows 7 builds ship separately. Install a compatible Codex CLI separately.

## Check the packages

Run these commands in PowerShell from the package output directory. Replace `67.0.1` with the version you built. Both commands inspect the results without installing codexer.

```powershell
winget validate --manifest .\winget\manifests\b\B2BAISaaSLLC\codexer\67.0.1
choco search codexer --source="$(Resolve-Path .\chocolatey)" --exact
```

## Install from local files

**Chocolatey** bundles all available Windows architectures into one `.nupkg`. The install script selects the native executable, verifies its hash and creates a shim for the `codexer` command.

```powershell
choco install codexer --source="$(Resolve-Path .\chocolatey)"
```

**Scoop and WinGet** download the executables from the URLs in their manifests. Once the files are available at those URLs, choose either command below. The WinGet command requires local manifest support to be enabled.

```powershell
scoop install .\scoop\codexer.json
winget install --manifest .\winget\manifests\b\B2BAISaaSLLC\codexer\67.0.1
```

To support installation by package name, publish the manifest or package to the corresponding catalog.
