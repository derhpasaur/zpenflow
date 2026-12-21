# Installs the bundled Virtual Display Driver (MttVDD). Runs elevated: from
# the MSI (as SYSTEM, no desktop) and from the GUI's "Install VDD" button.
#
# The driver catalog is Authenticode-signed by SignPath Foundation, not
# with a Microsoft driver signature. Windows installs such a package only
# when its signer is a trusted publisher, and otherwise asks the user. The
# MSI installs silently, so nobody could answer: the install failed
# (0xE0000242) and left a virtual display device without a driver. So the
# signer certificate is trusted for the install only: added to the
# machine's Trusted Publishers if it wasn't there, removed again after.
# Only this exact certificate (pinned below, matching the VDD release
# fetch-vdd.ps1 pins) is accepted.
#
# A device node that already exists (an earlier failed install, a repair)
# gets the driver installed on it; a new node is created only if there is
# none, so repairs don't add virtual displays.
#
# Flags (used by the MSI custom action; omitted by the GUI's manual button):
#   -SkipIfCurrent  Skip install when every present Root\MttVDD node is
#                   healthy (enabled or intentionally disabled at rest,
#                   code 22) and already at >= the bundled MttVDD.inf
#                   DriverVer.
#   -FinalizeMsi    After a fresh install or update, clear any stale
#                   disabled flag, seed C:\VirtualDisplayDriver\vdd_settings.xml
#                   (overwrite on fresh install; preserve user settings on
#                   update), and disable the device at rest (issue #22).
#
# Exit code: 0 on success, 2 on failure (the GUI's helper reads 1 as
# devcon's "done, reboot recommended").

param(
    [switch]$SkipIfCurrent,
    [switch]$FinalizeMsi
)

$ErrorActionPreference = 'Stop'
$SignerThumbprint = '3CF8CF26D8BA266C3A483AB7D26D4A818E317D76'
$HardwareId = 'Root\MttVDD'

$devcon = Join-Path $PSScriptRoot 'devcon.exe'
$inf = Join-Path $PSScriptRoot 'MttVDD.inf'
$cat = Join-Path $PSScriptRoot 'mttvdd.cat'
$settingsSrc = Join-Path $PSScriptRoot 'vdd_settings.xml'
$vddDir = 'C:\VirtualDisplayDriver'
$settingsDst = Join-Path $vddDir 'vdd_settings.xml'

function ConvertTo-FourPartVersion([string]$Text) {
    if ([string]::IsNullOrWhiteSpace($Text)) { return $null }
    $parts = @($Text.Trim() -split '\.')
    if ($parts.Count -lt 1 -or $parts.Count -gt 4) { return $null }
    $nums = New-Object System.Collections.Generic.List[int]
    foreach ($p in $parts) {
        if ($p -notmatch '^\d+$') { return $null }
        $nums.Add([int]$p)
    }
    while ($nums.Count -lt 4) { $nums.Add(0) }
    return [version]::new($nums[0], $nums[1], $nums[2], $nums[3])
}

function Get-InfDriverVer([string]$InfPath) {
    $inVersion = $false
    foreach ($raw in (Get-Content -LiteralPath $InfPath -ErrorAction Stop)) {
        $line = ($raw -replace ';.*$', '').Trim()
        if ($line -match '^\[(.+)\]$') {
            $inVersion = ($Matches[1].Trim() -ieq 'Version')
            continue
        }
        if ($inVersion -and $line -match '^DriverVer\s*=\s*([^,]+),\s*([0-9]+(?:\.[0-9]+){0,3})') {
            $ver = ConvertTo-FourPartVersion $Matches[2]
            $date = $null
            $dt = [datetime]::MinValue
            $formats = [string[]]@('M/d/yyyy', 'MM/dd/yyyy', 'M-d-yyyy', 'MM-dd-yyyy')
            if ([datetime]::TryParseExact(
                    $Matches[1].Trim(),
                    $formats,
                    [System.Globalization.CultureInfo]::InvariantCulture,
                    [System.Globalization.DateTimeStyles]::None,
                    [ref]$dt)) {
                $date = $dt.Date
            }
            return [pscustomobject]@{ Version = $ver; Date = $date }
        }
    }
    return $null
}

function Test-DriverCurrent([string]$HwId, [string]$InfPath, [uint32[]]$AllowedProblemCodes) {
    try {
        $bundled = Get-InfDriverVer $InfPath
        if ($null -eq $bundled -or $null -eq $bundled.Version) { return $false }

        $devices = @(Get-PnpDevice -PresentOnly -ErrorAction SilentlyContinue | Where-Object {
            $_.HardwareID -and ($_.HardwareID -contains $HwId)
        })
        if ($devices.Count -eq 0) { return $false }

        foreach ($dev in $devices) {
            $props = @{}
            foreach ($p in (Get-PnpDeviceProperty -InstanceId $dev.InstanceId -KeyName @(
                'DEVPKEY_Device_ProblemCode',
                'DEVPKEY_Device_DriverVersion',
                'DEVPKEY_Device_DriverInfPath'
            ) -ErrorAction SilentlyContinue)) {
                $props[$p.KeyName] = $p.Data
            }

            $problem = if ($null -ne $props['DEVPKEY_Device_ProblemCode']) {
                [uint32]$props['DEVPKEY_Device_ProblemCode']
            } else {
                [uint32]0
            }
            if ($AllowedProblemCodes -notcontains $problem) { return $false }
            if ([string]::IsNullOrWhiteSpace([string]$props['DEVPKEY_Device_DriverInfPath'])) { return $false }

            $installedVer = ConvertTo-FourPartVersion ([string]$props['DEVPKEY_Device_DriverVersion'])
            if ($null -eq $installedVer -or $installedVer -lt $bundled.Version) { return $false }
        }
        return $true
    } catch {
        return $false
    }
}

try {
    # Problem 0 = running, 22 = CM_PROB_DISABLED (Penflow keeps VDD disabled at rest).
    if ($SkipIfCurrent -and (Test-DriverCurrent -HwId $HardwareId -InfPath $inf -AllowedProblemCodes @(0, 22))) {
        if ($FinalizeMsi -and (Test-Path $vddDir) -and -not (Test-Path $settingsDst) -and (Test-Path $settingsSrc)) {
            Copy-Item -LiteralPath $settingsSrc -Destination $settingsDst -Force -ErrorAction SilentlyContinue
        }
        Write-Output "Virtual Display Driver ($HardwareId) is already up to date; skipping install"
        exit 0
    }

    $sig = Get-AuthenticodeSignature -FilePath $cat
    if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Thumbprint -ne $SignerThumbprint) {
        throw "unexpected signature on ${cat}: $($sig.Status), signer $($sig.SignerCertificate.Thumbprint)"
    }
    $cert = $sig.SignerCertificate

    $store = New-Object System.Security.Cryptography.X509Certificates.X509Store('TrustedPublisher', 'LocalMachine')
    $store.Open('ReadWrite')
    $alreadyTrusted = $store.Certificates.Find('FindByThumbprint', $SignerThumbprint, $false).Count -gt 0
    if (-not $alreadyTrusted) { $store.Add($cert) }
    try {
        $existing = (& $devcon find $HardwareId | Out-String) -notmatch 'No matching'
        if ($existing) {
            Write-Output "updating the driver on the existing $HardwareId device"
            & $devcon update $inf $HardwareId
        } else {
            Write-Output "creating the $HardwareId device"
            & $devcon install $inf $HardwareId
        }
        # 1 = done, reboot recommended; the display works without one.
        $code = $LASTEXITCODE
    } finally {
        if (-not $alreadyTrusted) { $store.Remove($cert) }
        $store.Close()
    }
    if ($code -ne 0 -and $code -ne 1) { throw "devcon exited with $code" }

    if ($FinalizeMsi) {
        # Only re-enable when updating an existing node (which may carry a
        # stale CONFIGFLAG_DISABLED). A fresh `devcon install` already starts
        # the node enabled.
        if ($existing) {
            & $devcon enable $HardwareId | Out-Null
        }

        # Give UMDF/IddCx time to finish starting and create C:\VirtualDisplayDriver.
        # Disabling mid-startup can fail the stop IRP and stamp DN_NEED_RESTART (0x100).
        for ($i = 0; $i -lt 10; $i++) {
            if (Test-Path $vddDir) { break }
            Start-Sleep -Milliseconds 500
        }

        if ((Test-Path $vddDir) -and (Test-Path $settingsSrc)) {
            if (-not $existing -or -not (Test-Path $settingsDst)) {
                Copy-Item -LiteralPath $settingsSrc -Destination $settingsDst -Force -ErrorAction SilentlyContinue
            }
        }

        Start-Sleep -Seconds 2
        & $devcon disable $HardwareId | Out-Null
    }

    Write-Output 'Virtual Display Driver installed'
    exit 0
} catch {
    Write-Output "Virtual Display Driver install failed: $_"
    exit 2
}