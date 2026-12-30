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

    # Force-stopping ViaDNS skips its proxy cleanup, which would leave Windows on a closed port.
    $InternetSettings = Get-ItemProperty -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Internet Settings"
    if ($InternetSettings.ProxyServer -match "(^|;)\s*(https=)?127\.0\.0\.1:8080\s*(;|$)") {
        & (Join-Path $InstallDir "viadns.exe") proxy-off | Out-Null
    }

    $TrayExe = Join-Path $InstallDir "viadns-tray.exe"

    # The Start Menu shortcut is what makes ViaDNS show up as an app in Windows Search.
    $WshShell = New-Object -ComObject WScript.Shell
    foreach ($Folder in "Desktop", "Programs") {
        $ShortcutPath = Join-Path ([Environment]::GetFolderPath($Folder)) "ViaDNS.lnk"
        $Shortcut = $WshShell.CreateShortcut($ShortcutPath)
        $Shortcut.TargetPath = $TrayExe
        $Shortcut.WorkingDirectory = $InstallDir
        $Shortcut.IconLocation = "$TrayExe,0"
        $Shortcut.Description = "ViaDNS encrypted DNS and DPI bypass proxy"
        $Shortcut.Save()
    }

    # Explorer may keep showing the cached generic icon of an older install.
    Start-Process -FilePath "ie4uinit.exe" -ArgumentList "-show" -ErrorAction SilentlyContinue

    Write-Host "Launching ViaDNS..."
    Start-Process -FilePath $TrayExe -WorkingDirectory $InstallDir
    Write-Host "Done. Look for the ViaDNS icon in your bottom-right system tray."
}
finally {
    if (Test-Path $TmpDir) {
        Remove-Item -Path $TmpDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
