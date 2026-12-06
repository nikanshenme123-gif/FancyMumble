<#
.SYNOPSIS
    FancyMumble one-command release script.

.DESCRIPTION
    Bumps version numbers across all 5 manifest/lock files, refreshes Cargo.lock,
    runs pre-release checks, commits "release: v<Version>", creates tag "v<Version>",
    and pushes both main and the tag to trigger GitHub Actions Release (Windows).

.EXAMPLE
    .\scripts\release.ps1 0.3.2
    .\scripts\release.ps1 0.3.3 -FullCheck
    .\scripts\release.ps1 0.3.3 -DryRun
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true, Position = 0)]
    [string]$Version,

    [switch]$FullCheck,
    [switch]$NoPush,
    [switch]$DryRun
)

$ErrorActionPreference = "Stop"

if ($Version -notmatch '^\d+\.\d+\.\d+$') {
    throw "Invalid version '$Version'. Expected SemVer format X.Y.Z (e.g. 0.3.2)."
}

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Push-Location $repoRoot

function Invoke-Checked {
    param(
        [Parameter(Mandatory = $true)][string]$Label,
        [Parameter(Mandatory = $true)][scriptblock]$Command
    )
    Write-Host "==> $Label" -ForegroundColor Cyan
    & $Command
    if ($LASTEXITCODE -ne 0) {
        throw "Step failed ($LASTEXITCODE): $Label"
    }
}

function Update-RegexOnce {
    param(
        [Parameter(Mandatory = $true)][string]$RelativePath,
        [Parameter(Mandatory = $true)][string]$Pattern,
        [Parameter(Mandatory = $true)][string]$Replacement,
        [switch]$DryRunMode
    )
    $fullPath = Join-Path $repoRoot $RelativePath
    $content = [System.IO.File]::ReadAllText($fullPath, [System.Text.UTF8Encoding]::new($false))
    $re = [regex]::new($Pattern, [System.Text.RegularExpressions.RegexOptions]::Multiline)
    if (-not $re.IsMatch($content)) {
        throw "Could not match pattern in ${RelativePath}: $Pattern"
    }
    $updated = $re.Replace($content, $Replacement, 1)
    if ($DryRunMode) {
        Write-Host "  [DRY-RUN] would update $RelativePath" -ForegroundColor Yellow
        return
    }
    [System.IO.File]::WriteAllText($fullPath, $updated, [System.Text.UTF8Encoding]::new($false))
    Write-Host "  updated $RelativePath"
}

try {
    $branch = (git rev-parse --abbrev-ref HEAD).Trim()
    if ($LASTEXITCODE -ne 0) { throw "Failed to detect git branch." }
    if ($branch -ne "main") {
        throw "Must be on branch 'main' (currently on '$branch')."
    }

    $dirty = git status --porcelain
    if ($LASTEXITCODE -ne 0) { throw "git status failed." }
    if ($dirty) {
        throw "Working tree is not clean. Commit or stash your changes before releasing.`n$($dirty -join "`n")"
    }

    $tag = "v$Version"
    $existingTag = (git tag -l $tag | Out-String).Trim()
    if ($existingTag) {
        throw "Git tag '$tag' already exists locally."
    }

    Write-Host "Preparing FancyMumble release $tag ..." -ForegroundColor Green

    Update-RegexOnce -RelativePath "crates/mumble-tauri/tauri.conf.json" `
        -Pattern '"version":\s*"[^"]+"' `
        -Replacement "`"version`": `"$Version`"" `
        -DryRunMode:$DryRun

    Update-RegexOnce -RelativePath "crates/mumble-tauri/Cargo.toml" `
        -Pattern '(?s)(\[package\]\r?\nname\s*=\s*"mumble-tauri"\r?\nversion\s*=\s*")[^"]+(")' `
        -Replacement "`${1}$Version`${2}" `
        -DryRunMode:$DryRun

    Update-RegexOnce -RelativePath "crates/mumble-protocol/Cargo.toml" `
        -Pattern '(?s)(\[package\]\r?\nname\s*=\s*"mumble-protocol"\r?\nversion\s*=\s*")[^"]+(")' `
        -Replacement "`${1}$Version`${2}" `
        -DryRunMode:$DryRun

    Update-RegexOnce -RelativePath "crates/mumble-tauri/ui/package.json" `
        -Pattern '("name":\s*"mumble-tauri-ui",\s*\r?\n\s*"private":\s*true,\s*\r?\n\s*"version":\s*")[^"]+(")' `
        -Replacement "`${1}$Version`${2}" `
        -DryRunMode:$DryRun

    Update-RegexOnce -RelativePath "crates/mumble-tauri/ui/package-lock.json" `
        -Pattern '(?s)("name":\s*"mumble-tauri-ui",\s*\r?\n\s*"version":\s*")[^"]+(".*?"":\s*\{\s*\r?\n\s*"name":\s*"mumble-tauri-ui",\s*\r?\n\s*"version":\s*")[^"]+(")' `
        -Replacement "`${1}$Version`${2}$Version`${3}" `
        -DryRunMode:$DryRun

    if ($DryRun) {
        Write-Host "==> [DRY-RUN] would run: cargo check --workspace" -ForegroundColor Yellow
        Write-Host "==> [DRY-RUN] would run: npx.cmd tsc --noEmit (in crates/mumble-tauri/ui)" -ForegroundColor Yellow
        if ($FullCheck) {
            Write-Host "==> [DRY-RUN] would run FullCheck: npm.cmd run lint, npx.cmd vitest run, cargo test --workspace" -ForegroundColor Yellow
        }
        Write-Host "==> [DRY-RUN] would git add the 6 version/lock files, commit 'release: $tag', tag '$tag'" -ForegroundColor Yellow
        if (-not $NoPush) {
            Write-Host "==> [DRY-RUN] would run: git push origin main && git push origin $tag" -ForegroundColor Yellow
        }
        Write-Host "[DRY-RUN] completed cleanly." -ForegroundColor Green
        return
    }

    Invoke-Checked "Rust workspace check & Cargo.lock sync (cargo check --workspace)" {
        cargo check --workspace
    }

    $uiDir = Join-Path $repoRoot "crates/mumble-tauri/ui"
    Push-Location $uiDir
    try {
        Invoke-Checked "TypeScript check (npx.cmd tsc --noEmit)" {
            npx.cmd tsc --noEmit
        }
        if ($FullCheck) {
            Invoke-Checked "ESLint check (npm.cmd run lint)" {
                npm.cmd run lint
            }
            Invoke-Checked "Frontend unit tests (npx.cmd vitest run)" {
                npx.cmd vitest run
            }
        }
    }
    finally {
        Pop-Location
    }

    if ($FullCheck) {
        Invoke-Checked "Rust workspace tests (cargo test --workspace)" {
            cargo test --workspace
        }
    }

    $releaseFiles = @(
        "crates/mumble-tauri/tauri.conf.json",
        "crates/mumble-tauri/Cargo.toml",
        "crates/mumble-protocol/Cargo.toml",
        "crates/mumble-tauri/ui/package.json",
        "crates/mumble-tauri/ui/package-lock.json",
        "Cargo.lock"
    )

    Invoke-Checked "Stage version files" {
        git add -- @releaseFiles
    }
    Invoke-Checked "Commit release $tag" {
        git commit -m "release: $tag"
    }
    Invoke-Checked "Create tag $tag" {
        git tag $tag
    }

    if (-not $NoPush) {
        Invoke-Checked "Push main branch" {
            git push origin main
        }
        Invoke-Checked "Push tag $tag (triggers Release workflow)" {
            git push origin $tag
        }
    } else {
        Write-Host "Skipped push (-NoPush set). Run later: git push origin main; git push origin $tag" -ForegroundColor Yellow
    }

    Write-Host ""
    Write-Host "Release $tag triggered successfully!" -ForegroundColor Green
    Write-Host "  Actions : https://github.com/nikanshenme123-gif/FancyMumble/actions"
    Write-Host "  Endpoint: https://turinxz.dadian.dpdns.org/fancymumble/releases/latest/download/latest.json"
}
finally {
    Pop-Location
}