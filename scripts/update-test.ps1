# An update started while the old Fujicloud is still closing waits for it,
# rather than stopping with "Failed to kill Fujicloud. Please close it first
# then try again" (see src-tauri/windows/hooks.nsh).
#
#   pwsh scripts/update-test.ps1 [-Installer <setup.exe>]
param(
    [string]$Installer = (Get-ChildItem 'target/release/bundle/nsis/*-setup.exe' | Select-Object -First 1).FullName
)
$ErrorActionPreference = 'Stop'

function Find-App {
    Get-ChildItem (Join-Path $env:LOCALAPPDATA 'Fujicloud') -Recurse -Filter '*.exe' -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -notmatch 'uninstall' } | Select-Object -First 1
}
$exe = Find-App
if (-not $exe) {
    Start-Process $Installer -ArgumentList '/S' -Wait
    $exe = Find-App
}
if (-not $exe) { throw 'Fujicloud is not installed' }
Get-Process -Name $exe.BaseName -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Seconds 2

# Stands in for a Fujicloud slow to close: its program file stays in use for
# 15 seconds after the update starts.
$hold = Start-Job -ArgumentList $exe.FullName -ScriptBlock {
    param($path)
    $file = [IO.File]::Open($path, 'Open', 'Read', 'Read')
    Start-Sleep -Seconds 15
    $file.Close()
}
$deadline = (Get-Date).AddSeconds(60)
$held = $false
while (-not $held -and (Get-Date) -lt $deadline) {
    Start-Sleep -Milliseconds 300
    try {
        $probe = [IO.File]::Open($exe.FullName, 'Open', 'ReadWrite', 'ReadWrite')
        $probe.Close()
    } catch {
        $held = $true
    }
}
if (-not $held) { throw "couldn't keep $($exe.FullName) in use for the test" }

$watch = [Diagnostics.Stopwatch]::StartNew()
$run = Start-Process $Installer -ArgumentList '/S', '/UPDATE' -Wait -PassThru
$watch.Stop()
Receive-Job $hold -Wait -ErrorAction SilentlyContinue | Out-Null
$took = [int]$watch.Elapsed.TotalSeconds
Write-Host "update finished in $took s with exit code $($run.ExitCode)"
if ($run.ExitCode -ne 0) {
    throw "the update stopped (exit code $($run.ExitCode)) while the old Fujicloud was still closing"
}
# Without the wait, the installer's own check ends whatever holds the file
# straight away (or gives up): it must have waited for it instead.
if ($took -lt 8) { throw "the update didn't wait for the old Fujicloud to close ($took s)" }
if (-not (Test-Path $exe.FullName)) { throw 'Fujicloud is missing after the update' }
Write-Host 'the update waited for the old Fujicloud to close, then installed'
