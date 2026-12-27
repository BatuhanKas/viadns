$ErrorActionPreference = "Stop"

$Repo = "BatuhanKas/viadns"
$Asset = "viadns-windows-x86_64.zip"
$InstallDir = Join-Path $env:LOCALAPPDATA "Programs\ViaDNS"
$TmpDir = Join-Path $env:TEMP ("viadns-install-" + [Guid]::NewGuid().ToString("N"))
$ZipPath = Join-Path $TmpDir $Asset

try {
    New-Item -ItemType Directory -Force -Path $TmpDir | Out-Null
    Write-Host "Downloading latest $Asset from $Repo..."
    Invoke-WebRequest -Uri "https://github.com/$Repo/releases/latest/download/$Asset" -OutFile $ZipPath

    Write-Host "Stopping any running ViaDNS processes..."
    Get-Process -Name "viadns-tray", "viadns" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 300

    Write-Host "Installing to $InstallDir..."
    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    Expand-Archive -Path $ZipPath -DestinationPath $InstallDir -Force

    $TrayExe = Join-Path $InstallDir "viadns-tray.exe"

    # Create a Desktop shortcut for easy relaunching.
    $Desktop = [Environment]::GetFolderPath("Desktop")
    $ShortcutPath = Join-Path $Desktop "ViaDNS.lnk"
    $WshShell = New-Object -ComObject WScript.Shell
    $Shortcut = $WshShell.CreateShortcut($ShortcutPath)
    $Shortcut.TargetPath = $TrayExe
    $Shortcut.WorkingDirectory = $InstallDir
    $Shortcut.Description = "ViaDNS encrypted DNS and DPI bypass proxy"
    $Shortcut.Save()

    Write-Host "Launching ViaDNS..."
    Start-Process -FilePath $TrayExe -WorkingDirectory $InstallDir
    Write-Host "Done. Look for the ViaDNS icon in your bottom-right system tray."
}
finally {
    if (Test-Path $TmpDir) {
        Remove-Item -Path $TmpDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
