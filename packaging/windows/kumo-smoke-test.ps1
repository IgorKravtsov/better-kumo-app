#requires -Version 7
param([Parameter(Mandatory)][string]$Setup)
$ErrorActionPreference = 'Stop'

$app = Join-Path $env:LOCALAPPDATA 'Programs\Kumo'
$exe = Join-Path $app 'Kumo.exe'
$log = Join-Path ($env:RUNNER_TEMP ?? $env:TEMP) 'kumo-setup.log'

function Install {
    $p = Start-Process $Setup -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/LOG=`"$log`"" -Wait -PassThru
    if ($p.ExitCode -ne 0) { Get-Content $log; throw "setup exited with $($p.ExitCode)" }
}
function Wait-Until([scriptblock]$Condition, [string]$What) {
    for ($i = 0; $i -lt 60; $i++) { if (& $Condition) { return }; Start-Sleep -Milliseconds 500 }
    throw "timed out: $What"
}

Install
foreach ($f in 'Kumo.exe', 'kumo-mcp.exe', 'unins000.exe') {
    if (-not (Test-Path (Join-Path $app $f))) { throw "missing $f" }
}
if (-not (Test-Path (Join-Path ([Environment]::GetFolderPath('Programs')) 'Better Kumo Desktop.lnk'))) { throw 'no Start menu shortcut' }
if (Select-String -Path $exe, (Join-Path $app 'kumo-mcp.exe') -Pattern 'VCRUNTIME140' -SimpleMatch -Quiet) { throw 'linked to the VC++ runtime DLL' }
& (Join-Path $app 'kumo-mcp.exe') --version
if ($LASTEXITCODE -ne 0) { throw "kumo-mcp --version exited with $LASTEXITCODE" }
Write-Host "Installed to $app"

# A fresh data folder: the sign-in screen, no session of the runner's.
$env:KUMO_DATA_DIR = Join-Path ($env:RUNNER_TEMP ?? $env:TEMP) 'kumo-data'
Start-Process $exe
Start-Sleep -Seconds 10
if (-not (Get-Process 'Kumo' -ErrorAction SilentlyContinue)) { throw 'Kumo did not keep running' }

# An update closes the running app.
Install
Wait-Until { -not (Get-Process 'Kumo' -ErrorAction SilentlyContinue) } 'the update closes the app'
Write-Host 'Updated over the running app'

Start-Process $exe
Start-Sleep -Seconds 5
$p = Start-Process (Join-Path $app 'unins000.exe') -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART' -Wait -PassThru
if ($p.ExitCode -ne 0) { throw "uninstaller exited with $($p.ExitCode)" }
Wait-Until { -not (Test-Path $app) } 'the uninstaller removes the app folder'
if (Get-Process 'Kumo' -ErrorAction SilentlyContinue) { throw 'Kumo still runs after the uninstall' }
Write-Host 'Uninstalled cleanly'
