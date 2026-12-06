<#
.SYNOPSIS
    One-click release packaging script for FancyMumble (Windows portable ZIP & Android APK).

.EXAMPLE
    .\scripts\pack-release.ps1
    .\scripts\pack-release.ps1 -Target windows
    .\scripts\pack-release.ps1 -Target windows -SkipFrontend
    .\scripts\pack-release.ps1 -Target android -AndroidAbi "aarch64,armv7"
#>
param(
    [ValidateSet("all", "windows", "android")]
    [string]$Target = "all",

    [string]$AndroidAbi = "aarch64",

    [switch]$SkipFrontend
)

$ErrorActionPreference = "Stop"

$Root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$TauriDir = Join-Path $Root "crates\mumble-tauri"
$UiDir = Join-Path $TauriDir "ui"
$DistDir = Join-Path $Root "dist"
$TimingFile = Join-Path $DistDir ".build-timing.json"

$TauriConf = Get-Content (Join-Path $TauriDir "tauri.conf.json") -Raw | ConvertFrom-Json
$Version = $TauriConf.version

New-Item -ItemType Directory -Force -Path $DistDir | Out-Null

function Format-Duration {
    param([double]$Seconds)
    $sec = [int][Math]::Max(0, [Math]::Round($Seconds))
    $ts = [TimeSpan]::FromSeconds($sec)
    if ($ts.TotalHours -ge 1) {
        return "{0:00}:{1:00}:{2:00}" -f [int]$ts.TotalHours, $ts.Minutes, $ts.Seconds
    }
    return "{0:00}:{1:00}" -f $ts.Minutes, $ts.Seconds
}

function Get-EstimatedSeconds {
    param(
        [string]$Key,
        [int]$DefaultSeconds
    )
    if (-not (Test-Path $TimingFile)) {
        return $DefaultSeconds
    }
    try {
        $json = Get-Content $TimingFile -Raw | ConvertFrom-Json
        $val = $json.PSObject.Properties[$Key].Value
        if ($val -and ([double]$val -ge 5.0)) {
            return [double]$val
        }
    } catch {
        # Corrupt or empty timing cache falls back cleanly to default.
    }
    return $DefaultSeconds
}

function Save-BuildTiming {
    param(
        [string]$Key,
        [double]$Seconds,
        [double]$MinRecordSeconds = 20.0
    )
    if ($Seconds -lt $MinRecordSeconds) {
        return
    }
    $map = @{}
    if (Test-Path $TimingFile) {
        try {
            $existing = Get-Content $TimingFile -Raw | ConvertFrom-Json
            foreach ($prop in $existing.PSObject.Properties) {
                $map[$prop.Name] = [double]$prop.Value
            }
        } catch {
            $map = @{}
        }
    }
    if ($map.ContainsKey($Key)) {
        $map[$Key] = [Math]::Round(0.6 * $Seconds + 0.4 * [double]$map[$Key], 1)
    } else {
        $map[$Key] = [Math]::Round($Seconds, 1)
    }
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($TimingFile, ($map | ConvertTo-Json -Depth 4), $utf8NoBom)
}

function Invoke-CargoWithProgress {
    param(
        [string[]]$CargoArgs,
        [string]$TimingKey,
        [int]$DefaultEstimateSeconds = 435,
        [string]$ActivityTitle = "FancyMumble v$Version 编译中"
    )

    $estTotal = Get-EstimatedSeconds -Key $TimingKey -DefaultSeconds $DefaultEstimateSeconds
    $idSuffix = [Guid]::NewGuid().ToString("N").Substring(0, 8)
    $outLog = Join-Path $env:TEMP "fancymumble-cargo-out-$idSuffix.log"
    $errLog = Join-Path $env:TEMP "fancymumble-cargo-err-$idSuffix.log"

    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $linkStartedAt = $null
    $currentCrate = "初始化依赖"
    $seenErrLines = 0
    $lastHeartbeatSec = -5.0

    Write-Host ("[info] 历史预估耗时约 {0}（支持实时阶段/剩余时间估算）" -f (Format-Duration $estTotal)) -ForegroundColor DarkCyan

    $proc = Start-Process -FilePath "cargo" -ArgumentList $CargoArgs -WorkingDirectory $Root `
        -NoNewWindow -PassThru -RedirectStandardOutput $outLog -RedirectStandardError $errLog
    # Cache the OS process handle immediately so PowerShell 5.1 (.NET Framework)
    # retains ExitCode even if the process exits between poll checks.
    $null = $proc.Handle

    try {
        while (-not $proc.HasExited) {
            Start-Sleep -Seconds 1

            if (Test-Path $errLog) {
                $lines = @(Get-Content $errLog -ErrorAction SilentlyContinue)
                if ($lines.Count -gt $seenErrLines) {
                    for ($i = $seenErrLines; $i -lt $lines.Count; $i++) {
                        $line = $lines[$i]
                        if ($line -match '^\s*(Compiling|Checking|Finished|Blocking)\s+([^\s(]+)') {
                            $currentCrate = $Matches[2]
                            Write-Host "  $($line.Trim())" -ForegroundColor DarkGray
                        } elseif ($line -match '^\s*(error(\[[^\]]+\])?:|warning:)') {
                            Write-Host "  $line" -ForegroundColor DarkYellow
                        }
                    }
                    $seenErrLines = $lines.Count
                }
            }

            $elapsed = $sw.Elapsed.TotalSeconds
            $linkProcs = @(Get-Process -Name "link","lld-link" -ErrorAction SilentlyContinue)
            $rustcProcs = @(Get-Process -Name "rustc" -ErrorAction SilentlyContinue)

            if ($linkProcs.Count -gt 0) {
                if ($null -eq $linkStartedAt) {
                    $linkStartedAt = $elapsed
                }
                $linkElapsed = $elapsed - $linkStartedAt
                $remaining = [Math]::Max(15.0, 60.0 - $linkElapsed)
                $pct = [Math]::Min(99, [Math]::Max(92, [int](92 + ($linkElapsed / 60.0) * 7)))
                $phase = "LTO 链接收尾中"
                $memMb = [int][Math]::Round(($linkProcs | Measure-Object -Property WorkingSet64 -Sum).Sum / 1MB)
            } elseif ($rustcProcs.Count -gt 0) {
                $phase = "编译 $currentCrate (优化/LTO)"
                $remaining = [Math]::Max(10.0, $estTotal - $elapsed)
                if ($elapsed -ge $estTotal) {
                    $pct = 91
                } else {
                    $pct = [Math]::Min(91, [Math]::Max(2, [int](($elapsed / $estTotal) * 90)))
                }
                $memMb = [int][Math]::Round(($rustcProcs | Measure-Object -Property WorkingSet64 -Sum).Sum / 1MB)
            } else {
                $phase = "Cargo 准备中 ($currentCrate)"
                $remaining = [Math]::Max(10.0, $estTotal - $elapsed)
                $pct = [Math]::Min(15, [Math]::Max(1, [int](($elapsed / $estTotal) * 90)))
                $memMb = 0
            }

            $statusText = "阶段: $phase | 已用 $(Format-Duration $elapsed) | 预计剩余 ~$(Format-Duration $remaining)"
            Write-Progress -Activity $ActivityTitle -Status $statusText -PercentComplete $pct -SecondsRemaining ([int]$remaining)

            if (($elapsed - $lastHeartbeatSec) -ge 5.0) {
                $lastHeartbeatSec = $elapsed
                $memInfo = if ($memMb -gt 0) { " | 内存 ${memMb} MB" } else { "" }
                Write-Host ("[进度 {0,2}%] 阶段: {1} | 已用 {2} | 预计剩余 ~{3}{4}" -f $pct, $phase, (Format-Duration $elapsed), (Format-Duration $remaining), $memInfo) -ForegroundColor Cyan
            }
        }

        Write-Progress -Activity $ActivityTitle -Completed
        $proc.WaitForExit()
        $proc.Refresh()
        $sw.Stop()
        $exitCode = $proc.ExitCode

        if (Test-Path $errLog) {
            $tailLines = @(Get-Content $errLog -ErrorAction SilentlyContinue)
            if ($exitCode -ne 0) {
                Write-Host "`n--- Cargo Error Output ---" -ForegroundColor Red
                $tailLines | ForEach-Object { Write-Host $_ -ForegroundColor Red }
            } elseif ($tailLines.Count -gt $seenErrLines) {
                for ($i = $seenErrLines; $i -lt $tailLines.Count; $i++) {
                    $line = $tailLines[$i]
                    if ($line -match '^\s*Finished\s+') {
                        Write-Host "  $($line.Trim())" -ForegroundColor Green
                    }
                }
            }
        }

        if ($exitCode -ne 0) {
            throw "cargo $($CargoArgs -join ' ') failed with exit code $exitCode"
        }

        Save-BuildTiming -Key $TimingKey -Seconds $sw.Elapsed.TotalSeconds -MinRecordSeconds 20.0
        Write-Host ("[done] Rust Release 编译完成，实际耗时 {0}" -f (Format-Duration $sw.Elapsed.TotalSeconds)) -ForegroundColor Green
    } finally {
        Write-Progress -Activity $ActivityTitle -Completed -ErrorAction SilentlyContinue
        Remove-Item $outLog, $errLog -Force -ErrorAction SilentlyContinue
    }
}

function Inject-BuildToolsToPath {
    $knownDirs = @(
        "C:\Program Files (x86)\Microsoft Visual Studio\18\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin",
        "C:\Program Files (x86)\Microsoft Visual Studio\18\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake\Ninja"
    )
    foreach ($d in $knownDirs) {
        if ((Test-Path $d) -and ($env:Path -notlike "*$d*")) {
            $env:Path = "$d;$env:Path"
            Write-Host "[env] Added Build Tool: $d" -ForegroundColor Cyan
        }
    }
    if ((Get-Command cmake -ErrorAction SilentlyContinue) -and (Get-Command ninja -ErrorAction SilentlyContinue)) {
        return
    }
    $vsRoots = @(
        "C:\Program Files (x86)\Microsoft Visual Studio",
        "C:\Program Files\Microsoft Visual Studio"
    )
    foreach ($vsRoot in $vsRoots) {
        if (-not (Test-Path $vsRoot)) { continue }
        if (-not (Get-Command cmake -ErrorAction SilentlyContinue)) {
            $cmake = Get-ChildItem $vsRoot -Recurse -Filter "cmake.exe" -ErrorAction SilentlyContinue | Select-Object -First 1
            if ($cmake) {
                $env:Path = "$($cmake.DirectoryName);$env:Path"
                Write-Host "[env] Added CMake: $($cmake.DirectoryName)" -ForegroundColor Cyan
            }
        }
        if (-not (Get-Command ninja -ErrorAction SilentlyContinue)) {
            $ninja = Get-ChildItem $vsRoot -Recurse -Filter "ninja.exe" -ErrorAction SilentlyContinue | Select-Object -First 1
            if ($ninja) {
                $env:Path = "$($ninja.DirectoryName);$env:Path"
                Write-Host "[env] Added Ninja: $($ninja.DirectoryName)" -ForegroundColor Cyan
            }
        }
    }
}

$TotalSw = [System.Diagnostics.Stopwatch]::StartNew()
Write-Host "=== FancyMumble v$Version Release Packager ===" -ForegroundColor Green

if (-not $SkipFrontend) {
    $feEst = Get-EstimatedSeconds -Key "frontend_build" -DefaultSeconds 10
    Write-Host ("[1/3] Building frontend (ui/dist, 预计 ~{0})..." -f (Format-Duration $feEst)) -ForegroundColor Yellow
    $feSw = [System.Diagnostics.Stopwatch]::StartNew()
    Push-Location $UiDir
    try {
        npm.cmd run build
        if ($LASTEXITCODE -ne 0) { throw "Frontend build failed with exit code $LASTEXITCODE" }
    } finally {
        Pop-Location
    }
    $feSw.Stop()
    Save-BuildTiming -Key "frontend_build" -Seconds $feSw.Elapsed.TotalSeconds -MinRecordSeconds 2.0
    Write-Host ("[done] Frontend built in {0}" -f (Format-Duration $feSw.Elapsed.TotalSeconds)) -ForegroundColor Green
}

$Artifacts = @()

if ($Target -eq "windows" -or $Target -eq "all") {
    Write-Host "[2/3] Building Windows portable release (custom-protocol)..." -ForegroundColor Yellow
    Invoke-CargoWithProgress `
        -CargoArgs @("build", "-p", "mumble-tauri", "--release", "--features", "custom-protocol") `
        -TimingKey "windows_cargo_release" `
        -DefaultEstimateSeconds 435 `
        -ActivityTitle "FancyMumble v$Version Windows Release 编译中"

    $ExeSrc = Join-Path $Root "target\release\mumble-tauri.exe"
    $WinStage = Join-Path $DistDir "FancyMumble-v$Version-windows-x64"
    $WinZip = Join-Path $DistDir "FancyMumble-v$Version-windows-x64.zip"

    if (Test-Path $WinStage) { Remove-Item $WinStage -Recurse -Force }
    if (Test-Path $WinZip) { Remove-Item $WinZip -Force }

    Write-Host ("正在压缩生成 {0}（约 5~10 秒）..." -f (Split-Path $WinZip -Leaf)) -ForegroundColor Yellow
    New-Item -ItemType Directory -Force -Path $WinStage | Out-Null
    Copy-Item $ExeSrc (Join-Path $WinStage "FancyMumble.exe") -Force
    Compress-Archive -Path "$WinStage\*" -DestinationPath $WinZip -CompressionLevel Optimal
    Remove-Item $WinStage -Recurse -Force

    $Artifacts += (Get-Item $WinZip)
}

if ($Target -eq "android" -or $Target -eq "all") {
    Write-Host "[3/3] Building Android Release APK ($AndroidAbi)..." -ForegroundColor Yellow
    Inject-BuildToolsToPath

    if (-not $env:ANDROID_HOME -or -not (Test-Path $env:ANDROID_HOME)) {
        $sdkCandidates = @(
            "$env:LOCALAPPDATA\Android\Sdk",
            "F:\Android\Sdk",
            "H:\Android\Sdk",
            "D:\Android\Sdk",
            "C:\Android\Sdk"
        ) | Where-Object { $_ -and (Test-Path $_) }
        if ($sdkCandidates.Count -gt 0) {
            $env:ANDROID_HOME = $sdkCandidates[0]
            Write-Host "[env] Detected ANDROID_HOME: $env:ANDROID_HOME" -ForegroundColor Cyan
        }
    }
    if ($env:ANDROID_HOME -and (-not $env:NDK_HOME -or -not (Test-Path $env:NDK_HOME))) {
        $ndkDir = Join-Path $env:ANDROID_HOME "ndk"
        if (Test-Path $ndkDir) {
            $latestNdk = Get-ChildItem $ndkDir -Directory -ErrorAction SilentlyContinue | Sort-Object Name -Descending | Select-Object -First 1
            if ($latestNdk) {
                $env:NDK_HOME = $latestNdk.FullName
                Write-Host "[env] Detected NDK_HOME: $env:NDK_HOME" -ForegroundColor Cyan
            }
        }
    }

    $AbiList = $AndroidAbi.Split(",") | ForEach-Object { $_.Trim() } | Where-Object { $_ }
    Push-Location $TauriDir
    try {
        & cargo tauri android build --apk -t $AbiList
        if ($LASTEXITCODE -ne 0) { throw "Android tauri build failed with exit code $LASTEXITCODE" }
    } finally {
        Pop-Location
    }

    $apkCandidates = @(
        (Join-Path $TauriDir "gen\android\app\build\outputs\apk\universal\release\app-universal-release.apk"),
        (Get-ChildItem (Join-Path $TauriDir "gen\android\app\build\outputs\apk") -Recurse -Filter "*.apk" -ErrorAction SilentlyContinue | Where-Object { $_.Name -match "release" } | Select-Object -First 1 -ExpandProperty FullName)
    ) | Where-Object { $_ -and (Test-Path $_) }

    $ApkSrc = $apkCandidates | Select-Object -First 1
    if (-not $ApkSrc) {
        throw "Expected APK not found under $TauriDir\gen\android\app\build\outputs\apk"
    }
    $ApkDst = Join-Path $DistDir "FancyMumble-v$Version-android.apk"
    Copy-Item $ApkSrc $ApkDst -Force
    $Artifacts += (Get-Item $ApkDst)
}

$TotalSw.Stop()
Write-Host ("`n=== Release Artifacts Ready (总耗时 {0}) ===" -f (Format-Duration $TotalSw.Elapsed.TotalSeconds)) -ForegroundColor Green
$Artifacts | Select-Object Name, @{Name="Size(MiB)";Expression={[math]::Round($_.Length / 1MB, 2)}}, LastWriteTime, FullName | Format-Table -AutoSize
