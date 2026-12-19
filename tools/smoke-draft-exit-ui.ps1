# Windows x64 only. Never send input to a pre-existing instance or save changes.
[CmdletBinding()]
param([string]$ExePath, [switch]$ValidateOnly)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$source = [IO.File]::ReadAllText((Join-Path $PSScriptRoot 'smoke-proxy-ui.ps1'))
$match = [regex]::Matches($source, "(?s)Add-Type -TypeDefinition @'\r?\n(.*?)\r?\n'@")
if ($match.Count -ne 1) { throw 'Expected a single native helper declaration' }
Add-Type -TypeDefinition $match[0].Groups[1].Value
Add-Type -LiteralPath (Join-Path $PSScriptRoot 'SmokeExit.cs')
if ($ValidateOnly) { Write-Output 'PASS: native helper compilation only'; return }
if (-not [Environment]::UserInteractive -or [IntPtr]::Size -ne 8) { throw 'Use an interactive x64 session' }
if (-not $ExePath) { $ExePath = Join-Path $PSScriptRoot '..\target\debug\ai-relay.exe' }
$exe = (Get-Item -LiteralPath $ExePath).FullName
if ([IO.Path]::GetFileName($exe) -ine 'ai-relay.exe') { throw 'Unexpected executable name' }
if (Get-Process -Name ai-relay -ErrorAction SilentlyContinue) { throw 'Refusing to automate a running instance' }
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$session = [Diagnostics.Process]::GetCurrentProcess().SessionId
$existing = $null
if ([Threading.Mutex]::TryOpenExisting("Local\AIRelay.$sid.$session.v1", [ref]$existing)) {
    $existing.Dispose(); throw 'AI Relay is already running'
}
$root = Join-Path ([IO.Path]::GetTempPath()) ('ai-relay-exit-' + [Guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($root)
$config = Join-Path $root 'config.toml'
$child = $null
$main = [IntPtr]::Zero
$passed = $false
function Test-Identity {
    if ($child.HasExited -or $child.Id -ne $ownerId -or $child.Handle -ne $pin -or $child.StartTime -ne $started) { throw 'Test child identity lost' }
    [SmokeExit]::CheckProcess($pin,$ownerId,$exe)
    if ($main -ne [IntPtr]::Zero -and [ProxyUiSmoke]::Find($ownerId) -ne $main) { throw 'Test window identity lost' }
    # MainModule can lag process creation. Only empty metadata is retryable.
    $image = $child.Path
    if ([string]::IsNullOrWhiteSpace($image)) { return $false }
    if ($image -ine $exe) { throw 'Test child executable changed' }
    return $true
}
function Identity {
    if (-not (Test-Identity) -or $main -eq [IntPtr]::Zero) { throw 'Test child or window not ready' }
}
function Find-Main {
    if ($main -eq [IntPtr]::Zero) { $script:main = [ProxyUiSmoke]::Find($ownerId) }
    $main -ne [IntPtr]::Zero
}
function Wait-For([string]$operation, [scriptblock]$condition, [int]$timeoutMs = 15000) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while ($clock.ElapsedMilliseconds -lt $timeoutMs) {
        $child.Refresh()
        if ((Test-Identity) -and (& $condition)) { return }
        Start-Sleep -Milliseconds 50
    }
    throw "Timeout: $operation"
}
function Assert-Editable {
    Identity
    [ProxyUiSmoke]::CheckOwner($edit,$ownerId)
    if ([ProxyUiSmoke]::GetDlgItem($main,2050) -ne $edit -or [ProxyUiSmoke]::Class($edit) -ine 'Edit' -or
        -not [ProxyUiSmoke]::IsWindowVisible($edit) -or -not [ProxyUiSmoke]::IsWindowEnabled($edit) -or
        ([ProxyUiSmoke]::GetWindowLongW($edit,-16) -band 0x2820) -ne 0x2000) { # ES_NUMBER without ES_READONLY or ES_PASSWORD
        throw 'Expected the original editable network timeout field'
    }
}
function Unchanged {
    if ([Convert]::ToBase64String([IO.File]::ReadAllBytes($config)) -cne $original -or [IO.File]::Exists($config+'.bak')) { throw 'Unexpected configuration write' }
}
try {
    [IO.File]::WriteAllText($config, "schema_version = 1`n[proxy]`nauto_start = false`n[ui]`nclose_to_tray = false`nremember_window_geometry = false`n", [Text.UTF8Encoding]::new($false))
    $original = [Convert]::ToBase64String([IO.File]::ReadAllBytes($config))
    $child = Start-Process -FilePath $exe -WorkingDirectory $root -ArgumentList @('--config-dir',('"'+$root+'"')) -PassThru
    $pin = $child.Handle; $started = $child.StartTime; $ownerId = [uint32]$child.Id
    Wait-For 'loaded configuration' {
        (Find-Main) -and [ProxyUiSmoke]::IsWindowVisible($main) -and [ProxyUiSmoke]::IsWindowEnabled([ProxyUiSmoke]::GetDlgItem($main,2001))
    }
    [ProxyUiSmoke]::SelectTab($main,$ownerId,3)
    $category = [ProxyUiSmoke]::GetDlgItem($main,2039)
    [ProxyUiSmoke]::Send($category,$ownerId,0x14E,3)
    [ProxyUiSmoke]::Send($main,$ownerId,0x111,(2039 -bor (1 -shl 16)))
    $edit = [ProxyUiSmoke]::GetDlgItem($main,2050)
    Wait-For 'editable network field' { [ProxyUiSmoke]::IsWindowVisible($edit) -and [ProxyUiSmoke]::IsWindowEnabled($edit) }
    Assert-Editable
    if ([ProxyUiSmoke]::ReadText($edit,$ownerId) -cne '10') { throw 'Unexpected initial timeout' }
    [ProxyUiSmoke]::SetText($edit,$ownerId,'17')
    [ProxyUiSmoke]::Post($main,$ownerId,0x10,0) # WM_CLOSE with close_to_tray=false
    if (-not [SmokeExit]::Answer($child,$main,15000,{ Identity },$false)) { throw 'Expected exit confirmation' }
    Wait-For 'cancelled exit' { [ProxyUiSmoke]::Dialog($ownerId) -eq [IntPtr]::Zero -and [ProxyUiSmoke]::IsWindowEnabled($main) }
    Assert-Editable
    if ([ProxyUiSmoke]::ReadText($edit,$ownerId) -cne '17') { throw 'Cancel lost the draft' }
    Unchanged
    # WM_SETTEXT can succeed even for a read-only Edit. Exercise native End and Backspace instead.
    Assert-Editable
    [ProxyUiSmoke]::Send($edit,$ownerId,0x100,0x23)
    foreach ($expected in @('1','')) {
        Assert-Editable
        [ProxyUiSmoke]::Send($edit,$ownerId,0x102,8)
        if ([ProxyUiSmoke]::ReadText($edit,$ownerId) -cne $expected) { throw 'Cancelled draft is not editable' }
    }
    Identity
    [ProxyUiSmoke]::Post($main,$ownerId,0x111,1002)
    if (-not [SmokeExit]::Answer($child,$main,15000,{ Identity },$true) -or $child.ExitCode -ne 0) { throw 'Expected explicit discard of the incomplete draft and normal exit' }
    Unchanged
    $passed = $true
    Write-Output 'PASS: WM_CLOSE default No, cancelled draft preserved, edit remains usable, invalid draft prompts again, explicit discard exits with code 0, config unchanged'
} finally {
    if ($null -ne $child) {
        if (-not $child.HasExited) {
            try {
                $cleanup = [Diagnostics.Stopwatch]::StartNew()
                Wait-For 'owned cleanup window' { Find-Main } 1000
                Identity
                if ([ProxyUiSmoke]::Dialog($ownerId) -eq [IntPtr]::Zero) { [ProxyUiSmoke]::Post($main,$ownerId,0x111,1002) }
                $remaining = [Math]::Max(0, [int](10000 - $cleanup.ElapsedMilliseconds))
                if (-not [SmokeExit]::WaitForExit($child,$main,$remaining,{ Identity })) { Write-Warning 'Owned child exit unconfirmed' }
            } catch { Write-Warning 'Cannot confirm safe child cleanup; no forced termination' }
        }
        $child.Dispose()
    }
    if ($passed) { Remove-Item -LiteralPath $root -Recurse -Force }
    else { Write-Warning "Test fixture retained: $root" }
}
