param([Parameter(Mandatory)][string]$Exe)
$ErrorActionPreference = 'Stop'

$state = Join-Path $env:SystemDrive "overseer-state-$PID"
$env:OVERSEER_STATE_DIR = $state
$sync = $null
$daemon = Start-Process (Resolve-Path $Exe) -ArgumentList 'daemon' -PassThru -NoNewWindow
try {
  $endpoint = Join-Path $state 'daemon.json'
  $until = (Get-Date).AddSeconds(30)
  $info = $null
  while (-not $info.addr) {
    if ($daemon.HasExited -or (Get-Date) -gt $until) { throw 'the daemon did not start' }
    Start-Sleep -Milliseconds 200
    try { $info = Get-Content $endpoint -Raw | ConvertFrom-Json } catch { $info = $null }
  }
  $me = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
  $allowed = @($me, 'S-1-5-18', 'S-1-5-32-544')
  foreach ($path in $state, $endpoint) {
    $acl = Get-Acl $path
    if (-not $acl.AreAccessRulesProtected) { throw "$path inherits its access" }
    $who = $acl.GetAccessRules($true, $true, [Security.Principal.SecurityIdentifier]) | ForEach-Object { $_.IdentityReference.Value }
    $other = $who | Where-Object { $_ -notin $allowed }
    if ($other -or $me -notin $who) { throw "$path is open to: $($who -join ', ')" }
    Write-Output "$path is open to: $($who -join ', ')"
  }
  $version = Invoke-RestMethod "http://$($info.addr)/v1/version" -Headers @{ Authorization = "Bearer $($info.token)" } -TimeoutSec 30
  Write-Output "the daemon answers: $($version.version)"
  Stop-Process -Id $daemon.Id -Force
  $daemon.WaitForExit()

  'token' | & (Resolve-Path $Exe) enroll --api http://127.0.0.1:9
  if ($LASTEXITCODE -ne 0) { throw 'enroll failed' }
  $inbox = New-Item -ItemType Directory -Force (Join-Path $state 'commands/inbox')
  Set-Content (Join-Path $inbox 'c1.json') '{"id":"c1","kind":"hold"}' -Encoding ascii
  $sync = Start-Process (Resolve-Path $Exe) -ArgumentList 'sync' -PassThru -NoNewWindow
  $started = $sync.StartTime.ToFileTimeUtc()
  $owner = Join-Path $state "commands/running/$($sync.Id).owner"
  $until = (Get-Date).AddSeconds(30)
  while (-not (Test-Path $owner)) {
    if ($sync.HasExited -or (Get-Date) -gt $until) { throw 'sync did not take the command' }
    Start-Sleep -Milliseconds 200
  }
  $said = (Get-Content $owner -Raw).Trim()
  if ($said -ne "$started") { throw "sync started at $started, it says $said" }
  Write-Output "a process is known by its start time: $said"
} finally {
  foreach ($p in $daemon, $sync) {
    if ($p -and -not $p.HasExited) { Stop-Process -Id $p.Id -Force; $p.WaitForExit() }
  }
  Remove-Item -Recurse -Force $state -ErrorAction SilentlyContinue
}
