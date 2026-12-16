[CmdletBinding()]
param(
    [string]$Version = $(if ($env:BVN_VERSION) { $env:BVN_VERSION } else { "latest" }),
    [string]$InstallDir = $(if ($env:BVN_INSTALL_DIR) { $env:BVN_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA "Programs\bvn-reborn" }),
    [switch]$WithSwf = ($env:BVN_WITH_SWF -eq "1"),
    [switch]$NoShortcut = ($env:BVN_NO_SHORTCUT -eq "1"),
    [switch]$NoPath = ($env:BVN_NO_PATH -eq "1"),
    [switch]$DryRun = ($env:BVN_DRY_RUN -eq "1"),
    [switch]$Uninstall = ($env:BVN_UNINSTALL -eq "1"),
    [switch]$Purge = ($env:BVN_PURGE -eq "1")
)

$ErrorActionPreference = "Stop"
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$Repo = "AtelierMizumi/BleachVSNarutoReborn"
$AppName = "Bleach vs Naruto 3.3 Reborn"
$ShortcutPath = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\$AppName.lnk"
$CacheDir = Join-Path $env:LOCALAPPDATA "bvn-reborn"

function Write-Log {
    param([string]$Message)
    Write-Host "[bvn-install] $Message"
}

function Remove-UserPathEntry {
    param([string]$Entry)
    $Current = [Environment]::GetEnvironmentVariable("Path", "User")
    if ([string]::IsNullOrEmpty($Current)) { return }
    $Normalized = $Entry.TrimEnd("\")
    $Filtered = ($Current -split ";" | Where-Object {
        $_.Trim() -ne "" -and ($_.Trim().TrimEnd("\") -ine $Normalized)
    })
    [Environment]::SetEnvironmentVariable("Path", ($Filtered -join ";"), "User")
}

function Add-UserPathEntry {
    param([string]$Entry)
    $Current = [Environment]::GetEnvironmentVariable("Path", "User")
    $Parts = @()
    if (-not [string]::IsNullOrEmpty($Current)) {
        $Parts = $Current -split ";" | Where-Object { $_.Trim() -ne "" }
    }
    $Normalized = $Entry.TrimEnd("\")
    foreach ($p in $Parts) {
        if ($p.Trim().TrimEnd("\") -ie $Normalized) {
            return
        }
    }
    $Updated = ($Parts + $Entry) -join ";"
    [Environment]::SetEnvironmentVariable("Path", $Updated, "User")
    Write-Log "Added '$Entry' to User PATH."
}

if ($Uninstall) {
    Write-Log "Uninstalling $AppName..."
    if (Test-Path -LiteralPath $ShortcutPath) {
        if ($DryRun) { Write-Log "[dry-run] Remove $ShortcutPath" }
        else { Remove-Item -LiteralPath $ShortcutPath -Force }
    }
    if (-not $NoPath) {
        if ($DryRun) { Write-Log "[dry-run] Remove '$InstallDir' from User PATH" }
        else { Remove-UserPathEntry -Entry $InstallDir }
    }
    if (Test-Path -LiteralPath $InstallDir) {
        if ($DryRun) { Write-Log "[dry-run] Remove directory $InstallDir" }
        else { Remove-Item -LiteralPath $InstallDir -Recurse -Force }
    }
    if ($Purge) {
        $CfgDir = Join-Path $env:APPDATA "bvn-reborn"
        foreach ($d in @($CacheDir, $CfgDir)) {
            if (Test-Path -LiteralPath $d) {
                if ($DryRun) { Write-Log "[dry-run] Purge $d" }
                else { Remove-Item -LiteralPath $d -Recurse -Force }
            }
        }
    } else {
        Write-Log "Preserved cached game.swf, config, and saves (pass -Purge to delete them)."
    }
    Write-Log "Uninstall complete."
    exit 0
}

if ($Version -eq "latest") {
    if ($DryRun) {
        Write-Log "[dry-run] Would resolve latest release from https://api.github.com/repos/$Repo/releases/latest"
    } else {
        $Release = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/latest" -Headers @{ Accept = "application/vnd.github+json" }
        $Version = $Release.tag_name
        if ([string]::IsNullOrWhiteSpace($Version)) {
            throw "Could not resolve latest release tag. Pass -Version v0.1.0 explicitly."
        }
    }
}

$PkgName = "bvn-reborn-$Version-windows-x86_64.zip"
$BaseUrl = "https://github.com/$Repo/releases/download/$Version"

if ($DryRun) {
    Write-Log "[dry-run] Would download $BaseUrl/$PkgName"
    Write-Log "[dry-run] Would verify SHA-256 and extract to $InstallDir"
    if (-not $NoPath) { Write-Log "[dry-run] Would add $InstallDir to User PATH" }
    if (-not $NoShortcut) { Write-Log "[dry-run] Would create shortcut $ShortcutPath" }
    if ($WithSwf) { Write-Log "[dry-run] Would fetch verified game.swf -> $CacheDir\game.swf" }
    exit 0
}

$TmpDir = Join-Path ([System.IO.Path]::GetTempPath()) ("bvn-install-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $TmpDir -Force | Out-Null

try {
    $ZipPath = Join-Path $TmpDir $PkgName
    $SumsPath = Join-Path $TmpDir "SHA256SUMS-windows-x86_64.txt"

    Write-Log "Downloading $PkgName ($Version)..."
    Invoke-WebRequest -Uri "$BaseUrl/$PkgName" -OutFile $ZipPath -UseBasicParsing

    try {
        Invoke-WebRequest -Uri "$BaseUrl/SHA256SUMS-windows-x86_64.txt" -OutFile $SumsPath -UseBasicParsing
        $ExpectedLine = Get-Content -LiteralPath $SumsPath | Where-Object { $_ -match [regex]::Escape($PkgName) } | Select-Object -First 1
        if ($ExpectedLine) {
            $ExpectedHash = ($ExpectedLine -split "\s+")[0].ToLowerInvariant()
            $ActualHash = (Get-FileHash -LiteralPath $ZipPath -Algorithm SHA256).Hash.ToLowerInvariant()
            if ($ActualHash -ne $ExpectedHash) {
                throw "SHA-256 mismatch for $PkgName`: expected $ExpectedHash, got $ActualHash"
            }
            Write-Log "SHA-256 verified: $ActualHash"
        }
    } catch {
        if ($_.Exception.Message -match "SHA-256 mismatch") { throw }
        Write-Warning "Checksum verification skipped ($($_.Exception.Message))"
    }

    $ExtractDir = Join-Path $TmpDir "extract"
    Expand-Archive -LiteralPath $ZipPath -DestinationPath $ExtractDir -Force

    $ExeItem = Get-ChildItem -Path $ExtractDir -Filter "bvn-reborn.exe" -Recurse | Select-Object -First 1
    if (-not $ExeItem) {
        throw "Extracted archive does not contain bvn-reborn.exe"
    }
    $PayloadRoot = $ExeItem.DirectoryName

    New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
    Copy-Item -Path (Join-Path $PayloadRoot "*") -Destination $InstallDir -Recurse -Force
    Write-Log "Installed bvn-reborn.exe -> $InstallDir\bvn-reborn.exe"

    if (-not $NoPath) {
        Add-UserPathEntry -Entry $InstallDir
    }

    if (-not $NoShortcut) {
        $Shell = New-Object -ComObject WScript.Shell
        $Shortcut = $Shell.CreateShortcut($ShortcutPath)
        $Shortcut.TargetPath = Join-Path $InstallDir "bvn-reborn.exe"
        $Shortcut.WorkingDirectory = $InstallDir
        $Shortcut.Description = $AppName
        $Shortcut.Save()
        Write-Log "Created Start Menu shortcut -> $ShortcutPath"
    }

    if ($WithSwf) {
        $FetchScript = Join-Path $InstallDir "scripts\fetch-swf.ps1"
        if (Test-Path -LiteralPath $FetchScript) {
            Write-Log "Fetching & verifying standalone game.swf..."
            & $FetchScript -UseCacheDir
        } else {
            Write-Warning "scripts\fetch-swf.ps1 missing; fetch game.swf manually."
        }
    }

    Write-Host ""
    Write-Log "Done! Open a new terminal and run 'bvn-reborn', or launch from the Start Menu."
    if (-not $WithSwf) {
        Write-Log "Guests do not need game.swf. Hosts/Offline players can run:"
        Write-Log "  & `"$InstallDir\scripts\fetch-swf.ps1`" -UseCacheDir"
    }
} finally {
    Remove-Item -LiteralPath $TmpDir -Recurse -Force -ErrorAction SilentlyContinue
}
