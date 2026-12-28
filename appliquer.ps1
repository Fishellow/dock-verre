# Installe la barre qu'on vient de compiler et la relance. Utilise par Claude depuis la barre.
param([switch]$Maintenant)
if (-not $Maintenant) {
    Start-Process powershell -WindowStyle Hidden -ArgumentList "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "`"$PSCommandPath`"", "-Maintenant"
    "La barre sera remplacee dans une dizaine de secondes."
    return
}
Start-Sleep 10
$exe = Join-Path $PSScriptRoot "app\dock-verre.exe"
$neuf = Join-Path $PSScriptRoot "target\release\dock-verre.exe"
if (-not (Test-Path $neuf)) { return }
Copy-Item $exe (Join-Path $PSScriptRoot "app\dock-verre.avant-claude.exe") -Force -ErrorAction SilentlyContinue
Get-Process dock-verre -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe } | ForEach-Object { Stop-Process -Id $_.Id; $_.WaitForExit(5000) | Out-Null }
Copy-Item $neuf $exe -Force
explorer.exe $exe
