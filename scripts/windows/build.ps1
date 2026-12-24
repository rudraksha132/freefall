<#
.SYNOPSIS
Unified Windows developer build, test, and packaging script for Freefall.

.DESCRIPTION
Avoids the 260-character Windows MAX_PATH linker error (LNK1104) by defaulting
CARGO_TARGET_DIR to C:\ff-target (or $TargetDir), bootstraps .venv if requested,
runs cargo clippy/test and pytest checks, builds freefall-windows.exe in
release mode, and optionally invokes clients/windows/packaging/build-msi.ps1.
#>
[CmdletBinding()]
param(
    [ValidateSet("All", "Build", "Test", "Package")]
    [string] $Task = "All",
    [string] $TargetDir = "C:\ff-target",
    [string] $PythonExe = "python",
    [string] $VenvDir = ".venv",
    [switch] $SetupVenv,
    [switch] $PortableZip,
    [switch] $SkipTests
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$RepoRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot "..\..")).Path
Push-Location -LiteralPath $RepoRoot
try {
    if ($TargetDir) {
        New-Item -ItemType Directory -Force -Path $TargetDir | Out-Null
        $env:CARGO_TARGET_DIR = $TargetDir
    }

    $VenvPython = Join-Path $RepoRoot (Join-Path $VenvDir "Scripts\python.exe")
    if ($SetupVenv -and -not (Test-Path -LiteralPath $VenvPython)) {
        Write-Host "Creating Python virtual environment in $VenvDir ..."
        & $PythonExe -m venv (Join-Path $RepoRoot $VenvDir)
        if ($LASTEXITCODE -ne 0) { throw "venv creation failed" }
        & $VenvPython -m pip install --upgrade pip
        & $VenvPython -m pip install -e ".[dev]"
        if ($LASTEXITCODE -ne 0) { throw "pip install -e .[dev] failed" }
    }

    if (Test-Path -LiteralPath $VenvPython) {
        $Py = $VenvPython
    } else {
        $Py = $PythonExe
    }
    $env:FREEFALL_PYTHON = $Py

    if ($Task -in @("All", "Build", "Test")) {
        Write-Host "Running cargo clippy (--locked) ..."
        & cargo clippy --locked --manifest-path "clients\Cargo.toml" --workspace --all-targets -- -D warnings
        if ($LASTEXITCODE -ne 0) { throw "cargo clippy failed" }
    }

    if ($Task -in @("All", "Test") -and -not $SkipTests) {
        Write-Host "Running Rust workspace tests ..."
        & cargo test --locked --manifest-path "clients\Cargo.toml"
        if ($LASTEXITCODE -ne 0) { throw "cargo test failed" }

        Write-Host "Running Python test suite ..."
        & $Py -m pytest -p no:cacheprovider
        if ($LASTEXITCODE -ne 0) { throw "pytest failed" }
    }

    $ReleaseDir = if ($env:CARGO_TARGET_DIR) {
        Join-Path $env:CARGO_TARGET_DIR "release"
    } else {
        Join-Path $RepoRoot "clients\target\release"
    }

    if ($Task -in @("All", "Build")) {
        Write-Host "Building freefall-windows release binary ..."
        & cargo build --locked --manifest-path "clients\Cargo.toml" -p freefall-windows --release
        if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }
        $ExePath = Join-Path $ReleaseDir "freefall-windows.exe"
        Write-Host "Built: $ExePath"
    }

    if ($Task -in @("All", "Package")) {
        Write-Host "Building Windows MSI installer ..."
        & (Join-Path $RepoRoot "clients\windows\packaging\build-msi.ps1") -HostPython $Py
        if ($LASTEXITCODE -ne 0) { throw "build-msi.ps1 failed" }

        if ($PortableZip) {
            $StageDir = Join-Path $RepoRoot "clients\windows\packaging\out\stage"
            $ZipPath = Join-Path $RepoRoot "clients\windows\packaging\out\freefall-windows-portable.zip"
            if (Test-Path -LiteralPath $ZipPath) {
                Remove-Item -LiteralPath $ZipPath -Force
            }
            Compress-Archive -Path (Join-Path $StageDir "*") -DestinationPath $ZipPath
            Write-Host "Created portable archive: $ZipPath"
        }
    }
} finally {
    Pop-Location
}
