# Fork-only (arlen): get the latest Machining work and run SolidCraft.
# From C:\Dev\solidcraft:  .\scripts\arlen-pull-and-run.ps1
# If Windows blocks scripts: powershell -ExecutionPolicy Bypass -File .\scripts\arlen-pull-and-run.ps1
Set-Location (Split-Path -Parent $PSScriptRoot)
$app = Join-Path (Get-Location) "target\release\solidcraft.exe"

# Windows can't replace a program that is open, so the build would end with the old one still there.
function Wait-AppClosed {
    $told = $false
    while (Get-Process solidcraft -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $app }) {
        if (-not $told) {
            Write-Host "SolidCraft is open. Save your work and close it: this goes on by itself." -ForegroundColor Yellow
            $told = $true
        }
        Start-Sleep -Seconds 2
    }
}

git pull origin arlen
if ($LASTEXITCODE -ne 0) { Write-Host "git pull failed; nothing was built." -ForegroundColor Red; exit 1 }
git log -1 --oneline
Wait-AppClosed
Write-Host "Building. SolidCraft opens by itself when it is done: don't open it before that." -ForegroundColor Cyan
cargo build --release -p solidcraft
if ($LASTEXITCODE -ne 0) {
    # It may have been opened during the build: once it is closed only the last step is left.
    Wait-AppClosed
    cargo build --release -p solidcraft
}
if ($LASTEXITCODE -ne 0) {
    Write-Host "THE BUILD FAILED. SolidCraft was not updated: the old version is still there." -ForegroundColor Red
    exit 1
}
Write-Host "Updated. Starting SolidCraft." -ForegroundColor Green
cargo run --release -p solidcraft
