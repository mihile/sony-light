# Bounded read-only trace. No IAudioClient, radio changes or audio samples.
[CmdletBinding(DefaultParameterSetName='Live')]
param(
    [Parameter(ParameterSetName='Live')][ValidateRange(3,180)][int]$Seconds=45,
    [Parameter(ParameterSetName='Live')][string]$PresentMon,
    [Parameter(ParameterSetName='Live')][string]$Game='MapleStory',
    [Parameter(Mandatory,ParameterSetName='Replay')][string]$TracePath,
    [string]$OutputDirectory=(Join-Path $env:APPDATA ("SonyLight\diagnostics\xm6-"+(Get-Date -Format 'yyyyMMdd-HHmmss-fff')))
)
$ErrorActionPreference='Stop'
$csvOptions=@{}
if ($PSVersionTable.PSVersion.Major -lt 6) {$csvOptions.NoTypeInformation=$true}
$dir=(New-Item -ItemType Directory -Path $OutputDirectory -Force).FullName
if ($PSCmdlet.ParameterSetName -eq 'Live') {
    $TracePath=Join-Path $dir 'response.etl'
    if (Test-Path -LiteralPath $TracePath) {throw 'Choose an empty output directory.'}
    if ($PresentMon) {
        $exe=(Get-Item -LiteralPath $PresentMon).FullName
        $gameProcess=@(Get-Process -Name $Game)
        if ($gameProcess.Count -ne 1) {throw 'Expected exactly one game process.'}
        $gameId=$gameProcess[0].Id
        if (-not ('SonyLight.Foreground' -as [type])) {
            Add-Type -Namespace SonyLight -Name Foreground -MemberDefinition @"
[System.Runtime.InteropServices.DllImport("user32.dll")]
public static extern System.IntPtr GetForegroundWindow();
[System.Runtime.InteropServices.DllImport("user32.dll")]
public static extern uint GetWindowThreadProcessId(System.IntPtr window, out uint pid);
"@
        }
    }
    $session='SonyResponse'+[guid]::NewGuid().ToString('N')
    $since=Get-Date
    # Response Time only. All audio keywords can fill a 64 MiB trace during normal playback.
    logman create trace $session -ets -o $TracePath -max 32 -p Microsoft-Windows-Audio 0x1000000000000000 4 | Out-Null
    if ($LASTEXITCODE -ne 0) {throw 'Cannot start Audio ETW. Check Performance Log Users membership.'}
    try {
        if ($PresentMon) {
            $frameFile=Join-Path $dir 'frames.csv'
            $arguments="--session_name ${session}Frames --process_id $gameId --timed $Seconds --terminate_after_timed --output_file `"$frameFile`""
            $capture=Start-Process -FilePath $exe -ArgumentList $arguments -WindowStyle Hidden -PassThru -RedirectStandardError "$dir\frames.err" -RedirectStandardOutput "$dir\frames.out"
            $watch=[Diagnostics.Stopwatch]::StartNew()
            $focus=while ($watch.Elapsed.TotalSeconds -lt $Seconds -and !$capture.HasExited) {
                [uint32]$owner=0
                [void][SonyLight.Foreground]::GetWindowThreadProcessId([SonyLight.Foreground]::GetForegroundWindow(),[ref]$owner)
                [pscustomobject]@{LocalTime=(Get-Date).ToString('o'); ElapsedMs=$watch.ElapsedMilliseconds; GameForeground=($owner -eq $gameId)}
                Start-Sleep -Milliseconds 100
            }
            $focus | Export-Csv "$dir\focus.csv" -Encoding utf8 @csvOptions
        } else {Start-Sleep -Seconds $Seconds}
    } finally {
        logman stop $session -ets | Out-Null
        if ($LASTEXITCODE -ne 0) {Write-Warning 'ETW ended early. Treat the trace as incomplete.'}
    }
    if ($PresentMon -and (!$capture.WaitForExit(5000) -or $capture.ExitCode -ne 0)) {Write-Warning 'Check frames.err. Frame capture did not complete.'}
    & "$PSScriptRoot\Export-SonyRoutes.ps1" -Since $since -OutputDirectory $dir | Out-Null
}
$render='HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render'
$ids=@(foreach ($key in Get-ChildItem $render) {
    $props=Get-Item -LiteralPath "$($key.PSPath)\Properties" -ErrorAction SilentlyContinue
    if ($props -and $props.GetValue('{b3f8fa53-0004-438e-9003-51a46e139bfc},6') -eq 'WF-1000XM6' -and
        $props.GetValue('{b3f8fa53-0004-438e-9003-51a46e139bfc},2') -like '{1}.APXENUM\*&SPEAKER') {
        "{0.0.0.00000000}.$($key.PSChildName)"
    }
})
if (!$ids.Count) {throw 'No matching WF-1000XM6 LE render endpoint on this PC.'}
$pending=@{}
$starts=0
try {
    $rows=@(Get-WinEvent -Path $TracePath -Oldest -FilterXPath "*[System[Provider[@Name='Microsoft-Windows-Audio'] and (EventID=127 or EventID=128)]]" | ForEach-Object {
        $key="$($_.ActivityId)/$($_.ProcessId)/$($_.ThreadId)"
        if ($_.Id -eq 127) {
            if ($_.Properties[0].Value -in $ids) {
                $pending[$key]=$_.TimeCreated
                $starts++
            }
        } elseif ($pending.ContainsKey($key)) {
            $start=$pending[$key]
            $pending.Remove($key)
            [pscustomobject]@{LocalStart=$start.ToString('o'); LocalEnd=$_.TimeCreated.ToString('o'); CreateStreamMs=[math]::Round(($_.TimeCreated-$start).TotalMilliseconds,3)}
        }
    })
} catch {
    if ($_.FullyQualifiedErrorId -notlike 'NoMatchingEventsFound*') {throw}
    $rows=@()
}
$rows | Export-Csv "$dir\stream-times.csv" -Encoding utf8 @csvOptions
$times=@($rows.CreateStreamMs | Sort-Object)
[pscustomobject]@{
    Output=$dir
    Starts=$starts
    Matched=$rows.Count
    MedianMs=if ($times.Count) {$times[[int][math]::Floor(($times.Count-1)*0.5)]}
    MaxMs=if ($times.Count) {$times[-1]}
    Over100ms=@($times | Where-Object {$_ -gt 100}).Count
}
