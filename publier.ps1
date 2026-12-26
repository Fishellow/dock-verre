# Construit et signe une nouvelle version dans .\publication. Ne met rien en ligne.
# Change d'abord "version" dans Cargo.toml, puis : .\publier.ps1
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$Base = 'https://github.com/Fishellow/dock-verre/releases/latest/download'
# Retire le nom du compte Windows des programmes distribués.
$env:RUSTFLAGS = "--remap-path-prefix=$env:USERPROFILE=~"
cargo build --release
if ($LASTEXITCODE) { throw 'La compilation a échoué.' }
$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
New-Item -ItemType Directory -Force publication | Out-Null
foreach ($exe in 'dock-verre.exe', 'courrier.exe', 'fond.exe') { Copy-Item "target\release\$exe" publication -Force }
$hash = (Get-FileHash publication\dock-verre.exe -Algorithm SHA256).Hash
$body = "$version;$Base/dock-verre.exe;$hash"
$signature = cargo run --quiet --release --example signer -- signer $body
if ($LASTEXITCODE -or $signature.Length -ne 128) { throw 'La signature a échoué.' }
"$body;$signature" | Set-Content publication\version.txt -Encoding ascii
"Version $version prête et signée dans publication\ : mets les quatre fichiers dans une release GitHub v$version."
