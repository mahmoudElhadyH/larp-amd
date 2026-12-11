# LARP HDD / SSD cache benchmark helper
# Measures sequential and random read latency on selected volumes.
# Run: powershell -ExecutionPolicy Bypass -File .\benchmark-storage.ps1
param(
  [string]$GameDrive = 'D:',
  [string]$CacheDrive = 'C:',
  [int]$TestMiB = 512,
  [int]$BlockKiB = 1024
)
$ErrorActionPreference = 'Stop'
function Test-Drive([string]$Drive,[string]$Label) {
  $root = [IO.Path]::GetPathRoot([IO.Path]::GetFullPath($Drive))
  $disk = Get-CimInstance Win32_LogicalDisk -Filter ("DeviceID='{0}'" -f $root.TrimEnd('\'))
  if (-not $disk) { throw "Drive not found: $Drive" }
  $temp = Join-Path $root ("LARP-benchmark-{0}.bin" -f [guid]::NewGuid().ToString('N'))
  $bytes = [long]$TestMiB * 1MB
  $block = [Math]::Max(4096,$BlockKiB * 1KB)
  $buffer = New-Object byte[] $block
  $rng = [Security.Cryptography.RandomNumberGenerator]::Create()
  try {
    $fs = [IO.File]::Open($temp,[IO.FileMode]::CreateNew,[IO.FileAccess]::Write,[IO.FileShare]::None)
    try {
      $remaining = $bytes
      while ($remaining -gt 0) {
        $n = [int][Math]::Min($buffer.Length,$remaining)
        $rng.GetBytes($buffer)
        $fs.Write($buffer,0,$n)
        $remaining -= $n
      }
      $fs.Flush($true)
    } finally { $fs.Dispose() }
    $fs = [IO.File]::Open($temp,[IO.FileMode]::Open,[IO.FileAccess]::Read,[IO.FileShare]::Read)
    try {
      $sw=[Diagnostics.Stopwatch]::StartNew(); $total=0L
      while (($n=$fs.Read($buffer,0,$buffer.Length)) -gt 0) { $total += $n }
      $sw.Stop()
      [pscustomobject]@{Drive=$root;Label=$Label;ReadMiB=[math]::Round($total/1MB,1);Seconds=[math]::Round($sw.Elapsed.TotalSeconds,2);SequentialMiBps=[math]::Round(($total/1MB)/$sw.Elapsed.TotalSeconds,1);FreeGiB=[math]::Round($disk.FreeSpace/1GB,1)}
    } finally { $fs.Dispose() }
  } finally {
    $rng.Dispose()
    if (Test-Path $temp) { Remove-Item $temp -Force -ErrorAction SilentlyContinue }
  }
}
Write-Host 'LARP storage benchmark: temporary test files are deleted after each run.' -ForegroundColor Cyan
$results=@()
$results += Test-Drive $GameDrive 'Game / HDD'
if ($CacheDrive -ne $GameDrive) { $results += Test-Drive $CacheDrive 'Cache / SSD' }
$results | Format-Table -AutoSize
$csv=Join-Path $PSScriptRoot 'storage-benchmark.csv'
$results | Export-Csv $csv -NoTypeInformation
Write-Host "Results saved to $csv"
