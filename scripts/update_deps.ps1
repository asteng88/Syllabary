<#
.SYNOPSIS
    Offline fallback Dependency & Toolchain Updater for Syllabary.
.DESCRIPTION
    Updates ModernUI (packages/modernrust), Cargo crates, Rust toolchain (rustup), and optional CLIs (agy).
    Run this script from PowerShell if an in-app update hits Windows file locks.
.PARAMETER Target
    Target component to update: all, modernui, cargo, rustup, agy. Default: all.
#>
[CmdletBinding()]
param(
    [ValidateSet("all", "modernui", "cargo", "rustup", "agy")]
    [string]$Target = "all"
)

$ErrorActionPreference = "Continue"
$RepoRoot = Split-Path -Parent $PSScriptRoot
$AppDir = Join-Path $RepoRoot "app"
$LocalModernUI = Join-Path (Split-Path -Parent $RepoRoot) "ModernUI"

function Write-Section([string]$Title) {
    Write-Host ""
    Write-Host "=== $Title ===" -ForegroundColor Cyan
}

function Invoke-Step([string]$Name, [scriptblock]$Action) {
    Write-Section $Name
    try {
        & $Action
        if ($LASTEXITCODE -and $LASTEXITCODE -ne 0) {
            Write-Host "[WARNING] $Name exited with code $LASTEXITCODE" -ForegroundColor Yellow
        } else {
            Write-Host "[OK] $Name finished." -ForegroundColor Green
        }
    } catch {
        Write-Host "[ERROR] ${Name}: $($_.Exception.Message)" -ForegroundColor Red
    }
}

Write-Host "Syllabary Dependency Updater (Target: $Target)" -ForegroundColor White
Write-Host "App directory: $AppDir" -ForegroundColor DarkGray

if ($Target -in @("all", "modernui")) {
    Invoke-Step "ModernUI (packages/modernrust)" {
        if (Test-Path (Join-Path $LocalModernUI ".git")) {
            Write-Host "Pulling latest ModernUI at $LocalModernUI"
            Push-Location $LocalModernUI
            try {
                git pull --ff-only
            } finally {
                Pop-Location
            }
        }
        Push-Location $AppDir
        try {
            cargo update -p modernrust
        } finally {
            Pop-Location
        }
    }
}

if ($Target -in @("all", "cargo")) {
    Invoke-Step "Cargo Crates (Cargo.lock)" {
        Push-Location $AppDir
        try {
            cargo update
        } finally {
            Pop-Location
        }
    }
}

if ($Target -in @("all", "rustup")) {
    Invoke-Step "Rust Toolchain (rustup)" {
        if (Get-Command rustup -ErrorAction SilentlyContinue) {
            rustup update
        } else {
            Write-Host "rustup not found on PATH; skipping." -ForegroundColor Yellow
        }
    }
}

if ($Target -in @("all", "agy")) {
    Invoke-Step "Google Antigravity CLI (agy)" {
        if (Get-Command agy -ErrorAction SilentlyContinue) {
            agy update
        } else {
            Write-Host "agy CLI not found on PATH; skipping." -ForegroundColor Yellow
        }
    }
}

Write-Host ""
Write-Host "Done. Run 'cargo build --release' inside $AppDir to rebuild Syllabary." -ForegroundColor Green
