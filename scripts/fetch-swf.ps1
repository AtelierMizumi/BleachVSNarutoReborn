[CmdletBinding()]
param(
    [string]$OutputPath = "",
    [switch]$UseCacheDir
)

$ErrorActionPreference = "Stop"

$SwfUrl = "https://raw.githubusercontent.com/naptestdev/bleach-vs-naruto-3.3/master/game.swf"
$ExpectedSize = 69431196
$ExpectedBlobSha1 = "159c1176515dd31ea24c9f1dbc856c7f8021d09d"

if ([string]::IsNullOrWhiteSpace($OutputPath)) {
    if ($UseCacheDir) {
        $OutputPath = Join-Path $env:LOCALAPPDATA "bvn-reborn\game.swf"
    } else {
        $RootDir = Split-Path -Parent $PSScriptRoot
        $OutputPath = Join-Path $RootDir "assets\game.swf"
    }
}

function Test-BvnSwf {
    param([string]$Path)

    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        return $false
    }

    $Info = Get-Item -LiteralPath $Path
    if ($Info.Length -ne $ExpectedSize) {
        Write-Warning "Size mismatch for $Path`: got $($Info.Length), expected $ExpectedSize"
        return $false
    }

    $Header = [System.Text.Encoding]::ASCII.GetBytes("blob $ExpectedSize`0")
    $Sha1 = [System.Security.Cryptography.SHA1]::Create()
    try {
        $Sha1.TransformBlock($Header, 0, $Header.Length, $null, 0) | Out-Null
        $Stream = [System.IO.File]::OpenRead($Path)
        try {
            $Buffer = New-Object byte[] 65536
            while (($Read = $Stream.Read($Buffer, 0, $Buffer.Length)) -gt 0) {
                $Sha1.TransformBlock($Buffer, 0, $Read, $null, 0) | Out-Null
            }
        } finally {
            $Stream.Dispose()
        }
        $Sha1.TransformFinalBlock([byte[]]::new(0), 0, 0) | Out-Null
        $ActualSha1 = ([System.BitConverter]::ToString($Sha1.Hash) -replace "-", "").ToLowerInvariant()
    } finally {
        $Sha1.Dispose()
    }

    if ($ActualSha1 -ne $ExpectedBlobSha1) {
        Write-Warning "Git-blob SHA-1 mismatch for $Path`: got $ActualSha1, expected $ExpectedBlobSha1"
        return $false
    }

    Write-Host "[bvn-fetch] Verified $Path ($ExpectedSize bytes, git-blob sha1 $ActualSha1)" -ForegroundColor Green
    return $true
}

if (Test-BvnSwf -Path $OutputPath) {
    exit 0
}

$ParentDir = Split-Path -Parent $OutputPath
if (-not (Test-Path -LiteralPath $ParentDir)) {
    New-Item -ItemType Directory -Path $ParentDir -Force | Out-Null
}

$TmpPath = "$OutputPath.part"
if (Test-Path -LiteralPath $TmpPath) {
    Remove-Item -LiteralPath $TmpPath -Force
}

Write-Host "[bvn-fetch] Downloading game.swf to $OutputPath..." -ForegroundColor Cyan
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
Invoke-WebRequest -Uri $SwfUrl -OutFile $TmpPath -UseBasicParsing

if (-not (Test-BvnSwf -Path $TmpPath)) {
    Remove-Item -LiteralPath $TmpPath -Force -ErrorAction SilentlyContinue
    throw "Downloaded game.swf failed size/checksum verification."
}

if (Test-Path -LiteralPath $OutputPath) {
    Remove-Item -LiteralPath $OutputPath -Force
}
Move-Item -LiteralPath $TmpPath -Destination $OutputPath -Force
Write-Host "[bvn-fetch] Saved verified game.swf -> $OutputPath" -ForegroundColor Green
