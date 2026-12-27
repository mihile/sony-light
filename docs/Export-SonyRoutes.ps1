# Read-only correlation of Sony Light and Windows events. No elevation, ETW
# session, radio changes, device addresses, playback content or process dumps.
param(
    [datetime]$Since = (Get-Date).AddHours(-3),
    [datetime]$Until = (Get-Date),
    [string]$OutputDirectory = (Join-Path $env:APPDATA ('SonyLight\diagnostics\' + (Get-Date -Format 'yyyyMMdd-HHmmss')))
)
$ErrorActionPreference = 'Stop'
if ($Since -ge $Until) {throw 'Invalid time interval'}
New-Item -ItemType Directory -Force -Path $OutputDirectory | Out-Null
function Write-RouteRow([datetime]$Time, $Source, $RecordId, $Detail) {
    [pscustomobject]@{LocalTime=$Time.ToString('yyyy-MM-dd HH:mm:ss.fff'); Source=$Source; Record=$RecordId; Detail=$Detail}
}
function Read-RouteEvents($Channel, $Ids) {
    $filter = @{LogName=$Channel; StartTime=$Since; EndTime=$Until; Id=$Ids}
    try { Get-WinEvent -FilterHashtable $filter -Oldest }
    catch {
        if ($_.FullyQualifiedErrorId -notlike 'NoMatchingEventsFound*') { Write-Warning $_ }
    }
}
function Get-RouteRows {
    foreach ($e in Read-RouteEvents 'Microsoft-Windows-Audio/Operational' @(65,180)) {
        if ($e.Id -eq 180) {
            Write-RouteRow $e.TimeCreated 'Audio/180' $e.RecordId 'Po AudioStandby request'
            continue
        }
        $data=@{}
        foreach ($field in ([xml]$e.ToXml()).Event.EventData.Data) { $data[$field.Name]=$field.InnerText }
        if ($data.DeviceName -notmatch 'WF-1000XM[46]' -or $data.flow -notin '0','1') {continue}
        $model=$Matches[0]
        $kind=if ($data.flow -eq '1') {'capture'} else {'render'}
        $mode=if ($data.DeviceName -match 'LE Audio') {'LE'} elseif ($data.DeviceName -match 'Hands-Free') {'HFP'} else {$kind}
        $state=@{'1'='active';'2'='disabled';'4'='not-present';'8'='unplugged'}[$data.NewState]
        $token=([regex]::Match($data.DeviceId,'\.\{([a-fA-F0-9]{8})-')).Groups[1].Value
        Write-RouteRow $e.TimeCreated 'Audio/65' $e.RecordId "$model $kind/$mode endpoint=$token state=$state ($($data.NewState))"
    }
    foreach ($e in Read-RouteEvents 'Microsoft-Windows-Kernel-PnP/Device Management' @(1000,1065)) {
        $device = $e.Properties[0].Value
        $class=if ($device -match 'APXENUM') {'Audio proxy'} elseif ($device -match 'VID_0E8D&PID_7925') {'MediaTek BT'} else {continue}
        if ($e.Id -eq 1065) {
            Write-RouteRow $e.TimeCreated 'PnP/1065' $e.RecordId "$class problem=$($e.Properties[1].Value) status=$($e.Properties[2].Value)"
            continue
        }
        $kind = $e.Properties[1].Value
        $owner = if ($e.Properties[2].Value -match 'svchost.exe') {'svchost.exe'} else {'device/other'}
        Write-RouteRow $e.TimeCreated 'PnP/1000' $e.RecordId "$class restart veto type=$kind owner=$owner"
    }
    foreach ($e in Read-RouteEvents 'System' @(18,32,7001,7031,7034,10010)) {
        if ($e.ProviderName -eq 'BTHUSB' -and $e.Id -eq 32) {
            Write-RouteRow $e.TimeCreated 'BTHUSB/32' $e.RecordId 'Controller pattern-monitor offload limit'
        } elseif ($e.ProviderName -eq 'BTHUSB' -and $e.Id -eq 18) {
            Write-RouteRow $e.TimeCreated 'BTHUSB/18' $e.RecordId 'Bluetooth adapter initialized or reset'
        } elseif ($e.ProviderName -eq 'Service Control Manager' -and $e.Id -eq 7001 -and $e.Properties[0].Value -match 'Bluetooth|AVCTP|MTKBTSVC') {
            Write-RouteRow $e.TimeCreated 'SCM/7001' $e.RecordId "$($e.Properties[0].Value) dependency failed ($($e.Properties[2].Value))"
        } elseif ($e.ProviderName -eq 'Service Control Manager' -and $e.Id -in 7031,7034 -and $e.Properties[0].Value -match 'Bluetooth|AVCTP|MTKBTSVC') {
            Write-RouteRow $e.TimeCreated "SCM/$($e.Id)" $e.RecordId "$($e.Properties[0].Value) terminated"
        } elseif ($e.ProviderName -eq 'Microsoft-Windows-DistributedCOM' -and $e.Id -eq 10010 -and $e.Properties[0].Value -match 'Microsoft\.Bluetooth') {
            Write-RouteRow $e.TimeCreated 'DCOM/10010' $e.RecordId "$($e.Properties[0].Value) timeout"
        }
    }
    foreach ($name in 'routes.previous.log','routes.log') {
        $path=Join-Path $env:APPDATA "SonyLight\$name"
        if (!(Test-Path -LiteralPath $path)) {continue}
        foreach ($line in Get-Content -LiteralPath $path -Encoding UTF8) {
            if ($line.Length -lt 25) {continue}
            $time=[datetime]::ParseExact($line.Substring(0,23),'yyyy-MM-dd HH:mm:ss.fff',[cultureinfo]::InvariantCulture)
            if ($time -ge $Since -and $time -le $Until) {
                Write-RouteRow $time 'SonyLight' '' $line.Substring(24)
            }
        }
    }
}
$csvOptions = @{}
if ($PSVersionTable.PSVersion.Major -lt 6) { $csvOptions.NoTypeInformation = $true }
Get-RouteRows | Sort-Object LocalTime | Export-Csv -LiteralPath (Join-Path $OutputDirectory 'timeline.csv') -Encoding UTF8 @csvOptions
$now=Get-Date
Get-CimInstance Win32_Service | Where-Object Name -in 'BthAvctpSvc','bthserv','MTKBTSVC','ApxSvc','AudioEndpointBuilder','Audiosrv' |
    Select-Object @{n='ObservedAt';e={$now.ToString('o')}},Name,State,ProcessId |
    Export-Csv -LiteralPath (Join-Path $OutputDirectory 'services-now.csv') -Encoding UTF8 @csvOptions
Write-Output $OutputDirectory
