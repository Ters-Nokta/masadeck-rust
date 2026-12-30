# MasaDeck diagnostic. Read-only: changes no settings.
# Run while MasaDeck is running, ideally in an Administrator PowerShell:
#   powershell -ExecutionPolicy Bypass -File .\masadeck-diagnose.ps1
$report = Join-Path $PSScriptRoot 'masadeck-report.txt'

function Get-Broadcast([string]$ip, [int]$prefix) {
    $b = [System.Net.IPAddress]::Parse($ip).GetAddressBytes()
    for ($i = 0; $i -lt 4; $i++) {
        $bits = [Math]::Min(8, [Math]::Max(0, $prefix - 8 * $i))
        $hostMask = 255 -shr $bits
        $b[$i] = [byte]($b[$i] -bor $hostMask)
    }
    ($b -join '.')
}

& {
    "=== Physical network adapters ==="
    $adapters = Get-NetAdapter -Physical | Where-Object {
        $_.InterfaceDescription -notmatch 'VirtualBox|VMware|Hyper-V|TAP|VPN|Bluetooth'
    }
    foreach ($a in $adapters) {
        "`n$($a.Name) | $($a.InterfaceDescription) | $($a.Status)"
        "MAC: $($a.MacAddress)"
        Get-NetIPAddress -InterfaceIndex $a.ifIndex -AddressFamily IPv4 -ErrorAction SilentlyContinue |
            ForEach-Object { "IPv4: $($_.IPAddress)/$($_.PrefixLength)  broadcast: $(Get-Broadcast $_.IPAddress $_.PrefixLength)" }
        Get-NetAdapterPowerManagement -Name $a.Name -ErrorAction SilentlyContinue |
            Format-List WakeOnMagicPacket, WakeOnPattern | Out-String
        Get-NetAdapterAdvancedProperty -Name $a.Name -ErrorAction SilentlyContinue |
            Where-Object { $_.DisplayName -match 'Wake|WOL|Shutdown|Green|Energy|Power' } |
            Format-Table DisplayName, DisplayValue -AutoSize | Out-String
    }

    "=== Devices allowed to wake the PC ==="
    powercfg /devicequery wake_armed
    "=== Available sleep states ==="
    powercfg /a
    "=== Fast Startup (1 = on, can block wake after shutdown) ==="
    (Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager\Power' -ErrorAction SilentlyContinue).HiberbootEnabled

    "=== Memory (MB) ==="
    $all = Get-CimInstance Win32_Process
    $perf = @{}
    Get-CimInstance Win32_PerfFormattedData_PerfProc_Process | ForEach-Object { $perf[[int]$_.IDProcess] = $_ }

    # MasaDeck = node processes running its server, plus everything they started
    $ids = New-Object System.Collections.Generic.HashSet[int]
    $all | Where-Object { $_.Name -eq 'node.exe' -and $_.CommandLine -match 'server|masadeck' } |
        ForEach-Object { [void]$ids.Add([int]$_.ProcessId) }
    do {
        $added = $false
        foreach ($p in $all) {
            if ($ids.Contains([int]$p.ParentProcessId) -and $ids.Add([int]$p.ProcessId)) { $added = $true }
        }
    } while ($added)

    function Row($p, $group) {
        $c = $perf[[int]$p.ProcessId]
        [pscustomobject]@{
            Group = $group; Name = $p.Name; PID = $p.ProcessId
            WorkingSetMB = [Math]::Round($p.WorkingSetSize / 1MB, 1)
            PrivateWSMB = [Math]::Round($c.WorkingSetPrivate / 1MB, 1)
            Threads = $p.ThreadCount
        }
    }
    $rows = @()
    $rows += $all | Where-Object { $ids.Contains([int]$_.ProcessId) } | ForEach-Object { Row $_ 'MasaDeck' }
    $rows += $all | Where-Object { $_.Name -match '^(chrome|msedge)\.exe$' -and -not $ids.Contains([int]$_.ProcessId) } |
        ForEach-Object { Row $_ 'Browser (all tabs)' }
    $rows | Sort-Object Group, PrivateWSMB -Descending | Format-Table -AutoSize | Out-String -Width 200
    $rows | Group-Object Group | ForEach-Object {
        "{0}: {1} processes, {2:N0} MB private working set" -f $_.Name, $_.Count, ($_.Group | Measure-Object PrivateWSMB -Sum).Sum
    }
} *>&1 | Tee-Object -FilePath $report

"`nSaved to $report"
