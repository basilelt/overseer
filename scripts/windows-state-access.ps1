param([Parameter(Mandatory)][string]$Exe)
$ErrorActionPreference = 'Stop'

$state = Join-Path $env:SystemDrive "overseer-state-$PID"
$env:OVERSEER_STATE_DIR = $state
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
} finally {
  if (-not $daemon.HasExited) { Stop-Process -Id $daemon.Id -Force; $daemon.WaitForExit() }
  Remove-Item -Recurse -Force $state -ErrorAction SilentlyContinue
}
