# Tests an app release's installers in the lab VMs, on the self-hosted runner
# (the Windows 11 mini PC). It downloads the release's assets (what a user
# downloads) and checks them against the SHA-256 GitHub gives for each. Then
# in each VM, from its clean "limpia" snapshot, with the package for that
# system (.deb, .rpm, the AUR opad-bin PKGBUILD, the Windows installer):
#
#   1. installs the previous app release, reboots, checks OPad starts at
#      login, its window opens and it wrote its data;
#   2. upgrades to the release under test, reboots, checks the same, the new
#      version, and that the data was kept. With -Feed (the release's signed
#      update feed, built but not deployed yet) the upgrade is OPad updating
#      itself, automatically, from that feed served inside the VM (the update
#      helper on deb, rpm and Arch; on Windows the installer it leaves for
#      the reboot). If that fails, the run fails, and the package is
#      installed directly so the rest is still checked. Without -Feed, the
#      package manager installs it (the installer, on Windows);
#   3. uninstalls it and checks nothing of OPad is left.
#
# Each installed program is checked against the release's FILES.sha256 (the
# hash of every file each package installs), when the release has one. From
# 1.0.0-rc.7 on, FILES.sha256 and the PKGBUILD are not release assets but the
# release-extras-<tag> artifact of the run that built it (kept 90 days); with
# it expired, Arch gets the built package (pacman -U) and the installed files
# are not checked.
# Results go to the lab dashboard (lab-results.ps1).
#
# Screenshots of the window after each step. With -From none (or no earlier
# release) step 1 is skipped. The VM goes back to "limpia" afterwards. Run by
# .github/workflows/lab-install.yml, also for every app release.
#
#   powershell -File scripts/lab/lab-install.ps1 [-Tag v1.0.0] [-From v1.0.0-rc.3|none] [-Vms arch,windows-11]
#       [-Feed dir-with-beta.json] [-OutDir out]
#   powershell -File scripts/lab/lab-install.ps1 -LocalNew dir -LocalOld dir -Feed dir [-Vms ...]
#
# -LocalNew/-LocalOld test builds that were never published
# (scripts/release/release_local.sh output, plus the opad-bin package):
# their packages are taken from those directories, and the feed (signed with
# the test key, made by opad-feed local with base URL http://127.0.0.1:8000/)
# names files the VM serves itself.

param(
    [string]$Tag = "",
    [string]$From = "",
    [string[]]$Vms = @(),
    [string]$Feed = "",
    [string]$LocalNew = "",
    [string]$LocalOld = "",
    [string]$OutDir = "lab-install"
)

# Continue: VBoxManage and ssh print progress on stderr, which Windows
# PowerShell 5.1 would turn into a terminating error; exit codes are checked
$ErrorActionPreference = "Continue"
$ProgressPreference = "SilentlyContinue"  # Invoke-WebRequest is slow with it
. (Join-Path $PSScriptRoot "lab-common.ps1")
# The repository the workflow runs for: a fork tests its own releases
$Repo = if ($env:GITHUB_REPOSITORY) { $env:GITHUB_REPOSITORY } else { "OPad-dev/OPad" }

New-Item -ItemType Directory -Force $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path
New-LabRun "install" "Installers"
Use-LabGroup "release" "Release files"

$headers = @{ "User-Agent" = "opad-lab" }
if ($env:GITHUB_TOKEN) { $headers["Authorization"] = "Bearer $env:GITHUB_TOKEN" }
# GitHub answers 502/504 now and then
function Invoke-WithRetry([scriptblock]$Do) {
    foreach ($try in 1..4) {
        try { return & $Do } catch {
            if ($try -eq 4) { throw }
            Write-Host "    GitHub: $($_.Exception.Message), retrying"; Start-Sleep (10 * $try)
        }
    }
}

# --- The releases: the newest app release (pre-releases too) unless -Tag,
# upgraded to from the one before it unless -From
if (-not $LocalNew) {
    $releases = Invoke-WithRetry { Invoke-RestMethod -Headers $headers "https://api.github.com/repos/$Repo/releases?per_page=50" }
    $appTags = @($releases | Where-Object { $_.tag_name -match '^v\d' -and -not $_.draft } | ForEach-Object { $_.tag_name })
    if (-not $Tag) { $Tag = $appTags | Select-Object -First 1 }
    if (-not $Tag) { Fail "no app release found"; Complete-LabRun; exit 1 }
    if (-not $From) {
        $i = [array]::IndexOf($appTags, $Tag)
        $From = if ($i -ge 0 -and $i + 1 -lt $appTags.Count) { $appTags[$i + 1] } else { "none" }
    }
    if ($From -eq $Tag) { $From = "none" }
    Write-Host "Release $Tag$(if ($From -ne 'none') { ", upgraded to from $From" })"
    Set-LabRelease $Tag $From
    Set-LabTitle "Installers $(if ($From -ne 'none') { "$From -> " })$Tag"
}

# A release's release-extras-<tag> artifact (FILES.sha256, the PKGBUILD) into
# $Dir; false when there is none (before 1.0.0-rc.7, or expired). Needs a
# token that may read Actions (actions: read)
function Get-ReleaseExtras([string]$T, [string]$Dir) {
    if (-not $env:GITHUB_TOKEN) { return $false }
    $list = Invoke-WithRetry { Invoke-RestMethod -Headers $headers "https://api.github.com/repos/$Repo/actions/artifacts?name=release-extras-$T&per_page=20" }
    $art = @($list.artifacts | Where-Object { -not $_.expired } | Sort-Object created_at -Descending) | Select-Object -First 1
    if (-not $art) { return $false }
    $zip = Join-Path $Dir "release-extras.zip"
    # The download redirects to storage that takes no token; Windows
    # PowerShell drops the Authorization header on the redirect
    Invoke-WithRetry { Invoke-WebRequest -UseBasicParsing -Headers $headers -OutFile $zip $art.archive_download_url } | Out-Null
    Expand-Archive -Force $zip $Dir
    Remove-Item $zip
    return $true
}
# Each release's files in packages\<tag>, checked against the SHA-256 GitHub
# gives for each asset. Files are picked by type, so both the names from
# 1.0.0-rc.7 on (OPad-Linux-*, OPad-Windows-Setup-*) and the older ones work
function Get-Release([string]$T) {
    $v = $T.TrimStart("v")
    $dir = Join-Path $OutDir "packages\$T"
    New-Item -ItemType Directory -Force $dir | Out-Null
    $rel = Invoke-WithRetry { Invoke-RestMethod -Headers $headers "https://api.github.com/repos/$Repo/releases/tags/$T" }
    $assets = @($rel.assets)
    $pick = {
        param($glob, [switch]$Optional)
        $a = @($assets | Where-Object { $_.name -like $glob -and $_.name -notlike "*-debug-*" })
        if ($a.Count -eq 0 -and $Optional) { return $null }
        if ($a.Count -ne 1) { throw "$T has $($a.Count) assets named $glob" }
        return $a[0]
    }
    $chosen = @{ deb = (& $pick "*.deb"); rpm = (& $pick "*.rpm"); win = (& $pick "*.exe")
                 pkg = (& $pick "*.pkg.tar.zst" -Optional); aur = (& $pick "opad-bin.PKGBUILD" -Optional)
                 sums = (& $pick "FILES.sha256" -Optional) }
    $files = @{}
    foreach ($k in @($chosen.Keys)) {
        $a = $chosen[$k]
        if (-not $a) { continue }
        $path = Join-Path $dir $a.name
        Invoke-WithRetry { Invoke-WebRequest -UseBasicParsing -Headers $headers -OutFile $path $a.browser_download_url } | Out-Null
        if ($a.digest -notmatch '^sha256:([0-9a-f]{64})$') { Fail "GitHub gives no SHA-256 for $T $($a.name)"; continue }
        if ((Get-FileHash $path -Algorithm SHA256).Hash -eq $Matches[1].ToUpper()) { Pass "SHA256 matches: $T $($a.name)" }
        else { Fail "SHA256 mismatch: $T $($a.name)" }
        if ($k -ne "sums") { $files[$k] = $a.name }
    }
    # From 1.0.0-rc.7 on, FILES.sha256 and the PKGBUILD come from the run that built the release
    if (-not $chosen.sums -and (Get-ReleaseExtras $T $dir)) {
        if (Test-Path (Join-Path $dir "opad-bin.PKGBUILD")) { $files.aur = "opad-bin.PKGBUILD" }
        Pass "$T`: FILES.sha256 and the PKGBUILD from its release-extras artifact"
    }
    # The PKGBUILD's own source: its install hooks, from the tagged tree
    if ($files.aur) {
        $u = "https://raw.githubusercontent.com/$Repo/$T/packaging/linux/arch/opad-bin.install"
        Invoke-WithRetry { Invoke-WebRequest -UseBasicParsing -Headers $headers -OutFile (Join-Path $dir "opad-bin.install") $u } | Out-Null
    }
    return @{ Tag = $T; Version = $v; Dir = $dir; Files = $files }
}
# A local build's files (no SHA256SUMS or FILES.sha256: nothing published)
function Get-LocalRelease([string]$Dir) {
    $Dir = (Resolve-Path $Dir).Path
    $pick = { param($f) $x = Get-ChildItem $Dir -Filter $f | Where-Object { $_.Name -notlike "*-debug-*" } | Select-Object -First 1; if (-not $x) { throw "no $f in $Dir" }; $x.Name }
    $deb = & $pick "*.deb"
    # OPad-Linux-Debian-Ubuntu-<v>.deb, opad_<v>_amd64.deb before 1.0.0-rc.7
    $v = $deb -replace '^OPad-Linux-Debian-Ubuntu-(.+)\.deb$', '$1' -replace '^opad_(.+)_amd64\.deb$', '$1'
    $files = @{
        deb = $deb; rpm = (& $pick "*.rpm"); aur = "opad-bin.PKGBUILD"
        win = (& $pick "*.exe"); pkg = (& $pick "*.pkg.tar.zst")
    }
    foreach ($f in $files.Values) { Pass "local build file: $f" }
    return @{ Tag = "v$v"; Version = $v; Dir = $Dir; Files = $files }
}
try {
    if ($LocalNew) {
        $new = Get-LocalRelease $LocalNew
        $old = if ($LocalOld) { Get-LocalRelease $LocalOld } else { $null }
        $Tag = $new.Tag; $From = if ($old) { $old.Tag } else { "none" }
        Set-LabRelease $Tag $From
        Set-LabTitle "Local builds $(if ($old) { "$($old.Tag) -> " })$Tag"
    } else {
        $new = Get-Release $Tag
        $old = if ($From -ne "none") { Get-Release $From } else { $null }
    }
} catch { Fail "download" "$_"; Complete-LabRun; exit 1 }
# The feed the VMs update from: it must offer this release, and only files
# of this release
if ($Feed) {
    $Feed = (Resolve-Path $Feed).Path
    $beta = Join-Path $Feed "beta.json"
    if (-not (Test-Path $beta) -or -not (Test-Path "$beta.minisig") -or -not (Test-Path "$beta.release.minisig")) { Fail "no signed beta.json in $Feed" }
    else {
        $app = ([System.IO.File]::ReadAllText($beta) | ConvertFrom-Json).components.app
        if ($app.version -eq $new.Version) { Pass "the update feed under test offers $($new.Version) on the beta channel" }
        else { Fail "the update feed under test offers $($app.version), not $($new.Version)" }
        $base = if ($LocalNew) { "http://127.0.0.1:8000/" } else { "https://github.com/$Repo/releases/download/$Tag/" }
        $other = @($app.artifacts | Where-Object { $_.url -notlike "$base*" })
        if ($other.Count -eq 0) { Pass "its $(@($app.artifacts).Count) app downloads are this release's files" }
        else { Fail "the feed's app downloads include files from elsewhere: $(($other | ForEach-Object { $_.url }) -join ', ')" }
    }
}
foreach ($r in @($new, $old) | Where-Object { $_ }) {
    if (-not (Test-Path (Join-Path $r.Dir "FILES.sha256"))) { Skip "$($r.Tag) has no FILES.sha256: its installed files cannot be checked" }
}
Complete-LabGroup
if ((Get-LabFailures) -gt 0) { Complete-LabRun; exit 1 }

# The files of one release that go into a VM
function Get-VmFiles([string]$Vm, $Rel) {
    $f = $Rel.Files
    # @(): a one-item switch result would otherwise be a string, and += would concatenate
    $list = @(switch -Wildcard ($Vm) {
        "ubuntu-*"  { @(Join-Path $Rel.Dir $f.deb) }
        "fedora-*"  { @(Join-Path $Rel.Dir $f.rpm) }
        # The .deb too: makepkg takes the PKGBUILD's source from beside it
        # rather than downloading it (a local build was never published).
        # Without the PKGBUILD, the built package (pacman -U)
        "arch"      { if ($f.aur) { @((Join-Path $Rel.Dir $f.aur), (Join-Path $Rel.Dir "opad-bin.install"), (Join-Path $Rel.Dir $f.deb)) }
                      elseif ($f.pkg) { @(Join-Path $Rel.Dir $f.pkg) }
                      else { throw "$($Rel.Tag) has neither a PKGBUILD nor an Arch package" } }
        "windows-*" { @(Join-Path $Rel.Dir $f.win) }
    })
    $sums = Join-Path $Rel.Dir "FILES.sha256"
    if (Test-Path $sums) { $list += $sums }
    return $list
}
function Invoke-Phase([string]$Vm, [string]$Phase, [string]$Arg, [string]$Dir, [int]$TimeoutSec, [string]$Prefix = "", [switch]$Previous) {
    $cmd = if (Test-WindowsVm $Vm) {
        "powershell -NoProfile -ExecutionPolicy Bypass -File vm-install-windows.ps1 $Phase $Arg $Dir"
    } else { "bash vm-install-linux.sh $Phase $Arg $Dir" }
    $r = Invoke-VmSsh $AllVms[$Vm] $cmd $TimeoutSec
    $r.Out -split "`r?`n" | Where-Object { $_ } | ForEach-Object { Write-Host "    $_" }
    $log = Join-Path $OutDir "$Vm.log"
    Add-Content $log "== $Phase $Arg $Dir (exit $($r.Code))`n$($r.Out)"
    Add-LabOutput $r.Out $Prefix -Previous:$Previous
    # Failed without naming a check (the script itself broke): the output is the detail
    if ($r.Code -gt 0 -and $r.Out -notmatch '(?m)^\s*FAIL:') {
        $tail = (($r.Out -split "`r?`n") | Select-Object -Last 25) -join "`n"
        if ($Previous) { Skip "$Prefix$Phase exited $($r.Code)" $tail } else { Fail "$Prefix$Phase exited $($r.Code)" $tail }
    }
    if ($r.Code -eq -1) {
        if ($Previous) { Skip "$Prefix$Phase timed out after $TimeoutSec s" } else { Fail "$Prefix$Phase timed out after $TimeoutSec s" }
    }
    Add-LabFile $log log "Everything the VM printed"
    return $r.Code -eq 0
}
# Reboot, so the login starts OPad the way it does for a user
function Restart-Vm([string]$Vm) {
    $reboot = if (Test-WindowsVm $Vm) { "Restart-Computer -Force" } else { "sudo systemctl reboot" }
    $null = Invoke-VmSsh $AllVms[$Vm] $reboot
    Start-Sleep 20
    if (-not (Wait-VmReady $Vm)) { throw "no logged-in desktop within 300 s after the reboot" }
}
# Install (or upgrade to) one release, reboot, check it. The previous
# release's checks are prefixed with its tag and cannot fail the run.
# Returns whether it got installed
function Test-Release([string]$Vm, [string]$Sub, $Rel, [switch]$Previous) {
    $prefix = "$($Rel.Tag): "
    if (-not (Invoke-Phase $Vm "install" $Sub "" 1800 $prefix -Previous:$Previous)) {
        if ($Previous) { return $false }
        throw "installing $($Rel.Tag) failed"
    }
    Test-Installed $Vm $Sub $Rel -Previous:$Previous
    return $true
}
# After an install or update: reboot, check
function Test-Installed([string]$Vm, [string]$Sub, $Rel, [switch]$Previous) {
    $prefix = "$($Rel.Tag): "
    Restart-Vm $Vm
    $null = Invoke-Phase $Vm "check" $Rel.Version $Sub 300 $prefix -Previous:$Previous
    Start-Sleep 3
    $shot = Join-Path $OutDir "$Vm-$($Rel.Tag).png"
    Save-VmScreenshot $Vm $shot
    Add-LabFile $shot screenshot "$($Rel.Tag): the window after login"
}

# Whether the previous release updates itself silently: it has the update
# helper (releases from 1.0.0-rc.6 on; a local test build always does). Its
# FILES.sha256 says; without one, only rc.1 to rc.5 lack it
$oldSelfUpdates = $false
if ($old) {
    $oldSums = Join-Path $old.Dir "FILES.sha256"
    $oldSelfUpdates = [bool]$LocalNew -or $(if (Test-Path $oldSums) { [bool](Select-String -Quiet -SimpleMatch "opad-update-helper" $oldSums) }
                                            else { $old.Tag -notmatch '^v1\.0\.0-rc\.[1-5]$' })
}

# The Linux VMs' script with LF line endings whatever the checkout has: bash
# cannot run CRLF, and a Windows checkout may have it (.gitattributes only
# applies once git rewrites the file)
$linuxScript = Join-Path $OutDir "vm-install-linux.sh"
$text = [System.IO.File]::ReadAllText((Join-Path $PSScriptRoot "vm-install-linux.sh")) -replace "`r`n", "`n"
[System.IO.File]::WriteAllText($linuxScript, $text, (New-Object System.Text.UTF8Encoding $false))

# --- Each VM
if ($Vms.Count -eq 0) { $Vms = @($AllVms.Keys) }
foreach ($vm in $Vms) {
    Write-Host ""
    Write-Host "== $vm"
    Use-LabGroup $vm $vm
    if (-not $AllVms.Contains($vm)) { Fail "unknown VM $vm"; Complete-LabGroup; continue }
    # Left on by a cancelled run: the lab's VMs are only ever used from "limpia"
    if (Test-VmRunning $vm) { Stop-LabVm $vm; Add-LabCheck info "was left running (a cancelled run?): powered off and restored to limpia" }
    $port = $AllVms[$vm]
    try {
        Start-LabVm $vm
        $os = Wait-VmReady $vm
        if (-not $os) { throw "no logged-in desktop within 300 s" }
        Write-Host "    $os"
        Set-LabGroupOs $os
        $script = if (Test-WindowsVm $vm) { Join-Path $PSScriptRoot "vm-install-windows.ps1" } else { $linuxScript }
        $mk = if (Test-WindowsVm $vm) { "New-Item -ItemType Directory -Force old,new,feed | Out-Null" } else { "mkdir -p old new feed" }
        $null = Invoke-VmSsh $port $mk
        $c = Copy-ToVm $port @($script)
        if ($c.Code -eq 0 -and $old) { $c = Copy-ToVm $port (Get-VmFiles $vm $old) "old/" }
        if ($c.Code -eq 0) { $c = Copy-ToVm $port (Get-VmFiles $vm $new) "new/" }
        if ($c.Code -eq 0 -and $Feed) {
            $feedFiles = @((Join-Path $Feed "beta.json"), (Join-Path $Feed "beta.json.minisig"), (Join-Path $Feed "beta.json.release.minisig"))
            # A local build's feed names files the VM serves itself: the one
            # this kind of install downloads
            if ($LocalNew) {
                $feedFiles += Join-Path $new.Dir $(switch -Wildcard ($vm) {
                    "ubuntu-*" { $new.Files.deb } "fedora-*" { $new.Files.rpm }
                    "arch" { $new.Files.pkg } "windows-*" { $new.Files.win }
                })
            }
            $c = Copy-ToVm $port $feedFiles "feed/"
        }
        if ($c.Code -ne 0) { throw "copy into the VM: $($c.Out)" }

        $oldIn = if ($old) { Test-Release $vm "old" $old -Previous } else { $false }
        if ($Feed -and $oldIn -and -not $oldSelfUpdates) {
            Add-LabCheck info "$($old.Tag) cannot update itself silently (it predates the update helper): the package is installed directly"
            $null = Test-Release $vm "new" $new
        } elseif ($Feed -and $oldIn) {
            # OPad updates itself from the feed; the reboot then starts the
            # new version (on Windows, installs it first)
            $updated = Invoke-Phase $vm "update" $new.Version "feed" 1200 "$($new.Tag): "
            if ($updated) { Test-Installed $vm "new" $new }
            else {
                if (-not $updated) { Add-LabCheck info "the package is installed directly instead, to check the rest" }
                $null = Test-Release $vm "new" $new
            }
        } else {
            if ($Feed) { Skip "the update from the feed needs $(if ($old) { "$($old.Tag) installed" } else { 'an earlier release' })" }
            $null = Test-Release $vm "new" $new
        }
        $null = Invoke-Phase $vm "remove" "" "" 600 "$($new.Tag): "
    } catch { Fail "$_" }
    finally { Stop-LabVm $vm; Complete-LabGroup }
}
Complete-LabRun

$free = [math]::Round((Get-PSDrive C).Free / 1GB)
Write-Host ""
Write-Host "C: has $free GB free"
if ((Get-LabFailures) -gt 0) { Write-Host "$(Get-LabFailures) check(s) failed"; exit 1 }
Write-Host "Installers OK ($(if ($old) { "$($old.Tag) -> " })$($new.Tag))"
