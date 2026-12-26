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
foreach ($exe in 'dock-verre.exe', 'widgets.exe', 'courrier.exe', 'fond.exe') { Copy-Item "target\release\$exe" publication -Force }
# L'installateur contient les programmes ci-dessus : il se construit après.
cargo build --release --features installer --bin installer
if ($LASTEXITCODE) { throw "La compilation de l'installateur a échoué." }
Copy-Item target\release\installer.exe publication\dock-verre-installer.exe -Force
# version.txt sert aux copies 0.1.0, installateur.txt aux installations suivantes.
foreach ($paire in @(@('dock-verre.exe', 'version.txt'), @('dock-verre-installer.exe', 'installateur.txt'))) {
    $hash = (Get-FileHash "publication\$($paire[0])" -Algorithm SHA256).Hash
    $body = "$version;$Base/$($paire[0]);$hash"
    $signature = cargo run --quiet --release --example signer -- signer $body
    if ($LASTEXITCODE -or $signature.Length -ne 128) { throw 'La signature a échoué.' }
    "$body;$signature" | Set-Content "publication\$($paire[1])" -Encoding ascii
}
"Version $version prête et signée dans publication\ : mets les fichiers dans une release GitHub v$version."
