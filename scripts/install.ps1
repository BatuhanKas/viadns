$ErrorActionPreference = "Stop"

$Repo = "BatuhanKas/viadns"
$Asset = "viadns-windows-x86_64.zip"
$InstallDir = Join-Path $env:LOCALAPPDATA "Programs\ViaDNS"
$TmpDir = Join-Path $env:TEMP ("viadns-install-" + [Guid]::NewGuid().ToString("N"))
$ZipPath = Join-Path $TmpDir $Asset

try {
    $InternetSettingsPath = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Internet Settings"
    # ViaDNS notes its port while protection is on. It moves if another program uses 8080.
    $OwnPort = 8080
    $RecordPath = Join-Path $env:LOCALAPPDATA "ViaDNS\proxy.json"
    if (Test-Path $RecordPath) {
        try { $OwnPort = [int](Get-Content -Raw -Path $RecordPath | ConvertFrom-Json).port } catch { }
    }
    $OwnProxy = "(^|;)\s*(https=)?127\.0\.0\.1:${OwnPort}\s*(;|$)"
    $InternetSettings = Get-ItemProperty -Path $InternetSettingsPath
    $UsesOwnProxy = $InternetSettings.ProxyEnable -eq 1 -and $InternetSettings.ProxyServer -match $OwnProxy
    $WasProtecting = $UsesOwnProxy -and (Get-Process -Name "viadns" -ErrorAction SilentlyContinue)
    if ($UsesOwnProxy -and -not $WasProtecting) {
        # Left behind by a ViaDNS that died. The download below would fail through it.
        Set-ItemProperty -Path $InternetSettingsPath -Name ProxyEnable -Value 0
    }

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
    $InternetSettings = Get-ItemProperty -Path $InternetSettingsPath
    if ($InternetSettings.ProxyServer -match $OwnProxy) {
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
    if ($WasProtecting) {
        Start-Process -FilePath $TrayExe -WorkingDirectory $InstallDir -ArgumentList "--autostart"
    } else {
        Start-Process -FilePath $TrayExe -WorkingDirectory $InstallDir
    }
    Write-Host "Done. Look for the ViaDNS icon in your bottom-right system tray."
}
finally {
    if (Test-Path $TmpDir) {
        Remove-Item -Path $TmpDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
