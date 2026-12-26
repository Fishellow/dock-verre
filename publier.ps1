# Prépare les fichiers d'une nouvelle version dans .\publication. Ne met rien en ligne.
# Usage : .\publier.ps1 -Base https://adresse/du/dossier/en/ligne
# Change d'abord "version" dans Cargo.toml.
param([Parameter(Mandatory)][string]$Base)
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
cargo build --release
if ($LASTEXITCODE) { throw 'La compilation a échoué.' }
$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
New-Item -ItemType Directory -Force publication | Out-Null
Copy-Item target\release\dock-verre.exe publication -Force
$hash = (Get-FileHash publication\dock-verre.exe -Algorithm SHA256).Hash
"$version;$($Base.TrimEnd('/'))/dock-verre.exe;$hash" | Set-Content publication\version.txt -Encoding ascii
"Version $version prête dans publication\ : mets les deux fichiers en ligne."
"Chez tes potes, update.txt (à côté de dock-verre.exe) contient : $($Base.TrimEnd('/'))/version.txt"
