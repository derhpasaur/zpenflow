# Installs the bundled VMulti virtual HID digitizer driver (X9VoiD/vmulti-bin).
# Runs elevated from the MSI custom action (as SYSTEM, no desktop).
#
# Unlike MttVDD, pentablethid.cat carries a Microsoft-signed catalog so no
# temporary TrustedPublisher store manipulation is needed.
#
# Flags:
#   -SkipIfCurrent  Skip install when every present pentablet\hid node is
#                   healthy (ProblemCode == 0) and already at >= the bundled
#                   vmulti.inf DriverVer.
#
# Exit code: 0 on success, 2 on failure.

param(
    [switch]$SkipIfCurrent
)

$ErrorActionPreference = 'Stop'
$HardwareId = 'pentablet\hid'

$devcon = Join-Path $PSScriptRoot 'devcon.exe'
$inf = Join-Path $PSScriptRoot 'vmulti.inf'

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
    # Unlike VDD, VMulti should always be active (ProblemCode == 0).
    if ($SkipIfCurrent -and (Test-DriverCurrent -HwId $HardwareId -InfPath $inf -AllowedProblemCodes @(0))) {
        Write-Output "VMulti driver ($HardwareId) is already up to date; skipping install"
        exit 0
    }

    $existing = (& $devcon find $HardwareId | Out-String) -notmatch 'No matching'
    if ($existing) {
        Write-Output "updating the driver on the existing $HardwareId device"
        & $devcon update $inf $HardwareId
    } else {
        Write-Output "creating the $HardwareId device"
        & $devcon install $inf $HardwareId
    }
    $code = $LASTEXITCODE
    if ($code -ne 0 -and $code -ne 1) { throw "devcon exited with $code" }

    Write-Output 'VMulti driver installed'
    exit 0
} catch {
    Write-Output "VMulti driver install failed: $_"
    exit 2
}